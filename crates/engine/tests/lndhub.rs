//! Accounts on top of an LND node, used the way a wallet does.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test lndhub -- --ignored`

use std::{path::Path, process::Command, time::Duration};

use boltyard_core::{NodeKind, Result};
use boltyard_engine::{Engine, HubAccount};
use futures_util::future::join_all;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::time::sleep;

/// Runs a test on a network of its own, which is removed whatever the outcome.
async fn with_network(name: &str, test: impl AsyncFnOnce(&Engine, &str) -> Result<()>) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let spec = engine.draft(&network, &[(NodeKind::Lnd, 2)]).unwrap();
    engine.create(&spec).unwrap();
    let result = test(&engine, &network).await;
    engine.remove(&network).await.unwrap();
    remove_home(&home);
    result.unwrap();
}

fn remove_home(home: &Path) {
    let _ = std::fs::remove_dir_all(home);
}

fn docker(args: &[&str]) -> String {
    let ran = Command::new("docker").args(args).output().unwrap();
    let output = [ran.stdout, ran.stderr].concat();
    String::from_utf8_lossy(&output).into_owned()
}

/// A wallet that only knows what is in the link.
struct Wallet {
    http: Client,
    url: String,
    login: String,
    password: String,
    token: String,
}

impl Wallet {
    async fn open(link: &str) -> Self {
        let (secret, url) = link
            .strip_prefix("lndhub://")
            .unwrap()
            .split_once('@')
            .unwrap();
        let (login, password) = secret.split_once(':').unwrap();
        let mut wallet = Self {
            http: Client::new(),
            url: url.into(),
            login: login.into(),
            password: password.into(),
            token: String::new(),
        };
        let login = json!({ "login": wallet.login, "password": wallet.password });
        let tokens = wallet.post("/auth?type=auth", login).await.unwrap();
        // As wallets do when a token gets old.
        let refresh = json!({ "refresh_token": tokens["refresh_token"] });
        let tokens = wallet
            .post("/auth?type=refresh_token", refresh)
            .await
            .unwrap();
        wallet.token = tokens["access_token"].as_str().unwrap().into();
        wallet
    }

    async fn answer(&self, request: reqwest::RequestBuilder) -> std::result::Result<Value, String> {
        let reply = request.bearer_auth(&self.token).send().await.unwrap();
        let status = reply.status();
        let answer: Value = reply.json().await.unwrap();
        assert_eq!(status != StatusCode::OK, answer["error"] == true);
        match answer["message"].as_str() {
            Some(message) => Err(message.into()),
            None => Ok(answer),
        }
    }

    async fn post(&self, path: &str, body: Value) -> std::result::Result<Value, String> {
        let request = self.http.post(format!("{}{path}", self.url)).json(&body);
        self.answer(request).await
    }

    async fn get(&self, path: &str) -> std::result::Result<Value, String> {
        self.answer(self.http.get(format!("{}{path}", self.url)))
            .await
    }

    async fn balance(&self) -> i64 {
        let answer = self.get("/balance").await.unwrap();
        answer["BTC"]["AvailableBalance"].as_i64().unwrap()
    }

    /// LND tells the payer a moment before it counts an invoice as paid.
    async fn reaches(&self, sats: i64) {
        for _ in 0..20 {
            if self.balance().await == sats {
                return;
            }
            sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(self.balance().await, sats);
    }

    async fn invoice(&self, sats: u64) -> String {
        // BlueWallet sends the amount as text.
        let body = json!({ "amt": sats.to_string(), "memo": "coffee" });
        let made = self.post("/addinvoice", body).await.unwrap();
        made["payment_request"].as_str().unwrap().into()
    }

    async fn pay(&self, invoice: &str) -> std::result::Result<Value, String> {
        self.pay_amount(invoice, 0).await
    }

    async fn pay_amount(&self, invoice: &str, sats: u64) -> std::result::Result<Value, String> {
        let body = json!({ "invoice": invoice, "amount": sats });
        self.post("/payinvoice", body).await
    }
}

async fn accounts(engine: &Engine, network: &str, node: &str) -> Vec<HubAccount> {
    engine.lndhub(network, node).await.unwrap().accounts
}

async fn new_wallet(engine: &Engine, network: &str, sats: u64) -> Wallet {
    let login = engine
        .add_hub_account(network, "alice", "wallet")
        .await
        .unwrap();
    if sats > 0 {
        engine
            .fund_hub_account(network, "alice", &login, sats)
            .await
            .unwrap();
    }
    let all = accounts(engine, network, "alice").await;
    Wallet::open(&all.iter().find(|a| a.login == login).unwrap().link).await
}

/// Alice can send to Bob, and Bob can send back.
async fn channel(engine: &Engine, network: &str) -> Result<()> {
    engine.fund(network, "alice", 10_000_000).await?;
    engine
        .open_channel(network, "alice", "bob", 1_000_000)
        .await?;
    let invoice = engine
        .create_invoice(network, "bob", 300_000_000, "")
        .await?;
    let mut tries = 0;
    while let Err(e) = engine.pay_invoice(network, "alice", &invoice.bolt11).await {
        tries += 1;
        assert!(tries < 20, "{e}");
        sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn accounts_pay_each_other_and_other_nodes() {
    with_network("hub-pays", async |engine, network| {
        engine.up(network).await?;
        engine.set_lndhub(network, "alice", true).await?;
        assert!(engine.set_lndhub(network, "bitcoind", true).await.is_err());
        channel(engine, network).await?;
        let shop = new_wallet(engine, network, 0).await;
        let ann = new_wallet(engine, network, 50_000).await;
        assert_eq!((shop.balance().await, ann.balance().await), (0, 50_000));

        // To another account. LND never sees it, and nobody can pay the invoice again.
        let invoice = shop.invoice(1_000).await;
        let paid = ann.pay(&invoice).await.unwrap();
        assert_eq!(paid["payment_route"]["total_fees"], 0);
        assert_eq!((shop.balance().await, ann.balance().await), (1_000, 49_000));
        assert!(ann.pay(&invoice).await.is_err());
        assert!(shop.pay(&invoice).await.is_err());
        assert!(engine.pay_invoice(network, "bob", &invoice).await.is_err());
        assert_eq!((shop.balance().await, ann.balance().await), (1_000, 49_000));

        // To another node, with and without an amount in the invoice.
        let bob = engine.create_invoice(network, "bob", 2_000_000, "").await?;
        let paid = ann.pay(&bob.bolt11).await.unwrap();
        assert_eq!(paid["num_satoshis"], 2_000);
        assert_eq!(
            paid["payment_preimage"]["data"].as_array().unwrap().len(),
            32
        );
        assert_eq!(ann.balance().await, 47_000);
        assert!(ann.pay(&bob.bolt11).await.is_err());
        let list = ann.get("/gettxs?limit=10&offset=0").await.unwrap();
        let values: Vec<_> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| &t["value"])
            .collect();
        assert_eq!(values, [2_000, 1_000]);

        // From another node, also while nobody looks.
        let invoice = shop.invoice(3_000).await;
        engine.pay_invoice(network, "bob", &invoice).await?;
        shop.reaches(4_000).await;
        assert!(ann.pay(&invoice).await.is_err());
        assert_eq!(ann.balance().await, 47_000);
        let list = shop.get("/getuserinvoices").await.unwrap();
        assert!(list.as_array().unwrap().iter().all(|i| i["ispaid"] == true));
        let hash = list[0]["payment_hash"].as_str().unwrap();
        let path = format!("/checkpayment/{hash}");
        assert_eq!(shop.get(&path).await.unwrap()["paid"], true);
        assert!(ann.get(&path).await.is_err(), "it belongs to the shop");

        let any = shop.invoice(0).await;
        assert!(ann.pay(&any).await.is_err(), "nobody said how much");
        ann.pay_amount(&any, 500).await.unwrap();
        assert_eq!((shop.balance().await, ann.balance().await), (4_500, 46_500));

        // Everything can be spent, because no fee is needed here.
        let rest = engine.create_invoice(network, "bob", 4_500_000, "").await?;
        shop.pay(&rest.bolt11).await.unwrap();
        assert_eq!(shop.balance().await, 0);

        // LND knows what the node paid itself, or still pays, which is no payment of an account.
        let own = engine.create_invoice(network, "bob", 1_000_000, "").await?;
        engine.pay_invoice(network, "alice", &own.bolt11).await?;
        assert!(ann.pay(&own.bolt11).await.is_err());
        let held = engine
            .create_hold_invoice(network, "bob", 1_000_000, "")
            .await?;
        let paying = engine.pay_invoice(network, "alice", &held.bolt11);
        let meanwhile = async {
            sleep(Duration::from_secs(2)).await;
            assert!(ann.pay(&held.bolt11).await.is_err());
            engine
                .settle_invoice(network, "bob", &held.payment_hash)
                .await
        };
        let (paid, settled) = tokio::join!(paying, meanwhile);
        settled?;
        let _ = paid;
        assert_eq!(ann.balance().await, 46_500);
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nothing_is_spent_twice_or_lost() {
    with_network("hub-safe", async |engine, network| {
        engine.up(network).await?;
        engine.set_lndhub(network, "alice", true).await?;
        let ann = new_wallet(engine, network, 10_000).await;
        let shop = new_wallet(engine, network, 0).await;

        // Without a channel.
        let bob = engine.create_invoice(network, "bob", 1_000_000, "").await?;
        let error = ann.pay(&bob.bolt11).await.unwrap_err();
        assert!(
            error.contains("no route") || error.contains("insufficient"),
            "{error}"
        );
        assert_eq!(ann.balance().await, 10_000);

        channel(engine, network).await?;
        // The same invoice works now, because a failed payment is no payment.
        ann.pay(&bob.bolt11).await.unwrap();
        assert_eq!(ann.balance().await, 9_000);

        // Ten payments at once, of which the account can afford three. Half go to an account.
        let mut invoices = Vec::new();
        for i in 0..10 {
            invoices.push(match i % 2 {
                0 => shop.invoice(3_000).await,
                _ => {
                    engine
                        .create_invoice(network, "bob", 3_000_000, "")
                        .await?
                        .bolt11
                }
            });
        }
        let tried = join_all(invoices.iter().map(|i| ann.pay(i))).await;
        let paid = tried.iter().filter(|t| t.is_ok()).count();
        // Fees that are held back can turn one down that would have fit.
        assert!((1..=3).contains(&paid), "{tried:?}");
        assert_eq!(ann.balance().await, 9_000 - 3_000 * paid as i64);
        let got = tried.iter().step_by(2).filter(|t| t.is_ok()).count();
        assert_eq!(shop.balance().await, 3_000 * got as i64);

        // One invoice, paid by both accounts at once.
        let rich = new_wallet(engine, network, 10_000).await;
        let before = (rich.balance().await, shop.balance().await);
        let invoice = shop.invoice(1_000).await;
        let tried = join_all((0..5).map(|_| rich.pay(&invoice))).await;
        assert_eq!(tried.iter().filter(|t| t.is_ok()).count(), 1);
        let after = (rich.balance().await, shop.balance().await);
        assert_eq!(after, (before.0 - 1_000, before.1 + 1_000));

        // A payment that is still on its way when the hub dies.
        let held = engine
            .create_hold_invoice(network, "bob", 2_000_000, "held")
            .await?;
        let pending = async {
            let body = json!({ "invoice": held.bolt11 });
            let request = rich
                .http
                .post(format!("{}/payinvoice", rich.url))
                .json(&body);
            request.bearer_auth(&rich.token).send().await.is_err()
        };
        let hub = format!("boltyard-{network}--alice--lndhub");
        let killed = async {
            sleep(Duration::from_secs(4)).await;
            docker(&["kill", &hub]);
        };
        let (lost, ()) = tokio::join!(pending, killed);
        assert!(lost, "the payment did not wait");
        engine.set_lndhub(network, "alice", true).await?;
        let rich = Wallet::open(&accounts(engine, network, "alice").await[2].link).await;
        let left = rich.balance().await;
        assert!(
            left <= after.0 - 2_000,
            "{left} is too much while it may be paid"
        );
        engine
            .settle_invoice(network, "bob", &held.payment_hash)
            .await?;
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rich.balance().await, after.0 - 2_000);
        assert!(rich.pay(&held.bolt11).await.is_err());
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn accounts_stay_with_their_node() {
    with_network("hub-keeps", async |engine, network| {
        engine.up(network).await?;
        engine.set_lndhub(network, "alice", true).await?;
        engine.set_lndhub(network, "bob", true).await?;
        let ann = new_wallet(engine, network, 5_000).await;
        // The way BlueWallet makes an account.
        let made = ann.post("/create", json!({})).await.unwrap();
        assert!(made["login"].is_string() && made["password"].is_string());
        assert_eq!(accounts(engine, network, "alice").await.len(), 2);
        assert!(accounts(engine, network, "bob").await.is_empty());
        engine.save_snapshot(network, "hub", None).await?;
        let login = &ann.login;
        engine.fund_hub_account(network, "alice", login, 1).await?;
        assert_eq!(ann.balance().await, 5_001);

        // The address, the token and an open invoice all outlast a restart.
        let invoice = ann.invoice(1_000).await;
        engine.restart_node(network, "alice").await?;
        assert_eq!(ann.balance().await, 5_001);
        let list = ann.get("/getuserinvoices").await.unwrap();
        assert_eq!(list[0]["payment_request"], invoice.as_str());

        engine.restore_snapshot(network, "hub").await?;
        assert_eq!(ann.balance().await, 5_000);

        engine.down(network).await?;
        let state = engine.lndhub(network, "alice").await?;
        assert!(state.enabled && state.url.is_none() && state.error.is_none());
        engine.rename_node(network, "alice", "shop").await?;
        engine.up(network).await?;
        assert_eq!(ann.balance().await, 5_000);
        ann.invoice(1_000).await;

        engine.set_lndhub(network, "shop", false).await?;
        assert!(accounts(engine, network, "shop").await.is_empty());
        engine.set_lndhub(network, "shop", true).await?;
        assert_eq!(accounts(engine, network, "shop").await.len(), 2);

        // Copies have the accounts too, and the ones of the original stay as they are.
        let file = std::env::temp_dir().join(format!("{network}.zip"));
        let copy = &format!("{network}-copy");
        engine.export(network, &file, None).await?;
        engine.import(&file, Some(copy)).await?;
        engine.down(network).await?;
        std::fs::remove_file(&file).unwrap();
        let copied = async {
            engine.up(copy).await?;
            let all = accounts(engine, copy, "shop").await;
            let account = all.iter().find(|a| &a.login == login).unwrap();
            assert_eq!(account.balance_sat, 5_000);
            engine.fund_hub_account(copy, "shop", login, 1).await
        };
        let copied = copied.await;
        engine.remove(copy).await?;
        copied?;
        engine.up(network).await?;
        assert_eq!(ann.balance().await, 5_000);

        // Nothing is left of a node that is deleted.
        engine.remove_node(network, "shop").await?;
        let left = docker(&["ps", "-a", "--format", "{{.Names}}"]);
        assert!(
            !left.contains(&format!("boltyard-{network}--shop")),
            "{left}"
        );
        assert!(left.contains(&format!("boltyard-{network}--bob--lndhub")));
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn only_the_right_people_get_in() {
    with_network("hub-guards", async |engine, network| {
        engine.up(network).await?;
        engine.set_lndhub(network, "alice", true).await?;
        let mut ann = new_wallet(engine, network, 5_000).await;
        let wrong = json!({ "login": ann.login, "password": "wrong" });
        assert_eq!(ann.post("/auth", wrong).await.unwrap_err(), "bad auth");
        let token = std::mem::replace(&mut ann.token, "wrong".into());
        for path in ["/balance", "/gettxs", "/getuserinvoices", "/getinfo"] {
            assert_eq!(ann.get(path).await.unwrap_err(), "bad auth", "{path}");
        }
        // What only Boltyard may do.
        ann.token = token;
        assert!(ann.get("/accounts").await.is_err());
        let sats = json!({ "login": ann.login, "sats": 1_000 });
        assert!(ann.post("/fund", sats).await.is_err());

        for amt in [json!(-1), json!(1.5), json!("x"), json!(true), json!(1e30)] {
            let body = json!({ "amt": amt, "memo": "" });
            assert!(ann.post("/addinvoice", body).await.is_err(), "{amt}");
        }
        for invoice in ["", "../getinfo", "lnbc1", "lnbcrt1?x=1"] {
            assert!(ann.pay(invoice).await.is_err(), "{invoice}");
        }
        assert_eq!(ann.balance().await, 5_000);
        let too_much = engine.fund_hub_account(network, "alice", &ann.login, u64::MAX);
        assert!(too_much.await.is_err());
        let nobody = engine.fund_hub_account(network, "alice", "nobody", 1).await;
        assert!(nobody.unwrap_err().to_string().contains("no account"));

        // The hub gave up everything but its own data.
        let hub = format!("boltyard-{network}--alice--lndhub");
        let status = docker(&["exec", &hub, "cat", "/proc/1/status"]);
        assert!(
            status.contains("Uid:\t65534\t65534\t65534\t65534"),
            "{status}"
        );
        let admin = "/node/data/chain/bitcoin/regtest/admin.macaroon";
        let read = docker(&["exec", "-u", "65534:65534", &hub, "cat", admin]);
        assert!(read.contains("Permission denied"), "{read}");
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_broken_hub_does_not_stop_the_network() {
    with_network("hub-broken", async |engine, network| {
        engine.up(network).await?;
        engine.set_lndhub(network, "alice", true).await?;
        let login = engine.add_hub_account(network, "alice", "Ann").await?;
        let node = format!("boltyard-{network}--alice");
        let file = "/root/.lnd/boltyard-lndhub/hub.sqlite";
        let away = format!("mv {file} {file}.away && echo no database at all > {file}");
        docker(&["exec", &node, "sh", "-c", &away]);
        engine.down(network).await?;
        engine.up(network).await?;
        let state = engine.state(network).await?;
        let alice = state.nodes.iter().find(|n| n.name == "alice").unwrap();
        assert!(alice.lndhub && !alice.lndhub_running && alice.info.is_some());
        let hub = engine.lndhub(network, "alice").await?;
        assert!(hub.url.is_none());
        let error = hub.error.unwrap();
        assert!(error.contains("not a database"), "{error}");

        docker(&["exec", &node, "mv", &format!("{file}.away"), file]);
        engine.set_lndhub(network, "alice", true).await?;
        let all = accounts(engine, network, "alice").await;
        assert_eq!(
            (all[0].login.as_str(), all[0].label.as_str()),
            (&*login, "Ann")
        );
        Ok(())
    })
    .await;
}
