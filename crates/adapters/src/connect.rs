//! Builds what the drivers show to developers who connect their own software.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use boltyard_core::{Credential, NodeAccess, NodeKind, Result, Secret};

/// Something that is not readable, such as a macaroon.
pub fn binary(label: &str, file: &str, content: Vec<u8>) -> Secret {
    Secret {
        label: label.into(),
        file: Some(file.into()),
        formats: vec![
            Credential::new("Hex", hex::encode(&content)),
            Credential::new("Base64", BASE64.encode(&content)),
        ],
        content,
    }
}

/// Something that is used as it is, such as a password.
pub fn text(label: &str, file: Option<&str>, content: &str) -> Secret {
    Secret {
        label: label.into(),
        file: file.map(Into::into),
        formats: vec![Credential::new("Text", content)],
        content: content.into(),
    }
}

/// A certificate or its key.
pub fn pem(label: &str, file: &str, content: Vec<u8>) -> Secret {
    let mut secret = binary(label, file, content);
    let text = String::from_utf8_lossy(&secret.content).trim().to_owned();
    secret.formats.reverse();
    secret.formats.insert(0, Credential::new("PEM", text));
    secret
}

/// The address of an API. `host` is the name of this computer that its certificate is valid for.
pub fn address(
    access: &dyn NodeAccess,
    label: &str,
    scheme: &str,
    host: &str,
    port: u16,
) -> Result<Credential> {
    let port = access.host_port(port)?;
    Ok(Credential::new(label, format!("{scheme}{host}:{port}")))
}

/// Lines for a `.env` file. None of the values need quotes.
pub fn env(lines: &[(&str, &str)]) -> String {
    let lines: Vec<_> = lines.iter().map(|(k, v)| format!("{k}={v}")).collect();
    lines.join("\n")
}

/// Pages about the APIs of an implementation.
pub fn docs(kind: NodeKind) -> Vec<Credential> {
    let pages: &[(&str, &str)] = match kind {
        NodeKind::Bitcoind => &[(
            "RPC",
            "https://developer.bitcoin.org/reference/rpc/index.html",
        )],
        NodeKind::Lnd => &[(
            "gRPC and REST",
            "https://lightning.engineering/api-docs/api/lnd/",
        )],
        NodeKind::Litd => &[
            ("LND", "https://lightning.engineering/api-docs/api/lnd/"),
            (
                "Lightning Terminal",
                "https://lightning.engineering/api-docs/api/lit/",
            ),
            (
                "Taproot Assets",
                "https://lightning.engineering/api-docs/api/taproot-assets/",
            ),
        ],
        NodeKind::Cln => &[
            ("REST", "https://docs.corelightning.org/docs/rest"),
            ("gRPC", "https://docs.corelightning.org/docs/grpc"),
        ],
        NodeKind::LdkServer => &[("gRPC", "https://github.com/lightningdevkit/ldk-server")],
        NodeKind::Eclair => &[("API", "https://acinq.github.io/eclair")],
    };
    pages
        .iter()
        .map(|(l, url)| Credential::new(*l, *url))
        .collect()
}
