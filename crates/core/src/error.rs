/// The one error type that crosses crate boundaries.
///
/// Variants describe what a caller can do about the failure, not which library raised it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request itself is wrong; retrying it unchanged cannot help.
    #[error("{0}")]
    Invalid(String),
    #[error("{what} `{name}` not found")]
    NotFound { what: &'static str, name: String },
    /// Docker is missing, stopped, or refused the request.
    #[error("docker: {0}")]
    Runtime(String),
    /// A node answered with an error of its own.
    #[error("{node}: {message}")]
    Node { node: String, message: String },
    /// A node did not answer, usually because it is still starting.
    #[error("{node} is unreachable: {message}")]
    Unreachable { node: String, message: String },
    /// One step of something larger went wrong.
    #[error("{step} failed: {source}")]
    Step { step: String, source: Box<Error> },
    #[error("timed out waiting for {0}")]
    Timeout(String),
    #[error("{context}: {source}")]
    Io {
        context: String,
        source: std::io::Error,
    },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    pub fn node(node: impl Into<String>, message: impl ToString) -> Self {
        Self::Node {
            node: node.into(),
            message: message.to_string(),
        }
    }

    pub fn unreachable(node: impl Into<String>, message: impl ToString) -> Self {
        Self::Unreachable {
            node: node.into(),
            message: message.to_string(),
        }
    }
}
