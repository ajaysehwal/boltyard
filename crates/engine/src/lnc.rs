//! Lightning Node Connect: apps reach a node with a pairing phrase, without an address, a
//! certificate or a macaroon.
//!
//! Lightning Terminal provides it. One runs next to every node that uses it and reaches LND over
//! the network, so the node itself stays an ordinary LND node. Apps and Lightning Terminal meet at a
//! mailbox server, which passes on messages that it cannot read.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boltyard_core::{Error, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const IMAGE: &str = "lightninglabs/lightning-terminal:v0.18.0";
/// Where the node's volume is mounted. Sessions are kept there, so they last as long as its wallet.
pub const NODE_DIR: &str = "/node";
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

/// Permission for one app to use a node.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct LncSession {
    pub id: String,
    pub label: String,
    pub access: LncAccess,
    /// What to enter in the app. `None` once an app has used it, because it works only once.
    pub phrase: Option<String>,
    pub mailbox: String,
    /// When the phrase stops working if no app uses it. In seconds since 1970, as are the others.
    #[ts(type = "number")]
    pub pair_before: u64,
    #[ts(type = "number")]
    pub expires_at: u64,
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

/// Replaces what the image would run.
pub fn entrypoint() -> Vec<String> {
    ["sh", "-c", SCRIPT].map(String::from).into()
}

pub fn env(node: &str) -> Vec<String> {
    vec![format!("NODE={node}")]
}

fn cli<const N: usize>(args: [&str; N]) -> Vec<String> {
    [
        "litcli",
        "--network=regtest",
        "--basedir=/node/boltyard-lnc",
    ]
    .into_iter()
    .chain(args)
    .map(String::from)
    .collect()
}

pub fn status() -> Vec<String> {
    cli(["status"])
}

pub fn list() -> Vec<String> {
    cli(["sessions", "list", "all"])
}

pub fn revoke(session: &LncSession) -> Vec<String> {
    cli(["sessions", "revoke", "--localpubkey", &session.key])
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
    let mut command = cli(["sessions", "add"]);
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
    #[derive(Deserialize)]
    struct Status {
        sub_servers: SubServers,
    }
    #[derive(Deserialize)]
    struct SubServers {
        lit: SubServer,
        lnd: SubServer,
    }
    #[derive(Deserialize)]
    struct SubServer {
        running: bool,
        error: String,
    }
    // The command prints a second object after this one.
    let status = serde_json::Deserializer::from_str(output)
        .into_iter::<Status>()
        .next();
    let Some(Ok(Status { sub_servers })) = status else {
        return Ok(false);
    };
    match [sub_servers.lnd.error, sub_servers.lit.error]
        .into_iter()
        .find(|e| !e.is_empty())
    {
        Some(error) => Err(Error::node("Lightning Terminal", error)),
        None => Ok(sub_servers.lit.running),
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
    mailbox_server_addr: String,
    pairing_secret_mnemonic: String,
    local_public_key: String,
    remote_public_key: String,
}

impl RawSession {
    /// `None` if it is over, or was made by hand with permissions that Boltyard does not know.
    fn usable(self, now: u64) -> Option<LncSession> {
        let access = match self.session_type.as_str() {
            "TYPE_MACAROON_READONLY" => LncAccess::ReadOnly,
            "TYPE_MACAROON_ADMIN" => LncAccess::Admin,
            _ => return None,
        };
        let paired = !self.remote_public_key.is_empty();
        let pair_before = self.created_at.parse::<u64>().ok()? + PAIRING_TIME.as_secs();
        let expires_at = self.expiry_timestamp_seconds.parse().ok()?;
        let open = matches!(
            self.session_state.as_str(),
            "STATE_CREATED" | "STATE_IN_USE"
        );
        (open && now < expires_at && (paired || now < pair_before)).then_some(LncSession {
            id: self.id,
            label: self.label,
            access,
            phrase: (!paired).then_some(self.pairing_secret_mnemonic),
            mailbox: self.mailbox_server_addr,
            pair_before,
            expires_at,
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
        .usable(now())
        .ok_or_else(|| Error::Runtime("Lightning Terminal created an unusable session".into()))
}

/// The sessions in the output of [`list`] that can still be used, newest first.
pub fn usable(output: &str) -> Result<Vec<LncSession>> {
    #[derive(Deserialize)]
    struct Listed {
        sessions: Vec<RawSession>,
    }
    let now = now();
    let listed: Listed = parse(output)?;
    let mut sessions: Vec<_> = listed
        .sessions
        .into_iter()
        .filter_map(|s| s.usable(now))
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.pair_before));
    Ok(sessions)
}

#[cfg(test)]
mod tests {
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
            mailbox_server_addr: MAILBOX.into(),
            pairing_secret_mnemonic: "ten words".into(),
            local_public_key: "02".into(),
            remote_public_key: app.into(),
        }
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
        let session = raw("STATE_CREATED", "").usable(1500).unwrap();
        assert_eq!(session.phrase.as_deref(), Some("ten words"));
        assert_eq!(session.pair_before, 1600);
        assert!(raw("STATE_CREATED", "").usable(1600).is_none());

        let paired = raw("STATE_CREATED", "03").usable(5000).unwrap();
        assert_eq!(paired.phrase, None);
        assert!(raw("STATE_CREATED", "03").usable(10000).is_none());
        assert!(raw("STATE_REVOKED", "03").usable(5000).is_none());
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
