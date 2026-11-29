//! Errors as the frontend sees them: a plain message, or a host key that needs the user's decision.

use serde::Serialize;

use devbench_core::error::HostKeyProblem;

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppError {
    Error { message: String },
    HostKeyUnknown { message: String, host: String, port: u16, fingerprint: String, key: String },
    HostKeyChanged { message: String, host: String, port: u16, fingerprint: String },
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        if let Some(p) = e.chain().find_map(|c| c.downcast_ref::<HostKeyProblem>()) {
            let message = p.to_string();
            return if p.changed {
                AppError::HostKeyChanged {
                    message,
                    host: p.host.clone(),
                    port: p.port,
                    fingerprint: p.fingerprint.clone(),
                }
            } else {
                AppError::HostKeyUnknown {
                    message,
                    host: p.host.clone(),
                    port: p.port,
                    fingerprint: p.fingerprint.clone(),
                    key: p.key.clone(),
                }
            };
        }
        // "context: cause: cause" in one line.
        AppError::Error { message: format!("{e:#}") }
    }
}

pub type CmdResult<T> = Result<T, AppError>;
