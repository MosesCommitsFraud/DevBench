//! Errors that need more than a message: a host key that needs the user's decision.

/// A server's host key that is not trusted yet or has changed. Travels inside `anyhow::Error`
/// so the command layer can turn it into a structured error.
#[derive(Debug, Clone)]
pub struct HostKeyProblem {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    /// The key in OpenSSH format (`ssh-ed25519 AAAA...`).
    pub key: String,
    pub changed: bool,
}

impl std::fmt::Display for HostKeyProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.changed {
            write!(
                f,
                "The host key of {}:{} has CHANGED ({}). This can mean an attack, or that the server was reinstalled. \
                 Remove the old entry from known_hosts if the change is expected.",
                self.host, self.port, self.fingerprint
            )
        } else {
            write!(f, "Unknown host key for {}:{} ({})", self.host, self.port, self.fingerprint)
        }
    }
}

impl std::error::Error for HostKeyProblem {}
