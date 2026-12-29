use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, bail};
use boltyard_core::{
    AutoPay, ConnectInfo, HoldInvoice, Login, NetworkSpec, NodeKind, NodeSpec, Offer,
};
use boltyard_engine::{
    AutoPayOutcome, AutoPayTally, AutoPayment, Engine, HubAccount, ImportPlan, ImportSource,
    LncAccess, LncSession, LncStatus, NetworkState, NewLncSession, NodeStatus, NoteKind, Route,
    SetupProgress, Snapshot, Statistics, default_home,
};
use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use tokio::time::MissedTickBehavior;

/// Lightning networks for local development.
#[derive(Parser)]
#[command(version, propagate_version = true)]
struct Cli {
    /// Print results as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a network from node counts or a file.
    New {
        /// Not needed with --file, which has its own name.
        #[arg(required_unless_present = "file")]
        name: Option<String>,
        /// Number of LND nodes.
        #[arg(long, default_value_t = 0)]
        lnd: usize,
        /// Number of Core Lightning nodes.
        #[arg(long, default_value_t = 0)]
        cln: usize,
        /// Number of Lightning Terminal nodes.
        #[arg(long, default_value_t = 0)]
        litd: usize,
        /// Number of Eclair nodes.
        #[arg(long, default_value_t = 0)]
        eclair: usize,
        /// Number of LDK Server nodes.
        #[arg(long, default_value_t = 0)]
        ldk: usize,
        #[arg(long, conflicts_with_all = ["name", "lnd", "cln", "litd", "eclair", "ldk"])]
        file: Option<PathBuf>,
        /// Start a ready-made network that has money and channels. See `boltyard templates`.
        #[arg(long, conflicts_with_all = ["file", "lnd", "cln", "litd", "eclair", "ldk"])]
        template: Option<String>,
    },
    /// List the ready-made networks.
    Templates,
    /// List networks.
    Ls,
    /// Start a network and wait until every node is usable.
    Up { network: String },
    /// Stop a network, keeping its data.
    Down { network: String },
    /// Delete a network, all of its data and its snapshots.
    Rm {
        network: String,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Show nodes, balances and channels.
    Status { network: String },
    /// Save the state of a whole network under a name. Running nodes stop for a moment.
    Snapshot { network: String, name: String },
    /// List the snapshots of a network, the newest first.
    Snapshots { network: String },
    /// Put a network back to how it was in a snapshot. What happened since is lost.
    Restore {
        network: String,
        snapshot: String,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Give a snapshot another name.
    RenameSnapshot {
        network: String,
        snapshot: String,
        name: String,
    },
    /// Delete a snapshot. The network stays as it is.
    RemoveSnapshot {
        network: String,
        snapshot: String,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Write a whole network to one file, with its wallets and channels. Running nodes stop for a
    /// moment.
    ///
    /// The file contains the private keys of every node.
    Export {
        network: String,
        /// `<network>.boltyard.zip` in the current folder by default.
        file: Option<PathBuf>,
        /// Replace the file if it exists.
        #[arg(long, short)]
        force: bool,
    },
    /// Create a network from a file that Boltyard or Polar exported.
    Import {
        file: PathBuf,
        /// The name in the file by default, or the next free one.
        #[arg(long)]
        name: Option<String>,
        /// Only show what would be imported.
        #[arg(long, conflicts_with = "name")]
        check: bool,
    },
    /// Copy a whole network under a new name, with its wallets and channels. Running nodes stop for
    /// a moment.
    ///
    /// The nodes of both have the same keys, so only one of the two can run at a time.
    Duplicate { network: String, name: String },
    /// Add a node to a network: lnd, cln, litd, eclair or ldk-server.
    AddNode {
        network: String,
        #[arg(value_parser = parse_kind)]
        kind: NodeKind,
        /// The next free name by default.
        #[arg(long)]
        name: Option<String>,
    },
    /// Start one node, and bitcoind if needed.
    StartNode { network: String, node: String },
    /// Stop one node, keeping its data.
    StopNode { network: String, node: String },
    /// Rename a node, keeping its data. It stays stopped until it is started again.
    RenameNode {
        network: String,
        node: String,
        name: String,
    },
    /// Give a node a temporary public address through Cloudflare, for use from a phone.
    Tunnel {
        network: String,
        node: String,
        /// Close it instead.
        #[arg(long)]
        close: bool,
    },
    /// Give a node an onion address, and let it reach others over Tor. Restarts it if it is running.
    Tor {
        network: String,
        node: String,
        /// Turn it off instead.
        #[arg(long)]
        off: bool,
    },
    /// Print the addresses of a node, and what to log in with: macaroons, runes and certificates.
    ///
    /// With --json, every login comes in every format.
    Connect {
        network: String,
        node: String,
        /// Which login to print, such as read-only. The first one can do everything.
        #[arg(long)]
        login: Option<String>,
        /// Print only the lines for a `.env` file.
        #[arg(long, conflicts_with = "files")]
        env: bool,
        /// Save all of them as files, and print the folder.
        #[arg(long, conflicts_with = "login")]
        files: bool,
    },
    /// Print the address and the password of a node's web interface. Lightning Terminal only.
    Web { network: String, node: String },
    /// Let an app use a node through Lightning Node Connect, and print its pairing phrase.
    ///
    /// Turns Lightning Node Connect on first if needed, which restarts the node.
    LncAdd {
        network: String,
        node: String,
        /// Name of the app, to recognize it later.
        #[arg(long, default_value = "app")]
        label: String,
        /// Let the app do everything, instead of only looking.
        #[arg(long)]
        admin: bool,
        /// How long the app can use the node.
        #[arg(long, default_value_t = 30)]
        days: u32,
        /// Mailbox server to use instead of the one of Lightning Labs, as `host:port`.
        #[arg(long)]
        mailbox: Option<String>,
        /// Accept any certificate from that server.
        #[arg(long, requires = "mailbox")]
        any_certificate: bool,
    },
    /// List the apps that can use a node through Lightning Node Connect.
    LncLs {
        network: String,
        node: String,
        /// Include sessions that were revoked, expired or never used.
        #[arg(long)]
        all: bool,
    },
    /// Disconnect an app from a node for good.
    LncRevoke {
        network: String,
        node: String,
        /// As shown by `lnc-ls`.
        id: String,
    },
    /// Turn Lightning Node Connect off for a node. Restarts it if it is running.
    LncOff { network: String, node: String },
    /// Manage a regtest Cashu mint. Public access is temporary and opt-in.
    Cashu {
        network: String,
        node: String,
        #[arg(default_value="status",value_parser=["on","off","status","publish","unpublish"])]
        action: String,
    },
    /// Manage an LNDhub: accounts on an LND node, for wallets such as ZEUS and BlueWallet.
    ///
    /// Prints its address and the link of every account. Whoever has a link can spend the balance.
    /// Public access is temporary and opt-in.
    Lndhub {
        network: String,
        node: String,
        #[arg(default_value="status",value_parser=["on","off","status","publish","unpublish"])]
        action: String,
    },
    /// Create an account on a node's LNDhub, and print the link that wallets import.
    LndhubAdd {
        network: String,
        node: String,
        /// Name of the account, to recognize it later.
        #[arg(long, default_value = "")]
        label: String,
        /// Test sats to give it, without a payment.
        #[arg(long, default_value_t = 0)]
        sats: u64,
    },
    /// Give test sats to an account of a node's LNDhub, without a payment.
    LndhubFund {
        network: String,
        node: String,
        /// Login of the account, as shown by `lndhub`.
        login: String,
        sats: u64,
    },
    /// Delete one node and its data.
    RemoveNode {
        network: String,
        node: String,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// List published versions of an implementation: bitcoind, lnd, cln, litd or eclair.
    Versions {
        #[arg(value_parser = parse_kind)]
        kind: NodeKind,
    },
    /// Print the startup command of a node, or change it from the next `up`.
    #[command(name = "command")]
    Startup {
        network: String,
        node: String,
        /// Use the text of this file instead. `-` reads standard input.
        #[arg(long, value_name = "FILE", conflicts_with = "reset")]
        from: Option<PathBuf>,
        /// Go back to the command that Boltyard made.
        #[arg(long)]
        reset: bool,
    },
    /// Change the version a node runs, from the next `up`.
    SetVersion {
        network: String,
        node: String,
        /// Docker image tag, such as v0.22.0-beta.
        tag: String,
    },
    /// Mine blocks.
    Mine {
        network: String,
        #[arg(default_value_t = 1)]
        blocks: u32,
        /// Repeat after this time, such as 30s, 5m or 1h, until Ctrl+C or until the network stops.
        #[arg(long, value_parser = parse_interval)]
        every: Option<Duration>,
    },
    /// Send payments between random nodes, until Ctrl+C or until the network stops.
    ///
    /// Payments that cannot work right now, such as when a channel has run dry, are skipped. With
    /// --json, only the totals at the end are printed.
    Simulate {
        network: String,
        /// Time from one payment to the next, such as 1s or 5m.
        #[arg(long, default_value = "5s", value_parser = parse_interval)]
        every: Duration,
        /// The smallest amount in sat.
        #[arg(long, default_value_t = 1_000)]
        min: u64,
        /// The largest amount in sat.
        #[arg(long, default_value_t = 50_000)]
        max: u64,
        /// Only let this node pay. Repeat it for several.
        #[arg(long)]
        from: Vec<String>,
        /// Only pay this node. Repeat it for several.
        #[arg(long)]
        to: Vec<String>,
        /// Stop after this many tries. Fails if any payment failed, or if none was made.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        count: Option<u32>,
    },
    /// Give a node on-chain coins.
    Fund {
        network: String,
        node: String,
        #[arg(default_value_t = 10_000_000)]
        sats: u64,
    },
    /// Open a channel and confirm it.
    Open {
        network: String,
        from: String,
        to: String,
        #[arg(default_value_t = 1_000_000)]
        sats: u64,
    },
    /// Close a channel by its funding outpoint.
    Close {
        network: String,
        node: String,
        outpoint: String,
        #[arg(long)]
        force: bool,
    },
    /// Create an invoice.
    Invoice {
        network: String,
        node: String,
        sats: u64,
        #[arg(long, default_value = "")]
        memo: String,
        /// Keep the payment on hold until `settle` or `cancel`. LND and Lightning Terminal only.
        #[arg(long)]
        hold: bool,
    },
    /// List the latest hold invoices of a node.
    HoldLs { network: String, node: String },
    /// Accept a payment that is on hold.
    Settle {
        network: String,
        node: String,
        /// As shown by `hold-ls`.
        payment_hash: String,
    },
    /// Send a payment that is on hold back, or close a hold invoice that nobody has paid.
    Cancel {
        network: String,
        node: String,
        /// As shown by `hold-ls`.
        payment_hash: String,
    },
    /// Create a BOLT 12 offer, which can be paid many times.
    ///
    /// Core Lightning nodes can. LND nodes need options for it, see the README.
    Offer {
        network: String,
        node: String,
        /// Whoever pays decides if this is left out
        sats: Option<u64>,
        #[arg(long, default_value = "")]
        memo: String,
    },
    /// Pay an invoice or a BOLT 12 offer.
    Pay {
        network: String,
        node: String,
        /// An invoice, or an offer if the node can pay those
        #[arg(value_name = "INVOICE")]
        request: String,
        /// How much to pay, for an offer that leaves it open
        #[arg(long, value_name = "SATS")]
        amount: Option<u64>,
    },
    /// Show the latest payments and the way they went, or why they failed
    Payments { network: String },
    /// Watch payments, routing fees, processor and memory use, until Ctrl+C.
    ///
    /// Counts every payment between the network's nodes from now on, whoever makes it. With --json,
    /// only the numbers at the end are printed.
    Stats {
        network: String,
        /// Stop after this time, such as 30s or 5m.
        #[arg(long = "for", value_parser = parse_interval)]
        duration: Option<Duration>,
    },
    /// Print a node's logs.
    Logs {
        network: String,
        node: String,
        #[arg(long, default_value_t = 100)]
        tail: u32,
        #[arg(long, short)]
        follow: bool,
    },
}

fn msat(sats: u64) -> anyhow::Result<u64> {
    sats.checked_mul(1000).context("amount is too large")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,boltyard_runtime=info".into()),
        )
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(false)
        .init();
    let Cli { json, command } = Cli::parse();
    let engine = Engine::new(&default_home()?).await?;
    let mut events = engine.subscribe();
    let result = run(&engine, command, json).await;
    while let Ok(event) = events.try_recv() {
        for port in event.moved_ports {
            // Not part of the output, so that scripts can still read that.
            eprintln!(
                "note: {} moved from 127.0.0.1:{} to 127.0.0.1:{}, because the old port is in use",
                event.node, port.from, port.to
            );
        }
    }
    result
}

fn parse_kind(text: &str) -> Result<NodeKind, String> {
    serde_json::from_value(text.into()).map_err(|e| e.to_string())
}

/// Reads a number of seconds, minutes or hours, such as `30s`, `5m` or `1h`.
fn parse_interval(text: &str) -> Result<Duration, String> {
    let units = [("s", 1), ("m", 60), ("h", 3600), ("", 1)];
    let seconds = units.iter().find_map(|(unit, seconds)| {
        let number: u64 = text.strip_suffix(unit)?.parse().ok()?;
        number.checked_mul(*seconds)
    });
    match seconds {
        Some(seconds) if seconds > 0 => Ok(Duration::from_secs(seconds)),
        _ => Err("use a number with s, m or h, such as 30s".into()),
    }
}

async fn simulate(
    engine: &Engine,
    network: &str,
    payments: &AutoPay,
    count: Option<u32>,
    json: bool,
) -> anyhow::Result<()> {
    let mut tally = AutoPayTally::default();
    let work = async {
        let mut turns = tokio::time::interval(Duration::from_secs(payments.every.into()));
        // Payments that take longer than the interval are not made up for.
        turns.set_missed_tick_behavior(MissedTickBehavior::Delay);
        for _ in 0..count.unwrap_or(u32::MAX) {
            turns.tick().await;
            let payment = engine.simulate_payment(network, payments).await?;
            if !json {
                writeln!(std::io::stdout(), "{}", describe(&payment))?;
            }
            tally.add(payment);
        }
        anyhow::Ok(())
    };
    let ended = tokio::select! {
        ended = work => ended,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    if tally.last.is_none() {
        // Nothing was tried, so the numbers would only distract from the reason.
        ended?;
        return Ok(());
    }
    let AutoPayTally {
        paid,
        skipped,
        failed,
        ..
    } = tally;
    let totals = serde_json::json!({ "paid": paid, "skipped": skipped, "failed": failed });
    done(json, &totals, || {
        format!("{paid} paid, {skipped} skipped, {failed} failed")
    })?;
    ended?;
    if failed > 0 {
        bail!("{failed} of {} payments failed", paid + failed);
    }
    if count.is_some() && paid == 0 {
        bail!("no payment was made");
    }
    Ok(())
}

async fn stats(
    engine: &Engine,
    network: &str,
    duration: Option<Duration>,
    json: bool,
) -> anyhow::Result<()> {
    let live = !json && std::io::stdout().is_terminal();
    let mut latest = None;
    let mut drawn = 0;
    let work = async {
        let mut turns = tokio::time::interval(Duration::from_millis(250));
        loop {
            turns.tick().await;
            let Some(now) = engine.statistics(network)? else {
                continue;
            };
            let over = duration.is_some_and(|d| now.seconds >= d.as_secs());
            if live && latest.as_ref() != Some(&now) {
                let text = render_stats(&now);
                // Back to the start of the previous numbers, and over them.
                let up = match drawn {
                    0 => String::new(),
                    lines => format!("\x1b[{lines}A\x1b[J"),
                };
                drawn = text.lines().count();
                writeln!(std::io::stdout(), "{up}{text}")?;
            }
            latest = Some(now);
            if over {
                return anyhow::Ok(());
            }
        }
    };
    tokio::select! {
        ended = work => ended?,
        () = engine.watch_statistics() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    match latest {
        Some(numbers) if !live => done(json, &numbers, || render_stats(&numbers)),
        _ => Ok(()),
    }
}

fn render_stats(stats: &Statistics) -> String {
    let mut lines = vec![format!(
        "{} s: {} paid, {} failed, {} sat sent, {} msat in fees",
        stats.seconds,
        stats.paid,
        stats.failed,
        stats.amount_msat / 1000,
        stats.fee_msat
    )];
    if stats.missed {
        lines.push("Too many payments at once to count them all, so there were more.".into());
    }
    lines.push(format!(
        "{:<20} {:>7} {:>7} {:>8} {:>7} {:>12} {:>7} {:>9}",
        "NODE", "SENT", "FAILED", "RECEIVED", "ROUTED", "EARNED MSAT", "CPU", "MEMORY"
    ));
    lines.extend(stats.nodes.iter().map(|n| {
        let cpu = n.cpu_percent.map(|c| format!("{c:.1}%"));
        let memory = n.memory_bytes.map(|m| format!("{} MB", m / 1_000_000));
        let missing = || "-".to_owned();
        format!(
            "{:<20} {:>7} {:>7} {:>8} {:>7} {:>12} {:>7} {:>9}",
            n.name,
            n.sent,
            n.failed,
            n.received,
            n.routed,
            n.earned_msat,
            cpu.unwrap_or_else(missing),
            memory.unwrap_or_else(missing)
        )
    }));
    lines.join("\n")
}

fn describe(payment: &AutoPayment) -> String {
    let AutoPayment {
        from,
        to,
        amount_sat,
        outcome,
        reason,
    } = payment;
    let how = match outcome {
        AutoPayOutcome::Paid => "paid",
        AutoPayOutcome::Skipped => "skipped",
        AutoPayOutcome::Failed => "failed",
    };
    let reason = reason.as_ref().map(|r| format!(": {r}"));
    format!(
        "{from} -> {to} {amount_sat} sat {how}{}",
        reason.unwrap_or_default()
    )
}

async fn run(engine: &Engine, command: Command, json: bool) -> anyhow::Result<()> {
    match command {
        Command::New {
            name,
            lnd,
            cln,
            litd,
            eclair,
            ldk,
            file,
            template,
        } => {
            if let (Some(template), Some(name)) = (template, &name) {
                return new_from_template(engine, name, &template, json).await;
            }
            let spec = match (file, name) {
                (Some(path), _) => {
                    let text = std::fs::read_to_string(&path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    let spec = NetworkSpec::from_toml(&text)?;
                    engine.create(&spec)?;
                    spec
                }
                (None, Some(name)) => {
                    let counts = [
                        (NodeKind::Lnd, lnd),
                        (NodeKind::Cln, cln),
                        (NodeKind::Litd, litd),
                        (NodeKind::Eclair, eclair),
                        (NodeKind::LdkServer, ldk),
                    ];
                    let spec = engine.draft(&name, &counts)?;
                    engine.create(&spec)?;
                    spec
                }
                (None, None) => bail!("give a name or --file"),
            };
            done(json, &spec, || {
                let names: Vec<_> = spec.nodes.iter().map(|n| n.name.as_str()).collect();
                format!("created {} with {}", spec.name, names.join(", "))
            })
        }
        Command::Templates => {
            let templates = engine.templates();
            let lines: Vec<_> = templates
                .iter()
                .map(|t| format!("{:<16}{}", t.id, t.description))
                .collect();
            done(json, &templates, || lines.join("\n"))
        }
        Command::Ls => {
            let networks = engine.list().await?;
            let lines = networks
                .iter()
                .map(|n| match &n.error {
                    Some(error) => format!("{:<24}{error}", n.name),
                    None => format!("{:<24}{}/{} running", n.name, n.running, n.nodes),
                })
                .collect::<Vec<_>>();
            done(json, &networks, || lines.join("\n"))
        }
        Command::Up { network } => {
            let started = Instant::now();
            engine.up(&network).await?;
            let seconds = started.elapsed().as_secs_f32();
            let result = serde_json::json!({ "network": network, "seconds": seconds });
            done(json, &result, || format!("{network} is up ({seconds:.1}s)"))
        }
        Command::Versions { kind } => {
            let versions = engine.available_versions(kind).await?;
            done(json, &versions, || versions.join("\n"))
        }
        Command::Startup {
            network,
            node,
            from,
            reset,
        } => {
            let mut spec = engine.spec(&network)?.node(&node)?.clone();
            let is_change = reset || from.is_some();
            let command = match from {
                Some(path) if path.as_os_str() == "-" => Some(io::read_to_string(io::stdin())?),
                Some(path) => Some(std::fs::read_to_string(path)?),
                None if reset => None,
                None => spec.command.take(),
            };
            let text = command
                .clone()
                .unwrap_or_else(|| engine.default_command(spec.kind));
            let result = serde_json::json!({ "node": node, "command": text });
            if !is_change {
                return done(json, &result, || text.trim_end().into());
            }
            spec.command = command;
            engine.configure_node(&network, spec)?;
            done(json, &result, || {
                format!("{node} will use it after `boltyard up {network}`")
            })
        }
        Command::SetVersion { network, node, tag } => {
            engine.set_node_version(&network, &node, &tag)?;
            let result = serde_json::json!({ "network": network, "node": node, "version": tag });
            done(json, &result, || {
                format!("{node} will run {tag} after `boltyard up {network}`")
            })
        }
        Command::Down { network } => {
            engine.down(&network).await?;
            done(json, &serde_json::json!({ "network": network }), || {
                format!("{network} stopped")
            })
        }
        Command::Rm { network, yes } => {
            let snapshots = match engine.snapshots(&network)?.len() {
                0 => String::new(),
                1 => ", including 1 snapshot".into(),
                n => format!(", including {n} snapshots"),
            };
            if !yes
                && !confirm(&format!(
                    "Delete `{network}` and all of its data{snapshots}?"
                ))?
            {
                bail!("cancelled");
            }
            engine.remove(&network).await?;
            done(json, &serde_json::json!({ "network": network }), || {
                format!("{network} deleted")
            })
        }
        Command::AddNode {
            network,
            kind,
            name,
        } => {
            let taken: Vec<_> = engine
                .spec(&network)?
                .nodes
                .into_iter()
                .map(|n| n.name)
                .collect();
            let mut node = engine.draft_node(kind, &taken)?;
            node.name = name.unwrap_or(node.name);
            engine.add_node(&network, node.clone())?;
            done(json, &node, || {
                format!("added {}, start it with `boltyard up {network}`", node.name)
            })
        }
        Command::StartNode { network, node } => {
            engine.start_node(&network, &node).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("{node} started")
            })
        }
        Command::StopNode { network, node } => {
            engine.stop_node(&network, &node).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("{node} stopped")
            })
        }
        Command::RenameNode {
            network,
            node,
            name,
        } => {
            engine.rename_node(&network, &node, &name).await?;
            done(json, &serde_json::json!({ "node": name }), || {
                format!("{node} is now {name}")
            })
        }
        Command::Tunnel {
            network,
            node,
            close: true,
        } => {
            engine.close_tunnel(&network, &node).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("the tunnel to {node} is closed")
            })
        }
        Command::Tunnel { network, node, .. } => {
            let tunnel = engine.open_tunnel(&network, &node).await?;
            done(json, &tunnel, || {
                format!(
                    "Wallet link: {}\nREST URL: {}\n{}: {}",
                    tunnel.link, tunnel.url, tunnel.secret.label, tunnel.secret.value
                )
            })
        }
        Command::Tor {
            network,
            node,
            off: true,
        } => {
            engine.set_tor(&network, &node, false).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("{node} no longer uses Tor")
            })
        }
        Command::Tor { network, node, .. } => {
            engine.set_tor(&network, &node, true).await?;
            let state = engine.state(&network).await?;
            let running = state.nodes.iter().any(|n| n.name == node && n.tor);
            if !running {
                return done(json, &serde_json::json!({ "node": node }), || {
                    format!("{node} uses Tor from its next start")
                });
            }
            let tor = engine.wait_for_tor(&network, &node).await?;
            done(json, &tor, || {
                format!(
                    "Wallet link: {}\nREST URL: {}\n{}: {}\nPeer address: {}\nSOCKS proxy: {}",
                    tor.link,
                    tor.url,
                    tor.secret.label,
                    tor.secret.value,
                    tor.peer.as_deref().unwrap_or("none"),
                    tor.socks
                )
            })
        }
        Command::Connect {
            network,
            node,
            files: true,
            ..
        } => {
            let folder = engine.save_keys(&network, &node).await?;
            done(json, &folder, || folder.display().to_string())
        }
        Command::Connect {
            network,
            node,
            login,
            env,
            ..
        } => {
            let mut info = engine.connect_info(&network, &node).await?;
            if let Some(name) = login {
                info.logins = vec![find_login(info.logins, &name)?];
            }
            let shown = info.logins.first().context("this node has no login")?;
            match env {
                true => done(json, &shown.env, || shown.env.clone()),
                false => done(json, &info, || connect_text(&info, shown)),
            }
        }
        Command::Web { network, node } => {
            let web = engine.web(&network, &node).await?;
            done(json, &web, || {
                format!("Web interface: {}\nPassword: {}", web.url, web.password)
            })
        }
        Command::LncAdd {
            network,
            node,
            label,
            admin,
            days,
            mailbox,
            any_certificate,
        } => {
            if !engine.spec(&network)?.node(&node)?.has_lnc() {
                engine.set_lnc(&network, &node, true).await?;
            }
            let new = NewLncSession {
                label,
                access: match admin {
                    true => LncAccess::Admin,
                    false => LncAccess::ReadOnly,
                },
                days,
                mailbox,
                any_certificate,
            };
            let session = engine.add_lnc_session(&network, &node, &new).await?;
            done(json, &session, || {
                format!(
                    "Pairing phrase: {}\nMailbox server: {}\nUse it within 10 minutes. It works for one app.",
                    session.phrase.as_deref().unwrap_or("none"),
                    session.mailbox
                )
            })
        }
        Command::LncLs { network, node, all } => {
            let mut sessions = engine.lnc_sessions(&network, &node).await?;
            sessions.retain(|s| all || s.ended_at.is_none());
            let line = |s: &LncSession| {
                let access = match s.access {
                    LncAccess::ReadOnly => "read-only",
                    LncAccess::Admin => "admin",
                };
                let status = match s.status {
                    LncStatus::Waiting => s.phrase.as_deref().unwrap_or("waiting"),
                    LncStatus::Paired => "paired",
                    LncStatus::Revoked => "revoked",
                    LncStatus::Expired => "expired",
                    LncStatus::Unused => "never used",
                };
                format!(
                    "{}  {:<20}{access:<11}{}  {status}",
                    s.id, s.label, s.mailbox
                )
            };
            done(json, &sessions, || {
                sessions.iter().map(line).collect::<Vec<_>>().join("\n")
            })
        }
        Command::LncRevoke { network, node, id } => {
            engine.revoke_lnc_session(&network, &node, &id).await?;
            done(json, &serde_json::json!({ "id": id }), || {
                format!("{id} can no longer use {node}")
            })
        }
        Command::Cashu {
            network,
            node,
            action,
        } => {
            match action.as_str() {
                "on" | "off" => engine.set_cashu(&network, &node, action == "on").await?,
                "publish" | "unpublish" => {
                    engine
                        .set_cashu_tunnel(&network, &node, action == "publish")
                        .await?
                }
                _ => (),
            }
            let mint = engine.cashu(&network, &node).await?;
            done(json, &mint, || match (&mint.url, &mint.public_url) {
                (Some(url), Some(public)) => format!("{url}\n{public}"),
                (Some(url), _) => url.clone(),
                _ if mint.enabled => "Cashu mint enabled. Start the node to use it.".into(),
                _ => "Cashu mint off".into(),
            })
        }
        Command::Lndhub {
            network,
            node,
            action,
        } => {
            match action.as_str() {
                "on" | "off" => engine.set_lndhub(&network, &node, action == "on").await?,
                "publish" | "unpublish" => {
                    engine
                        .set_lndhub_tunnel(&network, &node, action == "publish")
                        .await?
                }
                _ => (),
            }
            let hub = engine.lndhub(&network, &node).await?;
            done(json, &hub, || {
                let Some(url) = &hub.url else {
                    return match (&hub.error, hub.enabled) {
                        (Some(error), _) => error.clone(),
                        (_, true) => "LNDhub enabled. Start the node to use it.".into(),
                        _ => "LNDhub off".into(),
                    };
                };
                let addresses = [Some(url.clone()), hub.public_url.clone()];
                let accounts = hub.accounts.iter().map(account_line);
                addresses
                    .into_iter()
                    .flatten()
                    .chain(accounts)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Command::LndhubAdd {
            network,
            node,
            label,
            sats,
        } => {
            let login = engine.add_hub_account(&network, &node, &label).await?;
            if sats > 0 {
                engine
                    .fund_hub_account(&network, &node, &login, sats)
                    .await?;
            }
            show_account(json, engine, &network, &node, &login).await
        }
        Command::LndhubFund {
            network,
            node,
            login,
            sats,
        } => {
            engine
                .fund_hub_account(&network, &node, &login, sats)
                .await?;
            show_account(json, engine, &network, &node, &login).await
        }
        Command::LncOff { network, node } => {
            engine.set_lnc(&network, &node, false).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("{node} no longer uses Lightning Node Connect")
            })
        }
        Command::RemoveNode { network, node, yes } => {
            engine.spec(&network)?.node(&node)?;
            if !yes && !confirm(&format!("Delete `{node}` and all of its data?"))? {
                bail!("cancelled");
            }
            engine.remove_node(&network, &node).await?;
            done(json, &serde_json::json!({ "node": node }), || {
                format!("{node} deleted")
            })
        }
        Command::Status { network } => {
            let state = engine.state(&network).await?;
            done(json, &state, || render(&state))
        }
        Command::Snapshot { network, name } => {
            let started = Instant::now();
            let snapshot = engine.save_snapshot(&network, &name, None).await?;
            done(json, &snapshot, || {
                format!(
                    "{name} saved, {} ({:.1}s)",
                    megabytes(snapshot.size_bytes),
                    started.elapsed().as_secs_f32()
                )
            })
        }
        Command::Snapshots { network } => {
            let snapshots = engine.snapshots(&network)?;
            let line = |s: &Snapshot| {
                let (age, size) = (age(s.created_at), megabytes(s.size_bytes));
                format!("{:<33}{age:<16}{size:>10}", s.name)
            };
            done(json, &snapshots, || match snapshots.is_empty() {
                true => format!("no snapshots, save one with: boltyard snapshot {network} <name>"),
                false => snapshots.iter().map(line).collect::<Vec<_>>().join("\n"),
            })
        }
        Command::Restore {
            network,
            snapshot,
            yes,
        } => {
            let mut question =
                format!("Replace the current state of `{network}` with `{snapshot}`?");
            if engine.spec(&network)?.nodes.iter().any(NodeSpec::has_lnc) {
                question += " Apps that were revoked since then can connect again.";
            }
            if !yes && !confirm(&question)? {
                bail!("cancelled");
            }
            let started = Instant::now();
            engine.restore_snapshot(&network, &snapshot).await?;
            done(json, &serde_json::json!({ "snapshot": snapshot }), || {
                format!(
                    "{network} is back to {snapshot} ({:.1}s)",
                    started.elapsed().as_secs_f32()
                )
            })
        }
        Command::RenameSnapshot {
            network,
            snapshot,
            name,
        } => {
            engine.rename_snapshot(&network, &snapshot, &name).await?;
            done(json, &serde_json::json!({ "snapshot": name }), || {
                format!("{snapshot} is now {name}")
            })
        }
        Command::RemoveSnapshot {
            network,
            snapshot,
            yes,
        } => {
            if !yes && !confirm(&format!("Delete the snapshot `{snapshot}`?"))? {
                bail!("cancelled");
            }
            engine.remove_snapshot(&network, &snapshot).await?;
            done(json, &serde_json::json!({ "snapshot": snapshot }), || {
                format!("{snapshot} deleted")
            })
        }
        Command::Export {
            network,
            file,
            force,
        } => {
            let file = file.unwrap_or_else(|| format!("{network}.boltyard.zip").into());
            if !force && file.exists() {
                bail!("{} exists, pass --force to replace it", file.display());
            }
            let started = Instant::now();
            let exported = engine.export(&network, &file, None).await?;
            eprintln!(
                "note: the file contains the private keys of every node, share it only with people \
                 who may use them"
            );
            done(json, &exported, || {
                format!(
                    "{network} saved to {}, {} ({:.1}s)",
                    file.display(),
                    megabytes(exported.size_bytes),
                    started.elapsed().as_secs_f32()
                )
            })
        }
        Command::Import { file, name, check } => {
            let plan = engine.plan_import(&file).await?;
            if check {
                return done(json, &plan, || render_plan(&plan));
            }
            for note in &plan.notes {
                eprintln!("{}: {}", note_label(note.kind), note.text);
            }
            let started = Instant::now();
            let import = engine.import(&file, name.as_deref());
            tokio::pin!(import);
            let imported = tokio::select! {
                imported = &mut import => imported?,
                _ = tokio::signal::ctrl_c() => {
                    eprintln!("cancelling");
                    engine.cancel();
                    import.await?
                }
            };
            let name = &imported.name;
            done(json, &imported, || {
                format!(
                    "{name} imported ({:.1}s), start it with `boltyard up {name}`",
                    started.elapsed().as_secs_f32()
                )
            })
        }
        Command::Duplicate { network, name } => {
            let started = Instant::now();
            engine.duplicate(&network, &name).await?;
            eprintln!(
                "note: the nodes of both have the same keys, so only one of the two can run at a \
                 time"
            );
            done(json, &serde_json::json!({ "network": name }), || {
                format!(
                    "{network} copied to {name} ({:.1}s)",
                    started.elapsed().as_secs_f32()
                )
            })
        }
        Command::Mine {
            network,
            blocks,
            every,
        } => loop {
            let height = engine.mine(&network, blocks).await?;
            done(json, &serde_json::json!({ "height": height }), || {
                format!("height {height}")
            })?;
            match every {
                Some(every) => tokio::time::sleep(every).await,
                None => break Ok(()),
            }
        },
        Command::Simulate {
            network,
            every,
            min,
            max,
            from,
            to,
            count,
        } => {
            let payments = AutoPay {
                every: u32::try_from(every.as_secs())?,
                min_sat: min,
                max_sat: max,
                from,
                to,
            };
            simulate(engine, &network, &payments, count, json).await
        }
        Command::Fund {
            network,
            node,
            sats,
        } => {
            engine.fund(&network, &node, sats).await?;
            done(json, &serde_json::json!({ "sats": sats }), || {
                format!("{node} received {sats} sat")
            })
        }
        Command::Open {
            network,
            from,
            to,
            sats,
        } => {
            let channel = engine.open_channel(&network, &from, &to, sats).await?;
            let outpoint = channel.funding_outpoint.clone().unwrap_or_default();
            done(json, &channel, || {
                format!("{from} -> {to} open: {outpoint}")
            })
        }
        Command::Close {
            network,
            node,
            outpoint,
            force,
        } => {
            engine
                .close_channel(&network, &node, &outpoint, force)
                .await?;
            done(json, &serde_json::json!({ "closed": outpoint }), || {
                format!("closed {outpoint}")
            })
        }
        Command::Invoice {
            network,
            node,
            sats,
            memo,
            hold,
        } => {
            let msat = msat(sats)?;
            let invoice = match hold {
                true => {
                    engine
                        .create_hold_invoice(&network, &node, msat, &memo)
                        .await?
                }
                false => engine.create_invoice(&network, &node, msat, &memo).await?,
            };
            done(json, &invoice, || invoice.bolt11.clone())
        }
        Command::HoldLs { network, node } => {
            let invoices = engine.hold_invoices(&network, &node).await?;
            let line = |i: &HoldInvoice| {
                let status = format!("{:?}", i.status).to_lowercase();
                format!(
                    "{} {status:<9}{:>12} sat  {}",
                    i.payment_hash,
                    i.amount_msat / 1000,
                    i.memo
                )
            };
            done(json, &invoices, || match invoices.is_empty() {
                true => "no hold invoices".into(),
                false => invoices.iter().map(line).collect::<Vec<_>>().join("\n"),
            })
        }
        Command::Settle {
            network,
            node,
            payment_hash,
        } => {
            engine
                .settle_invoice(&network, &node, &payment_hash)
                .await?;
            done(
                json,
                &serde_json::json!({ "settled": payment_hash }),
                || format!("settled {payment_hash}"),
            )
        }
        Command::Cancel {
            network,
            node,
            payment_hash,
        } => {
            engine
                .cancel_invoice(&network, &node, &payment_hash)
                .await?;
            done(
                json,
                &serde_json::json!({ "canceled": payment_hash }),
                || format!("canceled {payment_hash}"),
            )
        }
        Command::Offer {
            network,
            node,
            sats,
            memo,
        } => {
            let msat = sats.map(msat).transpose()?;
            let offer = engine.create_offer(&network, &node, msat, &memo).await?;
            done(json, &offer, || offer.bolt12.clone())
        }
        Command::Pay {
            network,
            node,
            request,
            amount,
        } => {
            let amount = amount.map(msat).transpose()?;
            let payment = match Offer::is(&request) {
                true => engine.pay_offer(&network, &node, &request, amount).await?,
                false if amount.is_some() => bail!("only offers can be paid with --amount"),
                false => engine.pay_invoice(&network, &node, &request).await?,
            };
            done(json, &payment, || {
                if payment.held {
                    return format!(
                        "{} msat on hold until the receiver settles or cancels",
                        payment.amount_msat
                    );
                }
                format!(
                    "paid {} msat, fee {} msat",
                    payment.amount_msat, payment.fee_msat
                )
            })
        }
        Command::Payments { network } => {
            let payments = engine.payments(&network).await?;
            done(json, &payments, || {
                if payments.is_empty() {
                    return "no payments yet".into();
                }
                let lines: Vec<_> = payments.iter().map(render_route).collect();
                lines.join("\n")
            })
        }
        Command::Stats { network, duration } => stats(engine, &network, duration, json).await,
        Command::Logs {
            network,
            node,
            tail,
            follow,
        } => {
            let mut lines = engine.logs(&network, &node, tail, follow)?;
            let mut out = std::io::stdout().lock();
            while let Some(line) = lines.next().await {
                write!(out, "{}", line?)?;
            }
            Ok(())
        }
    }
}

async fn new_from_template(
    engine: &Engine,
    name: &str,
    template: &str,
    json: bool,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let (spec, channels) = engine.draft_template(name, template)?;
    engine.create(&spec)?;
    // Not part of the output, so that scripts can still read that.
    let report = |progress| match progress {
        SetupProgress::Starting => eprintln!("starting the nodes"),
        SetupProgress::Funding => eprintln!("giving the nodes money"),
        SetupProgress::Opening { done, total } => {
            eprintln!("opening channels, {done} of {total} done")
        }
        SetupProgress::Announcing => eprintln!("telling every node about the channels"),
    };
    engine
        .set_up(name, &channels, report)
        .await
        .with_context(|| format!("{name} was created, but is not complete"))?;
    let seconds = started.elapsed().as_secs_f32();
    done(json, &spec, || format!("{name} is ready ({seconds:.1}s)"))
}

/// Finds a login by its name, however it is written: `read-only`, `readonly` or `Read-only`.
fn find_login(logins: Vec<Login>, name: &str) -> anyhow::Result<Login> {
    let plain = |name: &str| name.to_lowercase().replace(['-', ' ', '_'], "");
    let names: Vec<_> = logins.iter().map(|l| l.name.to_lowercase()).collect();
    let found = logins.into_iter().find(|l| plain(&l.name) == plain(name));
    found.with_context(|| format!("no login `{name}`, only {}", names.join(", ")))
}

fn connect_text(info: &ConnectInfo, login: &Login) -> String {
    let mut lines = Vec::new();
    let mut add = |label: &str, value: &str| lines.push(format!("{label}: {value}"));
    for address in &info.addresses {
        add(&address.label, &address.value);
    }
    add("Login", &format!("{} ({})", login.name, login.about));
    for secret in &login.secrets {
        add(&secret.label, &secret.formats[0].value);
    }
    for link in &login.links {
        add(&link.label, &link.value);
    }
    if let Some(curl) = &login.curl {
        add("Try it", curl);
    }
    add("Shell", &info.shell);
    lines.join("\n")
}

fn done(
    json: bool,
    value: &impl serde::Serialize,
    text: impl FnOnce() -> String,
) -> anyhow::Result<()> {
    let output = if json {
        serde_json::to_string_pretty(value)?
    } else {
        text()
    };
    if !output.is_empty() {
        writeln!(std::io::stdout(), "{output}")?;
    }
    Ok(())
}

fn account_line(account: &HubAccount) -> String {
    let link = account.public_link.as_ref().unwrap_or(&account.link);
    format!(
        "{}  {:<20}{:>12} sat  {link}",
        account.login, account.label, account.balance_sat
    )
}

async fn show_account(
    json: bool,
    engine: &Engine,
    network: &str,
    node: &str,
    login: &str,
) -> anyhow::Result<()> {
    let accounts = engine.lndhub(network, node).await?.accounts;
    let account = accounts
        .iter()
        .find(|a| a.login == login)
        .context("the account is gone")?;
    done(json, account, || account_line(account))
}

fn confirm(question: &str) -> anyhow::Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("not a terminal, pass --yes to confirm");
    }
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("y"))
}

fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", (bytes as f64 / 1e6).max(1.0))
}

fn kind_label(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Bitcoind => "Bitcoin Core",
        NodeKind::Lnd => "LND",
        NodeKind::Cln => "Core Lightning",
        NodeKind::LdkServer => "LDK Server",
        NodeKind::Eclair => "Eclair",
        NodeKind::Litd => "Lightning Terminal",
    }
}

fn note_label(kind: NoteKind) -> &'static str {
    match kind {
        NoteKind::LeftOut => "left out",
        NoteKind::Changed => "changed",
        NoteKind::Warning => "warning",
    }
}

fn render_plan(plan: &ImportPlan) -> String {
    let source = match plan.source {
        ImportSource::Boltyard => "Boltyard",
        ImportSource::Polar => "Polar",
    };
    let size = megabytes(plan.size_bytes);
    let mut lines = vec![format!("{} from {source}, {size} of data", plan.name)];
    for node in &plan.nodes {
        let was = node.was.as_ref().map(|was| format!("  (was {was})"));
        lines.push(format!(
            "  {:<16}{:<20}{}{}",
            node.name,
            kind_label(node.kind),
            node.version,
            was.unwrap_or_default()
        ));
    }
    let notes = plan.notes.iter();
    lines.extend(notes.map(|n| format!("{}: {}", note_label(n.kind), n.text)));
    lines.join("\n")
}

/// How long ago something happened, in the largest unit that fits.
fn age(since: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let secs = now.unwrap_or_default().as_secs().saturating_sub(since);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

fn render_route(route: &Route) -> String {
    let outcome = match &route.failure {
        Some(failure) => format!("FAILED. {}", failure.reason),
        None => format!("fee {} msat", route.fee_msat),
    };
    let mut lines = vec![format!(
        "{} -> {}: {} msat, {outcome}",
        route.from, route.to, route.amount_msat
    )];
    for path in &route.paths {
        let mut line = format!("  {}", route.from);
        for hop in path {
            line += &format!(" -[{}]-> {}", hop.channel, hop.to);
        }
        if route.failure.is_some() {
            if !route.complete {
                line += " -> (not reported)";
            }
        } else if !route.complete && path.last().is_none_or(|h| h.to != route.to) {
            line += " -> (not reported yet)";
        }
        lines.push(line);
    }
    if let Some(at) = route.failure.as_ref().and_then(|f| f.at.as_ref()) {
        lines.push(format!(
            "  failed at {} -[{}]-> {}",
            at.from, at.channel, at.to
        ));
    }
    lines.join("\n")
}

fn render(state: &NetworkState) -> String {
    let mut lines = vec![format!(
        "{:<16}{:<10}{:>8}{:>16}{:>16}",
        "NODE", "STATUS", "HEIGHT", "ON-CHAIN SAT", "LIGHTNING SAT"
    )];
    for node in &state.nodes {
        let status = match node.status {
            NodeStatus::Stopped => "stopped",
            NodeStatus::Starting => "starting",
            NodeStatus::Running => "running",
        };
        let height = node
            .block_height
            .map_or_else(|| "-".into(), |h| h.to_string());
        let balance = node.balance;
        lines.push(format!(
            "{:<16}{status:<10}{height:>8}{:>16}{:>16}",
            node.name, balance.onchain_sat, balance.lightning_sat
        ));
        lines.extend(node.error.iter().map(|e| format!("  {e}")));
        lines.extend(node.channels.iter().filter(|c| c.opened_by_us).map(|c| {
            let peer = state
                .nodes
                .iter()
                .find(|n| n.info.as_ref().is_some_and(|i| i.pubkey == c.peer_pubkey))
                .map_or(c.peer_pubkey.as_str(), |n| &n.name);
            let state = format!("{:?}", c.state).to_lowercase();
            let (local, remote) = (c.local_msat / 1000, c.remote_msat / 1000);
            format!("  -> {peer:<12}{state:<10}{local} | {remote}")
        }));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn arguments_do_not_conflict() {
        Cli::command().debug_assert();
    }

    #[test]
    fn intervals_have_units() {
        for (text, seconds) in [("30s", 30), ("5m", 300), ("1h", 3600), ("45", 45)] {
            assert_eq!(parse_interval(text), Ok(Duration::from_secs(seconds)));
        }
        for bad in ["", "0s", "5 m", "-1s", "m", "1d", "99999999999999999999h"] {
            assert!(parse_interval(bad).is_err(), "{bad:?}");
        }
    }
}
