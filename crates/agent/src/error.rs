//! One error type for both entry points.
//!
//! `Usage` is a bad argument (CLI: exit 2 + usage on stderr; MCP: JSON-RPC
//! `-32602`). `Runtime` is a failed operation (CLI: exit 1 + JSON on stderr;
//! MCP: JSON-RPC `-32603`) and carries the stable machine `code` when the core
//! error has one (`empty_query`, `parse:*`).

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Usage(String),
    Runtime { code: String, message: String },
}

impl Error {
    pub fn usage(message: impl Into<String>) -> Self {
        Error::Usage(message.into())
    }

    pub fn runtime(code: &str, message: impl Into<String>) -> Self {
        Error::Runtime {
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn code(&self) -> &str {
        match self {
            Error::Usage(_) => "usage",
            Error::Runtime { code, .. } => code,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Error::Usage(message) => message,
            Error::Runtime { message, .. } => message,
        }
    }

    /// Any core read error, including the registry's read-half errors (票
    /// #147), which convert into [`rstxt_core::agent_api::AgentError`].
    pub fn from_core(error: impl Into<rstxt_core::agent_api::AgentError>) -> Self {
        Error::runtime("data_unavailable", error.into().to_string())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for Error {}
