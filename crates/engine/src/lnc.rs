//! Lightning Node Connect: apps reach a node with a pairing phrase, without an address, a
//! certificate or a macaroon.
//!
//! Lightning Terminal provides it. One runs next to every LND node that uses it and reaches LND over
//! the network, so the node itself stays an ordinary LND node. Nodes that are a Lightning Terminal
//! themselves need no second one. Apps and Lightning Terminal meet at a
//! mailbox server, which passes on messages that it cannot read.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boltyard_adapters::sub_servers;
use boltyard_core::{Error, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const IMAGE: &str = "lightninglabs/lightning-terminal:v0.18.0";
/// Where the node's volume is mounted. Sessions are kept there, so they last as long as its wallet.
pub const NODE_DIR: &str = "/node";
/// Where the one next to a node keeps its data.
pub const LIT_DIR: &str = "/node/boltyard-lnc";
/// The same folder, as seen from the data of the node.
const LIT_FOLDER: &str = "boltyard-lnc/";
/// The mailbox server of Lightning Labs, which every LNC app uses unless told otherwise.
pub const MAILBOX: &str = "mailbox.terminal.lightning.today:443";
/// Lightning Terminal gives up on a phrase that no app has used after this time.
const PAIRING_TIME: Duration = Duration::from_secs(600);
const DAY_SECS: u64 = 24 * 60 * 60;

/// What an app may do with a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum LncAccess {
    ReadOnly,
    Admin,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct NewLncSession {
    pub label: String,
    pub access: LncAccess,
    /// How long it lasts.
    pub days: u32,
    /// A mailbox server to use instead of [`MAILBOX`], as `host:port`.
    #[ts(optional)]
    pub mailbox: Option<String>,
    /// Accept any certificate from that server, for one that runs on a developer's computer.
    #[serde(default)]
    pub any_certificate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum LncStatus {
    /// No app has used the phrase yet.
    Waiting,
    Paired,
    Revoked,
    Expired,
    /// No app used the phrase in time.
    Unused,
}

/// Permission for one app to use a node.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct LncSession {
    pub id: String,
    pub label: String,
    pub access: LncAccess,
    pub status: LncStatus,
    /// What to enter in the app. Only while waiting for one, because it works only once.
    pub phrase: Option<String>,
    pub mailbox: String,
    /// In seconds since 1970, as are the others.
    #[ts(type = "number")]
    pub created_at: u64,
    /// When the phrase stops working if no app uses it.
    #[ts(type = "number")]
    pub pair_before: u64,
    #[ts(type = "number")]
    pub expires_at: u64,
    /// When it was revoked, expired or went unused. `None` while it can be used.
    #[ts(type = "number | null")]
    pub ended_at: Option<u64>,
    #[serde(skip)]
    #[ts(skip)]
    key: String,
}

/// LND's certificate is valid for the name that the node had at first, which can change, and for
/// `localhost`. So the connection to it goes through this container's own loopback interface.
const SCRIPT: &str = r#"
nc -lk -s 127.0.0.1 -p 10009 -e nc "$NODE" 10009 &
exec litd \
    --network=regtest \
    --lit-dir=/node/boltyard-lnc \
    --lnd-mode=remote \
    --remote.lnd.rpcserver=localhost:10009 \
    --remote.lnd.macaroonpath=/node/data/chain/bitcoin/regtest/admin.macaroon \
    --remote.lnd.tlscertpath=/node/tls.cert \
    --faraday-mode=disable \
    --loop-mode=disable \
    --pool-mode=disable \
    --taproot-assets-mode=disable \
    --autopilot.disable \
    --disableui
"#;

/// Whether a file in the data of a node is about apps that can use it, wherever its Lightning
/// Terminal runs.
pub fn holds_sessions(path: &str) -> bool {
    path.starts_with(LIT_FOLDER) || boltyard_adapters::holds_sessions(path)
}

/// Replaces what the image would run.
pub fn entrypoint() -> Vec<String> {
    ["sh", "-c", SCRIPT].map(String::from).into()
}

pub fn env(node: &str) -> Vec<String> {
    vec![format!("NODE={node}")]
}

// Arguments for `litcli`.

pub fn status() -> Vec<String> {
    vec!["status".into()]
}

pub fn list() -> Vec<String> {
    ["sessions", "list", "all"].map(String::from).into()
}

pub fn revoke(session: &LncSession) -> Vec<String> {
    ["sessions", "revoke", "--localpubkey", &session.key]
        .map(String::from)
        .into()
}

pub fn add(new: &NewLncSession) -> Result<Vec<String>> {
    let label = new.label.trim();
    if !(1..=50).contains(&label.chars().count()) || label.contains(char::is_control) {
        return Err(Error::invalid("give the session a name of 1-50 characters"));
    }
    if !(1..=365).contains(&new.days) {
        return Err(Error::invalid("a session can last between 1 and 365 days"));
    }
    let mailbox = new.mailbox.as_deref().unwrap_or(MAILBOX);
    let is_address = mailbox.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && !host.contains(|c: char| c == '/' || c.is_whitespace())
            && port.parse::<u16>().is_ok_and(|p| p > 0)
    });
    if !is_address {
        return Err(Error::invalid(format!(
            "`{mailbox}` is not a mailbox server, which looks like `mailbox.example.com:443`"
        )));
    }
    let access = match new.access {
        LncAccess::ReadOnly => "readonly",
        LncAccess::Admin => "admin",
    };
    let mut command: Vec<String> = ["sessions", "add"].map(String::from).into();
    command.extend([
        format!("--label={label}"),
        format!("--type={access}"),
        format!("--expiry={}", u64::from(new.days) * DAY_SECS),
        format!("--mailboxserveraddr={mailbox}"),
    ]);
    if new.any_certificate {
        command.push("--devserver".into());
    }
    Ok(command)
}

fn parse<'a, T: Deserialize<'a>>(output: &'a str) -> Result<T> {
    serde_json::from_str(output)
        .map_err(|e| Error::Runtime(format!("unexpected answer from Lightning Terminal: {e}")))
}

/// Whether sessions can be used yet, from the output of [`status`].
pub fn is_ready(output: &str) -> Result<bool> {
    let Some(mut servers) = sub_servers(output) else {
        return Ok(false);
    };
    let (Some(lnd), Some(lit)) = (servers.remove("lnd"), servers.remove("lit")) else {
        return Ok(false);
    };
    match [lnd.error, lit.error].into_iter().find(|e| !e.is_empty()) {
        Some(error) => Err(Error::node("Lightning Terminal", error)),
        None => Ok(lit.running),
    }
}

#[derive(Deserialize)]
struct RawSession {
    id: String,
    label: String,
    session_state: String,
    session_type: String,
    expiry_timestamp_seconds: String,
    created_at: String,
    /// Zero if it was not revoked.
    #[serde(default)]
    revoked_at: String,
    mailbox_server_addr: String,
    pairing_secret_mnemonic: String,
    local_public_key: String,
    remote_public_key: String,
}

impl RawSession {
    /// `None` if it was made by hand with permissions that Boltyard does not know.
    fn read(self, now: u64) -> Option<LncSession> {
        let access = match self.session_type.as_str() {
            "TYPE_MACAROON_READONLY" => LncAccess::ReadOnly,
            "TYPE_MACAROON_ADMIN" => LncAccess::Admin,
            _ => return None,
        };
        let paired = !self.remote_public_key.is_empty();
        let created_at: u64 = self.created_at.parse().ok()?;
        let pair_before = created_at + PAIRING_TIME.as_secs();
        let expires_at = self.expiry_timestamp_seconds.parse().ok()?;
        // It ends at the first of these. Lightning Terminal also revokes sessions that ran out.
        let (limit, ran_out) = if paired {
            (expires_at, LncStatus::Expired)
        } else {
            (pair_before.min(expires_at), LncStatus::Unused)
        };
        let revoked = self.session_state == "STATE_REVOKED";
        let revoked_at = self.revoked_at.parse().ok().filter(|at| *at > 0);
        let revoked_at = revoked.then(|| revoked_at.unwrap_or(limit));
        let (status, ended_at) = match revoked_at {
            Some(at) if at < limit => (LncStatus::Revoked, Some(at)),
            Some(_) => (ran_out, Some(limit)),
            None if now >= limit || self.session_state == "STATE_EXPIRED" => (ran_out, Some(limit)),
            None if paired => (LncStatus::Paired, None),
            None => (LncStatus::Waiting, None),
        };
        Some(LncSession {
            id: self.id,
            label: self.label,
            access,
            status,
            phrase: (status == LncStatus::Waiting).then_some(self.pairing_secret_mnemonic),
            mailbox: self.mailbox_server_addr,
            created_at,
            pair_before,
            expires_at,
            ended_at,
            key: self.local_public_key,
        })
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// The session in the output of [`add`].
pub fn added(output: &str) -> Result<LncSession> {
    #[derive(Deserialize)]
    struct Added {
        session: RawSession,
    }
    let added: Added = parse(output)?;
    added
        .session
        .read(now())
        .ok_or_else(|| Error::Runtime("Lightning Terminal created an unusable session".into()))
}

/// The sessions in the output of [`list`], newest first.
pub fn sessions(output: &str) -> Result<Vec<LncSession>> {
    #[derive(Deserialize)]
    struct Listed {
        sessions: Vec<RawSession>,
    }
    let now = now();
    let listed: Listed = parse(output)?;
    let mut sessions: Vec<_> = listed
        .sessions
        .into_iter()
        .filter_map(|s| s.read(now))
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.created_at));
    Ok(sessions)
}

#[cfg(test)]
mod tests {
    use boltyard_core::{NodeKind, NodeSpec};

    use super::*;

    fn new() -> NewLncSession {
        NewLncSession {
            label: "My app".into(),
            access: LncAccess::ReadOnly,
            days: 7,
            mailbox: None,
            any_certificate: false,
        }
    }

    fn raw(state: &str, app: &str) -> RawSession {
        RawSession {
            id: "1".into(),
            label: "app".into(),
            session_state: state.into(),
            session_type: "TYPE_MACAROON_ADMIN".into(),
            expiry_timestamp_seconds: "10000".into(),
            created_at: "1000".into(),
            revoked_at: "0".into(),
            mailbox_server_addr: MAILBOX.into(),
            pairing_secret_mnemonic: "ten words".into(),
            local_public_key: "02".into(),
            remote_public_key: app.into(),
        }
    }

    #[test]
    fn nodes_and_helpers_share_one_download() {
        let node = NodeSpec::new("alice", NodeKind::Litd);
        assert_eq!(boltyard_adapters::image(&node), IMAGE);
    }

    #[test]
    fn new_sessions_use_the_default_mailbox_and_limited_access() {
        let command = add(&new()).unwrap().join(" ");
        assert!(command.ends_with(
            "--label=My app --type=readonly --expiry=604800 \
             --mailboxserveraddr=mailbox.terminal.lightning.today:443"
        ));
    }

    #[test]
    fn mistakes_are_explained_before_anything_runs() {
        let bad = |change: fn(&mut NewLncSession)| {
            let mut session = new();
            change(&mut session);
            assert!(add(&session).is_err(), "{session:?}");
        };
        bad(|s| s.label = "  ".into());
        bad(|s| s.label = "a\nb".into());
        bad(|s| s.days = 0);
        bad(|s| s.days = 366);
        for mailbox in [
            "",
            "host",
            "host:",
            ":443",
            "host:0",
            "https://host:443",
            "a b:1",
        ] {
            let session = NewLncSession {
                mailbox: Some(mailbox.into()),
                ..new()
            };
            assert!(add(&session).is_err(), "{mailbox:?}");
        }
    }

    #[test]
    fn a_phrase_is_shown_only_while_it_works() {
        let session = raw("STATE_CREATED", "").read(1500).unwrap();
        assert_eq!(session.phrase.as_deref(), Some("ten words"));
        assert_eq!((session.pair_before, session.ended_at), (1600, None));
        assert_eq!(raw("STATE_CREATED", "").read(1600).unwrap().phrase, None);
        assert_eq!(raw("STATE_CREATED", "03").read(1500).unwrap().phrase, None);
    }

    #[test]
    fn ended_sessions_say_why_and_when() {
        let read = |state: &str, app: &str, revoked_at: &str, now| {
            let mut raw = raw(state, app);
            raw.revoked_at = revoked_at.into();
            let session = raw.read(now).unwrap();
            (session.status, session.ended_at)
        };
        use LncStatus::*;
        assert_eq!(read("STATE_CREATED", "03", "0", 9999), (Paired, None));
        assert_eq!(
            read("STATE_CREATED", "03", "0", 10000),
            (Expired, Some(10000))
        );
        assert_eq!(read("STATE_CREATED", "", "0", 5000), (Unused, Some(1600)));
        for app in ["", "03"] {
            assert_eq!(
                read("STATE_REVOKED", app, "1200", 20000),
                (Revoked, Some(1200))
            );
        }
        // Lightning Terminal revoked these by itself.
        assert_eq!(
            read("STATE_REVOKED", "", "1601", 5000),
            (Unused, Some(1600))
        );
        assert_eq!(
            read("STATE_REVOKED", "03", "10001", 20000),
            (Expired, Some(10000))
        );
    }

    #[test]
    fn readiness_reports_the_reason_of_a_failure() {
        let status = |running: bool, error: &str| {
            format!(
                r#"{{"sub_servers":{{"lnd":{{"running":true,"error":""}},
                "lit":{{"running":{running},"error":"{error}"}}}}}} {{"state":"SERVER_ACTIVE"}}"#
            )
        };
        assert!(is_ready(&status(true, "")).unwrap());
        assert!(!is_ready(&status(false, "")).unwrap());
        let error = is_ready(&status(false, "too old")).unwrap_err();
        assert!(error.to_string().contains("too old"));
    }
}
