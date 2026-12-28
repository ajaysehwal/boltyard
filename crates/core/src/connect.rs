use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Credential;

/// Everything a developer needs to use a node from their own software.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectInfo {
    /// Where this computer reaches the APIs of the node.
    pub addresses: Vec<Credential>,
    /// What can be used to log in, the one that allows the most first.
    pub logins: Vec<Login>,
    pub certificates: Vec<Secret>,
    /// Runs the node's own command-line client.
    pub shell: String,
    /// Pages about the APIs of the node.
    pub docs: Vec<Credential>,
}

/// One way to log in to a node, and what it allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Login {
    pub name: String,
    pub about: String,
    pub secrets: Vec<Secret>,
    /// Links that hold the address and the secret, for apps that take both at once.
    pub links: Vec<Credential>,
    /// Lines for a `.env` file.
    pub env: String,
    /// A command that uses the REST API, if this login allows something simple to ask.
    pub curl: Option<String>,
}

/// A key, macaroon or certificate, in every form that software may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Secret {
    pub label: String,
    /// What it is called when it is saved as a file. `None` if nothing reads it from one.
    pub file: Option<String>,
    /// The usual form first.
    pub formats: Vec<Credential>,
    /// What such a file holds.
    #[serde(skip)]
    #[ts(skip)]
    pub content: Vec<u8>,
}

impl Secret {
    /// The value in one form, such as `Hex`.
    pub fn format(&self, name: &str) -> Option<&str> {
        let format = self.formats.iter().find(|f| f.label == name)?;
        Some(&format.value)
    }
}
