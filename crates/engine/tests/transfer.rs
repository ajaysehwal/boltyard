//! Networks keep their wallets, channels and balances in exports, imports and copies, and those that
//! fail leave nothing behind.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test transfer -- --ignored`

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use boltyard_core::{Chain, ChannelState, NodeKind, Result};
use boltyard_engine::{
    Engine, ImportSource, LncAccess, NetworkState, NewLncSession, NodeStatus, NoteKind,
};
use tokio::time::sleep;
use zip::{ZipWriter, write::SimpleFileOptions};

/// Everything a test makes. Whatever the outcome, it is removed at the end.
struct Place {
    engine: Engine,
    home: PathBuf,
    /// The start of the name of every network.
    prefix: String,
}

async fn with_place(name: &str, test: impl AsyncFnOnce(&Place) -> Result<()>) {
    let prefix = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&prefix);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let place = Place {
        engine,
        home,
        prefix,
    };
    let result = test(&place).await;
    let networks = place.engine.list().await.unwrap();
    for network in networks {
        place.engine.remove(&network.name).await.unwrap();
    }
    let _ = fs::remove_dir_all(&place.home);
    result.unwrap();
    assert_eq!(place.volumes(), [""; 0], "deleting must leave nothing");
}

impl Place {
    fn name(&self, end: &str) -> String {
        format!("{}-{end}", self.prefix)
    }

    fn volumes(&self) -> Vec<String> {
        let filter = format!("name=boltyard-{}", self.prefix);
        let names = docker(&["volume", "ls", "-q", "--filter", &filter]);
        names.lines().map(String::from).collect()
    }
}

fn docker(args: &[&str]) -> String {
    let done = Command::new("docker").args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

/// Public key, Lightning balance, and the outpoint, local balance and usability of each channel.
type Essence = (String, u64, Vec<(String, u64, bool)>);

/// What has to be the same in a copy, by node.
fn essence(state: &NetworkState) -> BTreeMap<String, Essence> {
    let nodes = state.nodes.iter().filter(|n| n.kind.is_lightning());
    nodes
        .map(|n| {
            let channels = n.channels.iter().map(|c| {
                let active = c.state == ChannelState::Active;
                (c.funding_outpoint.clone().unwrap(), c.local_msat, active)
            });
            let mut channels: Vec<_> = channels.collect();
            channels.sort();
            let pubkey = n.info.as_ref().unwrap().pubkey.clone();
            (n.name.clone(), (pubkey, n.balance.lightning_sat, channels))
        })
        .collect()
}

fn onchain(state: &NetworkState, node: &str) -> u64 {
    let node = state.nodes.iter().find(|n| n.name == node);
    node.unwrap().balance.onchain_sat
}

/// Nodes learn about each other's channels a moment after a start, so the first try can fail.
async fn pay(engine: &Engine, network: &str, from: &str, to: &str, sats: u64) -> Result<()> {
    let invoice = engine
        .create_invoice(network, to, sats * 1000, "test")
        .await?;
    let mut tries = 0;
    loop {
        match engine.pay_invoice(network, from, &invoice.bolt11).await {
            Err(_) if tries < 20 => tries += 1,
            result => return result.map(|_| ()),
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// Whether no LND node has a payment in its channels. While it does, it keeps back a higher fee, so
/// its balance is a little lower than it will be.
fn is_idle(network: &str, state: &NetworkState) -> bool {
    let is_lnd = |kind| matches!(kind, NodeKind::Lnd | NodeKind::Litd);
    let mut nodes = state.nodes.iter().filter(|n| is_lnd(n.kind));
    nodes.all(|n| {
        let container = format!("boltyard-{network}--{}", n.name);
        let command = ["lncli", "--network=regtest", "listchannels"];
        let listed = docker(&[&["exec", &container], &command[..]].concat());
        let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
        let mut channels = listed["channels"].as_array().unwrap().iter();
        channels.all(|c| c["pending_htlcs"].as_array().unwrap().is_empty())
    })
}

/// The state once bob has this much in his channels. The sender of a payment is told first, and the
/// channels change later.
async fn settled(engine: &Engine, network: &str, sats: u64) -> Result<NetworkState> {
    for _ in 0..40 {
        let state = engine.state(network).await?;
        // A busy node can miss one look at it.
        if state
            .nodes
            .iter()
            .any(|n| n.info.is_none() && n.kind.is_lightning())
        {
            sleep(Duration::from_millis(250)).await;
            continue;
        }
        let nodes = essence(&state);
        let done = |n: &Essence| n.2.iter().map(|c| c.1).sum::<u64>() / 1000 == n.1;
        if nodes["bob"].1 == sats && nodes.values().all(done) && is_idle(network, &state) {
            // Asked again, because the balances above can be from just before.
            return engine.state(network).await;
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("the payment never settled");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_network_works_the_same_after_an_import() {
    with_place("export", async |place| {
        let (engine, network) = (&place.engine, &place.name("a"));
        let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
        engine.create(&engine.draft(network, Chain::Regtest, &nodes)?)?;
        engine.up(network).await?;
        engine.fund(network, "alice", 10_000_000).await?;
        engine
            .open_channel(network, "alice", "bob", 1_000_000)
            .await?;
        // Its data stays under the old name in Docker, and must not in the file.
        engine.rename_node(network, "alice", "shop").await?;
        engine.up(network).await?;
        pay(engine, network, "shop", "bob", 100_000).await?;
        let before = settled(engine, network, 100_000).await?;

        // An older export is replaced.
        let path = place.home.join("a.boltyard.zip");
        fs::write(&path, "old").unwrap();
        let exported = engine.export(network, &path, Some("mine".into())).await?;
        assert_eq!(exported.size_bytes, fs::metadata(&path).unwrap().len());
        let after = engine.state(network).await?;
        assert_eq!(essence(&after), essence(&before), "it runs as before");

        // As on another computer, where nothing knows about the original.
        let plan = engine.plan_import(&path).await?;
        assert_eq!(plan.source, ImportSource::Boltyard);
        assert_eq!(plan.name, format!("{network}-2"), "the name is taken");
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);
        let taken = engine.import(&path, Some(network)).await;
        assert!(taken.unwrap_err().to_string().contains("already exists"));
        let imported = engine.import(&path, None).await?;
        assert_eq!(imported.name, plan.name);
        assert_eq!(imported.layout.as_deref(), Some("mine"));

        let copy = &imported.name;
        let stopped = engine.state(copy).await?;
        let is_stopped = |n: &boltyard_engine::NodeState| n.status == NodeStatus::Stopped;
        assert!(stopped.nodes.iter().all(is_stopped));
        assert_eq!(essence(&stopped)["bob"].1, 100_000, "known before a start");
        let error = engine.up(copy).await.unwrap_err().to_string();
        assert!(
            error.contains(&format!("Stop `{network}` first")),
            "{error}"
        );
        let original = engine.state(network).await?;
        assert_eq!(essence(&original), essence(&before), "it is not affected");
        engine.down(network).await?;
        engine.up(copy).await?;
        let state = engine.state(copy).await?;
        assert_eq!(essence(&state), essence(&before));
        assert_eq!(onchain(&state, "shop"), onchain(&before, "shop"));
        pay(engine, copy, "shop", "bob", 50_000).await?;
        pay(engine, copy, "bob", "shop", 20_000).await?;
        settled(engine, copy, 130_000).await?;

        // The original keeps its ports for its next start.
        let ports = |s: &NetworkState| {
            let ports = s.nodes.iter().flat_map(|n| n.ports.values().copied());
            ports.collect::<Vec<_>>()
        };
        let used = ports(&original);
        assert!(ports(&state).iter().all(|p| !used.contains(p)));
        engine.down(copy).await?;
        engine.up(network).await?;
        let original = engine.state(network).await?;
        assert_eq!(essence(&original), essence(&before));
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_duplicate_has_the_same_wallets_and_a_life_of_its_own() {
    with_place("duplicate", async |place| {
        let (engine, network, copy) = (&place.engine, &place.name("a"), &place.name("b"));
        engine.create(&engine.draft(network, Chain::Regtest, &[(NodeKind::Lnd, 2)])?)?;
        engine.up(network).await?;
        engine.fund(network, "alice", 10_000_000).await?;
        engine
            .open_channel(network, "alice", "bob", 1_000_000)
            .await?;
        let before = settled(engine, network, 0).await?;

        assert!(engine.duplicate(network, network).await.is_err());
        assert!(engine.duplicate(network, "Not valid").await.is_err());
        engine.duplicate(network, copy).await?;
        assert!(engine.duplicate(network, copy).await.is_err(), "taken");
        assert_eq!(essence(&engine.state(network).await?), essence(&before));

        engine.down(network).await?;
        engine.up(copy).await?;
        assert_eq!(essence(&engine.state(copy).await?), essence(&before));
        pay(engine, copy, "alice", "bob", 100_000).await?;
        settled(engine, copy, 100_000).await?;
        let original = engine.state(network).await?;
        assert_eq!(essence(&original)["bob"].1, 0, "it did not change");
        engine.remove(network).await?;
        pay(engine, copy, "alice", "bob", 1_000).await
    })
    .await;
}

/// Core Lightning itself does not know why its payments failed, so what Boltyard saved has to come
/// along.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn copies_know_why_payments_failed() {
    with_place("reasons", async |place| {
        let (engine, network, copy) = (&place.engine, &place.name("a"), &place.name("b"));
        let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
        engine.create(&engine.draft(network, Chain::Regtest, &nodes)?)?;
        engine.up(network).await?;
        engine.fund(network, "alice", 10_000_000).await?;
        engine
            .open_channel(network, "alice", "bob", 1_000_000)
            .await?;
        pay(engine, network, "alice", "bob", 100_000).await?;
        settled(engine, network, 100_000).await?;

        // Some never leave the sender, and one arrives but is turned away.
        let too_much = 2_000_000_000;
        let refused = engine
            .create_hold_invoice(network, "alice", 1_000_000, "")
            .await?;
        engine
            .cancel_invoice(network, "alice", &refused.payment_hash)
            .await?;
        for (from, invoice) in [
            (
                "alice",
                engine.create_invoice(network, "bob", too_much, "").await?,
            ),
            (
                "bob",
                engine
                    .create_invoice(network, "alice", too_much, "")
                    .await?,
            ),
            ("bob", refused),
        ] {
            let paid = engine.pay_invoice(network, from, &invoice.bolt11).await;
            assert!(paid.is_err(), "{paid:?}");
        }
        let mut before = engine.payments(network).await?;
        before.sort_by(|a, b| a.payment_hash.cmp(&b.payment_hash));
        let reasons: Vec<_> = before.iter().filter_map(|p| p.failure.as_ref()).collect();
        assert_eq!(reasons.len(), 3, "{before:?}");
        assert!(!reasons.iter().any(|f| f.reason.contains("not remember")));

        let path = place.home.join("a.zip");
        engine.export(network, &path, None).await?;
        let imported = engine.import(&path, None).await?.name;
        engine.duplicate(network, copy).await?;
        engine.down(network).await?;
        for copy in [&imported, copy] {
            engine.up(copy).await?;
            let mut after = engine.payments(copy).await?;
            after.sort_by(|a, b| a.payment_hash.cmp(&b.payment_hash));
            assert_eq!(after, before, "{copy}");
            engine.down(copy).await?;
        }
        Ok(())
    })
    .await;
}

/// Sessions let apps in from anywhere, so they must not work with a copy that someone else has. One
/// node is a Lightning Terminal, and the other has one next to it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn paired_apps_cannot_use_an_imported_network() {
    with_place("paired", async |place| {
        let (engine, network, copy) = (&place.engine, &place.name("a"), &place.name("b"));
        let mut spec = engine.draft(
            network,
            Chain::Regtest,
            &[(NodeKind::Litd, 1), (NodeKind::Lnd, 1)],
        )?;
        spec.nodes[2].lnc = true;
        engine.create(&spec)?;
        engine.up(network).await?;
        engine.fund(network, "alice", 10_000_000).await?;
        engine
            .open_channel(network, "alice", "bob", 1_000_000)
            .await?;
        pay(engine, network, "alice", "bob", 100_000).await?;
        let before = settled(engine, network, 100_000).await?;
        let session = NewLncSession {
            label: "app".into(),
            access: LncAccess::Admin,
            days: 1,
            // Nothing has to answer there yet.
            mailbox: Some("mailbox.invalid:443".into()),
            any_certificate: false,
        };
        for node in ["alice", "bob"] {
            engine.add_lnc_session(network, node, &session).await?;
        }

        let path = place.home.join("a.zip");
        engine.export(network, &path, None).await?;
        let notes = engine.plan_import(&path).await?.notes;
        let left_out = notes.iter().filter(|n| n.kind == NoteKind::LeftOut);
        assert_eq!(left_out.count(), 2, "{notes:?}");
        let imported = engine.import(&path, None).await?.name;
        // On this computer, a copy is as good as the original.
        engine.duplicate(network, copy).await?;
        engine.down(network).await?;

        for (copy, sessions) in [(&imported, 0), (copy, 1)] {
            if copy == &imported {
                engine.set_lnc(copy, "bob", true).await?;
            }
            engine.up(copy).await?;
            assert_eq!(essence(&engine.state(copy).await?), essence(&before));
            for node in ["alice", "bob"] {
                let left = engine.lnc_sessions(copy, node).await?.len();
                assert_eq!(left, sessions, "{node} in {copy}");
                engine.add_lnc_session(copy, node, &session).await?;
            }
            pay(engine, copy, "alice", "bob", 50_000).await?;
            pay(engine, copy, "bob", "alice", 20_000).await?;
            engine.down(copy).await?;
        }
        engine.up(network).await?;
        for node in ["alice", "bob"] {
            let kept = engine.lnc_sessions(network, node).await?.len();
            assert_eq!(kept, 1, "the original keeps them");
        }
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn what_fails_leaves_nothing_behind() {
    with_place("failed", async |place| {
        let (engine, network, copy) = (&place.engine, &place.name("a"), &place.name("b"));
        engine.create(&engine.draft(network, Chain::Regtest, &[(NodeKind::Lnd, 1)])?)?;
        engine.up(network).await?;
        let path = place.home.join("a.zip");
        engine.export(network, &path, None).await?;
        let volumes = place.volumes();

        // One of the last files is damaged, after most of the network was created already.
        let mut bytes = fs::read(&path).unwrap();
        let name = b"nodes/alice/data/chain/bitcoin/regtest/wallet.db";
        let at = bytes.windows(name.len()).position(|w| w == name).unwrap();
        bytes[at + name.len() + 200] ^= 0xff;
        let damaged = place.home.join("damaged.zip");
        fs::write(&damaged, bytes).unwrap();
        let error = engine.import(&damaged, Some(copy)).await.unwrap_err();
        assert!(error.to_string().contains("damaged"), "{error}");
        assert_eq!(place.volumes(), volumes);
        assert_eq!(engine.list().await?.len(), 1);

        // Data that belongs to someone else, such as another BOLTYARD_HOME, is never touched.
        let other = Engine::new(&place.home.join("other")).await?;
        let error = other.import(&path, Some(network)).await.unwrap_err();
        assert!(error.to_string().contains("choose another name"), "{error}");
        assert_eq!(place.volumes(), volumes);

        // Quitting in the middle of an import undoes it, whatever Docker is doing just then.
        for millis in [20, 60, 100, 150, 200, 300, 450] {
            let other = Engine::new(&place.home.join("other")).await?;
            let quit = async {
                sleep(Duration::from_millis(millis)).await;
                other.shutdown().await
            };
            let (imported, stopped) = tokio::join!(other.import(&path, Some(copy)), quit);
            stopped?;
            match imported {
                Ok(_) => other.remove(copy).await?,
                Err(e) => assert!(e.to_string().contains("quitting"), "{e}"),
            }
            assert_eq!(place.volumes(), volumes, "after {millis} ms");
        }

        // Nothing stops for a file that cannot be written.
        let nowhere = place.home.join("missing/a.zip");
        assert!(engine.export(network, &nowhere, None).await.is_err());
        let state = engine.state(network).await?;
        assert!(state.nodes.iter().all(|n| n.status == NodeStatus::Running));
        let left = fs::read_dir(&place.home).unwrap();
        let mut left = left.map(|e| e.unwrap().file_name().into_string().unwrap());
        assert!(left.all(|name| !name.ends_with(".part")));
        Ok(())
    })
    .await;
}

/// The commands that Polar 4.0.0 starts its nodes with.
const POLAR_BITCOIND: &str = "bitcoind -server=1 -regtest=1 -rpcuser=polaruser \
    -rpcpassword=polarpass -debug=1 -zmqpubrawblock=tcp://0.0.0.0:28334 \
    -zmqpubrawtx=tcp://0.0.0.0:28335 -zmqpubhashblock=tcp://0.0.0.0:28336 -txindex=1 -dnsseed=0 \
    -rpcbind=0.0.0.0 -rpcallowip=0.0.0.0/0 -rpcport=18443 -rest -listen=1 -listenonion=0 \
    -fallbackfee=0.0002 -blockfilterindex=1 -peerblockfilters=1";
const POLAR_LND: &str = "lnd --noseedbackup --debuglevel=debug --trickledelay=5000 --alias={name} \
    --externalip={name} --tlsextradomain={name} --listen=0.0.0.0:9735 --rpclisten=0.0.0.0:10009 \
    --restlisten=0.0.0.0:8080 --bitcoin.active --bitcoin.regtest --bitcoin.node=bitcoind \
    --bitcoind.rpchost=backend1 --bitcoind.rpcuser=polaruser --bitcoind.rpcpass=polarpass \
    --bitcoind.zmqpubrawblock=tcp://backend1:28334 --bitcoind.zmqpubrawtx=tcp://backend1:28335 \
    --accept-keysend --accept-amp";
const POLAR_CLN: &str = "lightningd --alias={name} --addr={name} --addr=0.0.0.0:9735 \
    --network=regtest --bitcoin-rpcuser=polaruser --bitcoin-rpcpassword=polarpass \
    --bitcoin-rpcconnect=backend1 --bitcoin-rpcport=18443 --log-level=debug --dev-bitcoind-poll=2 \
    --dev-fast-gossip --grpc-host=0.0.0.0 --grpc-port=11001 --log-file=- \
    --log-file=/home/clightning/.lightning/debug.log --clnrest-port=8080 \
    --clnrest-protocol=http --clnrest-host=0.0.0.0 --clnrest-cors-origins=* --developer";

/// Runs nodes from the images of Polar, with their data in folders like those of Polar.
struct Polar {
    prefix: String,
    data: PathBuf,
}

impl Drop for Polar {
    fn drop(&mut self) {
        let names = ["backend1", "alice", "bob", "dave"].map(|n| self.container(n));
        let mut args = vec!["rm", "-f"];
        args.extend(names.iter().map(String::as_str));
        let _ = Command::new("docker").args(args).output();
        let _ = Command::new("docker")
            .args(["network", "rm", &self.prefix])
            .output();
    }
}

impl Polar {
    fn new(prefix: &str, data: PathBuf) -> Self {
        docker(&["network", "create", prefix]);
        let prefix = prefix.into();
        Self { prefix, data }
    }

    fn container(&self, node: &str) -> String {
        format!("{}-{node}", self.prefix)
    }

    fn start(&self, node: &str, image: &str, folder: &str, target: &str, command: &str) {
        // Exists before Docker would create it as root.
        let folder = self.data.join("volumes").join(folder);
        fs::create_dir_all(&folder).unwrap();
        let id = |flag| {
            let id = Command::new("id").arg(flag).output().unwrap().stdout;
            String::from_utf8(id).unwrap().trim().to_owned()
        };
        let mount = format!("{}:{target}", folder.display());
        let (user, group) = (
            format!("USERID={}", id("-u")),
            format!("GROUPID={}", id("-g")),
        );
        let (name, command) = (self.container(node), command.replace("{name}", node));
        let mut args = vec!["run", "-d", "--restart=always", "--name", &name];
        args.extend(["--hostname", node, "--network-alias", node]);
        args.extend(["--network", &self.prefix, "-v", &mount]);
        args.extend(["-e", &user, "-e", &group, image]);
        args.extend(command.split_whitespace());
        docker(&args);
    }

    /// Runs a client in a node and returns its answer, or nothing if it fails.
    fn ask(&self, node: &str, command: &str) -> Option<serde_json::Value> {
        let client = match node {
            "backend1" => {
                "gosu bitcoin bitcoin-cli -regtest -datadir=/home/bitcoin/.bitcoin \
                 -rpcuser=polaruser -rpcpassword=polarpass"
            }
            "bob" => {
                "gosu clightning lightning-cli --lightning-dir=/home/clightning/.lightning \
                 --network=regtest"
            }
            _ => "gosu lnd lncli --lnddir=/home/lnd/.lnd --network=regtest",
        };
        let container = self.container(node);
        let mut args = vec!["exec", container.as_str()];
        args.extend(client.split_whitespace());
        args.extend(command.split(' ').map(|a| a.trim_matches('\'')));
        let done = Command::new("docker").args(args).output().unwrap();
        let text = String::from_utf8(done.stdout).unwrap();
        // Bitcoin Core prints plain text without quotes.
        let parsed = serde_json::from_str(&text).unwrap_or_else(|_| text.trim().into());
        done.status.success().then_some(parsed)
    }

    /// Asks until it works, because nodes take a moment for everything.
    async fn call(&self, node: &str, command: &str) -> serde_json::Value {
        for _ in 0..120 {
            if let Some(answer) = self.ask(node, command) {
                return answer;
            }
            sleep(Duration::from_millis(250)).await;
        }
        panic!("{node} never managed `{command}`");
    }

    async fn mine(&self, blocks: u32) {
        let address = self.call("backend1", "getnewaddress").await;
        let address = address.as_str().unwrap();
        self.call("backend1", &format!("generatetoaddress {blocks} {address}"))
            .await;
    }

    /// Puts everything in one file, as Polar does.
    fn export(&self, description: &serde_json::Value, path: &Path) {
        fn add(zip: &mut ZipWriter<File>, folder: &Path, root: &Path) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                let options = SimpleFileOptions::default();
                if path.is_dir() {
                    zip.add_directory(name, options).unwrap();
                    add(zip, &path, root);
                } else if path.is_file() {
                    zip.start_file(name, options).unwrap();
                    io::copy(&mut File::open(&path).unwrap(), zip).unwrap();
                }
            }
        }
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        zip.start_file("export.json", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(description.to_string().as_bytes()).unwrap();
        add(&mut zip, &self.data, &self.data);
        zip.finish().unwrap();
    }
}

/// Uses the images of Polar itself, so that this notices when its data looks different.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_network_from_polar_keeps_its_wallets_and_channels() {
    with_place("polar", async |place| {
        let polar = Polar::new(&place.name("source"), place.home.join("polar"));
        let bitcoind = "/home/bitcoin/.bitcoin";
        polar.start(
            "backend1",
            "polarlightning/bitcoind:30.0",
            "bitcoind/backend1",
            bitcoind,
            POLAR_BITCOIND,
        );
        for name in ["alice", "dave"] {
            let folder = format!("lnd/{name}");
            let image = "polarlightning/lnd:0.20.0-beta";
            polar.start(name, image, &folder, "/home/lnd/.lnd", POLAR_LND);
        }
        polar.start(
            "bob",
            "polarlightning/clightning:25.12",
            "c-lightning/bob/lightningd",
            "/home/clightning/.lightning",
            POLAR_CLN,
        );
        // Polar uses the wallet without a name.
        polar.call("backend1", "createwallet ''").await;
        polar.mine(110).await;
        let address = polar.call("alice", "newaddress p2wkh").await;
        let address = address["address"].as_str().unwrap();
        for _ in 0..2 {
            let send = format!("sendtoaddress {address} 1");
            polar.call("backend1", &send).await;
        }
        polar.mine(6).await;
        // Bob must not hear of the other channel. Core Lightning can list several channels in an
        // order that makes LND hang up, again and again.
        for (name, key, flags, sats) in [
            ("bob", "id", "", "1000000 250000"),
            ("dave", "identity_pubkey", "--private ", "500000 0"),
        ] {
            let info = polar.call(name, "getinfo").await;
            let key = info[key].as_str().unwrap();
            polar.call("alice", &format!("connect {key}@{name}")).await;
            polar
                .call("alice", &format!("openchannel {flags}{key} {sats}"))
                .await;
        }
        polar.mine(6).await;
        for _ in 0..120 {
            let channels = polar.call("alice", "listchannels --active_only").await;
            if channels["channels"].as_array().unwrap().len() == 2 {
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
        let pubkey = polar.call("alice", "getinfo").await["identity_pubkey"].clone();
        let wallet = polar.call("alice", "walletbalance").await["total_balance"].clone();
        let mined = polar.call("backend1", "getbalance").await;
        let mined = (mined.as_f64().unwrap() * 1e8) as u64;
        for name in ["alice", "bob", "dave", "backend1"] {
            docker(&["stop", "-t", "60", &polar.container(name)]);
        }

        let node = |name: &str, implementation: &str, version: &str| {
            serde_json::json!({ "name": name, "implementation": implementation,
                                "version": version, "docker": { "image": "", "command": "" } })
        };
        let description = serde_json::json!({
            "network": { "id": 1, "name": place.name("Imported"), "status": 3, "path": "",
                "autoMineMode": 0, "nodes": {
                    "bitcoin": [node("backend1", "bitcoind", "30.0")],
                    // Boltyard has no Eclair, so this one stays behind and its channel with it.
                    "lightning": [node("alice", "LND", "0.20.0-beta"),
                        node("bob", "c-lightning", "25.12"), node("dave", "eclair", "0.13.1")],
                    "tap": [] } },
            "chart": { "nodes": { "alice": { "position": { "x": 50, "y": 100 } } } }
        });
        let path = place.home.join("network.polar.zip");
        polar.export(&description, &path);

        let engine = &place.engine;
        let plan = engine.plan_import(&path).await?;
        assert_eq!(plan.source, ImportSource::Polar);
        assert_eq!(plan.name, place.name("imported"));
        let left_out = plan.notes.iter().filter(|n| n.kind == NoteKind::LeftOut);
        let left_out: Vec<_> = left_out.map(|n| &n.text).collect();
        assert!(
            left_out.len() == 1 && left_out[0].contains("dave"),
            "{left_out:?}"
        );
        let imported = engine.import(&path, None).await?;
        assert_eq!(imported.positions["alice"], [50.0, 100.0]);

        let network = &imported.name;
        engine.up(network).await?;
        let state = settled(engine, network, 250_000).await?;
        let nodes = essence(&state);
        assert_eq!(nodes["alice"].0, pubkey.as_str().unwrap());
        let usable = |node: &str| nodes[node].2.iter().filter(|c| c.2).count();
        assert_eq!((nodes["alice"].2.len(), usable("alice")), (2, 1));
        assert_eq!((nodes["bob"].2.len(), usable("bob")), (1, 1));
        let wallet: u64 = wallet.as_str().unwrap().parse().unwrap();
        assert_eq!(onchain(&state, "alice"), wallet);
        // Every start mines a block, which can only add to it.
        assert!(onchain(&state, "bitcoind") >= mined, "{mined}");

        pay(engine, network, "alice", "bob", 100_000).await?;
        pay(engine, network, "bob", "alice", 50_000).await?;
        settled(engine, network, 300_000).await?;
        engine.fund(network, "bob", 1_000_000).await?;
        engine
            .open_channel(network, "bob", "alice", 500_000)
            .await?;
        Ok(())
    })
    .await;
}
