//! devbenchd on a Linux server, set up from DevBench (docs/server.md):
//! - the program comes from DevBench's release of the same version (`devbenchd-linux-x86_64`),
//!   checked against the release signature before it goes anywhere;
//! - it goes to `~/.local/bin/devbenchd` over SFTP, replacing an older one in one step;
//! - a systemd user service starts it, and lingering keeps it running without a login;
//! - a check says what the server still lacks: git, gh and claude, each signed in.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::Core;
use crate::files::Location;
use crate::ssh::sh_quote;

/// The release file of devbenchd for Linux servers.
pub const ASSET: &str = "devbenchd-linux-x86_64";

/// Where a release's devbenchd and its signature are downloaded from.
pub fn release_urls(repository: &str, version: &str) -> (String, String) {
    let base = format!("https://github.com/{repository}/releases/download/v{version}/{ASSET}");
    (base.clone(), format!("{base}.sig"))
}

/// Checks a file against a minisign signature, both as the release signs them (base64 of the
/// minisign text), with the public key the app trusts (base64 as well).
pub fn verify(data: &[u8], signature_base64: &str, public_key_base64: &str) -> Result<()> {
    let text = |b64: &str| -> Result<String> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).context("not base64")?;
        String::from_utf8(bytes).context("not text")
    };
    let key = minisign_verify::PublicKey::decode(&text(public_key_base64)?).map_err(|e| anyhow!("the key: {e}"))?;
    let signature =
        minisign_verify::Signature::decode(&text(signature_base64)?).map_err(|e| anyhow!("the signature: {e}"))?;
    key.verify(data, &signature, true)
        .map_err(|_| anyhow!("The signature does not match: this is not DevBench's devbenchd."))
}

/// Downloads a release's devbenchd and checks its signature. Blocks while it downloads.
pub fn download_verified(repository: &str, version: &str, public_key_base64: &str) -> Result<Vec<u8>> {
    let (url, sig_url) = release_urls(repository, version);
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).build().into();
    let get = |url: &str, limit: u64| -> Result<Vec<u8>> {
        let mut response = agent.get(url).call().with_context(|| format!("downloading {url}"))?;
        Ok(response.body_mut().with_config().limit(limit).read_to_vec()?)
    };
    let data = get(&url, 512 * 1024 * 1024)?;
    let signature = String::from_utf8(get(&sig_url, 64 * 1024)?).context("the signature is not text")?;
    verify(&data, &signature, public_key_base64)?;
    Ok(data)
}

/// The systemd user service. `path` is the PATH devbenchd's sessions get: the user's login PATH,
/// so the agents and tools they installed are found.
pub fn unit(path: &str) -> String {
    format!(
        "[Unit]\nDescription=DevBench daemon (devbenchd): terminals and agent sessions that keep running\n\n\
         [Service]\nExecStart=%h/.local/bin/devbenchd\nEnvironment=PATH={path}\nRestart=on-failure\nRestartSec=5\n\n\
         [Install]\nWantedBy=default.target\n"
    )
}

/// One step of an install, as it went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallStep {
    pub what: String,
    pub ok: bool,
    /// What went wrong, or what to do by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallReport {
    pub steps: Vec<InstallStep>,
    /// The version now installed.
    pub version: Option<String>,
}

/// A program devbenchd needs on the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCheck {
    pub name: String,
    /// Its `--version` line; none when it is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Signed in, for gh and claude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    /// What to run on the server to fix what is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

/// devbenchd on a server, and what it needs there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// The installed version; none when it is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Its systemd user service runs.
    pub running: bool,
    /// It starts with the user's services.
    pub enabled: bool,
    /// It runs without a login (systemd lingering).
    pub lingering: bool,
    pub tools: Vec<ToolCheck>,
}

/// One script, run in the user's login shell so their PATH counts; prints `key=value` lines.
const STATUS: &str = r#"
printf 'devbenchd=%s\n' "$("$HOME/.local/bin/devbenchd" --version 2>/dev/null)"
printf 'active=%s\n' "$(systemctl --user is-active devbenchd 2>/dev/null)"
printf 'enabled=%s\n' "$(systemctl --user is-enabled devbenchd 2>/dev/null)"
printf 'linger=%s\n' "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)"
for t in git gh claude; do printf 'tool.%s=%s\n' "$t" "$("$t" --version 2>/dev/null | head -n 1)"; done
if command -v gh >/dev/null 2>&1; then gh auth status >/dev/null 2>&1; printf 'auth.gh=%s\n' "$?"; fi
if command -v claude >/dev/null 2>&1; then claude auth status >/dev/null 2>&1; printf 'auth.claude=%s\n' "$?"; fi
"#;

/// Runs `script` in the user's login shell.
fn login(script: &str) -> String {
    format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", sh_quote(script))
}

pub fn parse_status(out: &str) -> DaemonStatus {
    let get = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let tool = |name: &str, fix_missing: &str, fix_sign_in: Option<&str>| {
        let version = get(&format!("tool.{name}")).map(str::to_string);
        let signed_in = fix_sign_in.and(version.as_ref()).and_then(|_| get(&format!("auth.{name}"))).map(|c| c == "0");
        let fix = match (&version, signed_in) {
            (None, _) => Some(fix_missing.to_string()),
            (Some(_), Some(false)) => fix_sign_in.map(str::to_string),
            _ => None,
        };
        ToolCheck { name: name.into(), version, signed_in, fix }
    };
    DaemonStatus {
        version: get("devbenchd").and_then(|v| v.strip_prefix("devbenchd ")).map(str::to_string),
        running: get("active") == Some("active"),
        enabled: get("enabled") == Some("enabled"),
        lingering: get("linger") == Some("yes"),
        tools: vec![
            tool("git", "Install git with the system's package manager (sudo apt install git).", None),
            tool("gh", "Install the GitHub CLI: https://cli.github.com", Some("gh auth login")),
            tool("claude", "npm install -g @anthropic-ai/claude-code", Some("claude auth login")),
        ],
    }
}

/// How an install goes on the server.
#[derive(Debug, Clone, Copy)]
pub struct InstallOptions {
    /// Set up and (re)start the systemd user service and lingering. Off: only the program goes
    /// there (tests, or a server without systemd).
    pub start: bool,
}

impl Core {
    /// What devbenchd and its tools look like on a machine.
    pub async fn daemon_status(&self, machine: &str) -> Result<DaemonStatus> {
        let out = self.exec(machine, None, &login(STATUS), Duration::from_secs(60)).await?;
        Ok(parse_status(&out.stdout))
    }

    /// Puts `program` (a checked devbenchd for Linux, see [`download_verified`]) on a machine as
    /// `~/.local/bin/devbenchd` and starts it as a systemd user service that runs without a login.
    /// A step that cannot be done here (lingering needs an administrator on some systems) says
    /// what to run by hand instead of failing the rest.
    pub async fn install_daemon(
        &self,
        machine: &str,
        program: &[u8],
        options: InstallOptions,
    ) -> Result<InstallReport> {
        let ask = |cmd: String| async move { self.exec(machine, None, &cmd, Duration::from_secs(60)).await };
        let mut steps = vec![];
        let system = ask("uname -sm".into()).await?;
        let system = system.stdout.trim().to_string();
        if !(system.starts_with("Linux") && system.ends_with("x86_64")) {
            bail!("devbenchd for servers is built for Linux on x86_64; this machine is {system}.");
        }
        let home = ask(r#"printf '%s' "$HOME""#.into()).await?.stdout.trim().to_string();
        if !home.starts_with('/') {
            bail!("The server did not say where the home folder is.");
        }
        let bin = format!("{home}/.local/bin");
        let units = format!("{home}/.config/systemd/user");
        let made = ask(format!("mkdir -p {} {}", sh_quote(&bin), sh_quote(&units))).await?;
        if made.code != Some(0) {
            bail!("Making {bin}: {}", made.stderr.trim());
        }

        // a new file first, then one rename: a running devbenchd keeps its program until it restarts
        let fs = self.fs(&Location::Remote { machine: machine.into(), vm: None }).await?;
        let fresh = format!("{bin}/devbenchd.new");
        fs.write_all(&fresh, program).await.context("uploading devbenchd")?;
        let target = format!("{bin}/devbenchd");
        let placed =
            ask(format!("chmod 755 {f} && mv -f {f} {t}", f = sh_quote(&fresh), t = sh_quote(&target))).await?;
        if placed.code != Some(0) {
            bail!("Putting devbenchd in place: {}", placed.stderr.trim());
        }
        steps.push(InstallStep { what: format!("devbenchd in {target}"), ok: true, note: None });

        if options.start {
            // the sessions find what the user installed: their login PATH, with the program's folder
            let path = ask(login(r#"printf '%s' "$PATH""#)).await?.stdout.trim().to_string();
            let path = if path.split(':').any(|p| p == bin) { path } else { format!("{bin}:{path}") };
            fs.write_all(&format!("{units}/devbenchd.service"), unit(&path).as_bytes())
                .await
                .context("writing the service")?;
            let linger = ask(r#"loginctl enable-linger "$(id -un)""#.into()).await?;
            steps.push(InstallStep {
                what: "keeps running without a login (lingering)".into(),
                ok: linger.code == Some(0),
                note: (linger.code != Some(0)).then(|| {
                    format!("Run once on the server: sudo loginctl enable-linger $USER ({})", linger.stderr.trim())
                }),
            });
            let start =
                ask("systemctl --user daemon-reload && systemctl --user enable devbenchd && systemctl --user restart devbenchd".into())
                    .await?;
            steps.push(InstallStep {
                what: "systemd user service devbenchd started".into(),
                ok: start.code == Some(0),
                note: (start.code != Some(0)).then(|| format!("systemctl --user: {}", start.stderr.trim())),
            });
        }
        let version = ask(format!("{} --version", sh_quote(&target))).await?;
        let version = version.stdout.trim().strip_prefix("devbenchd ").map(str::to_string);
        Ok(InstallReport { steps, version })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // made for this test only with `cargo packager signer`: a public key, a file and its signature
    const KEY: &str = include_str!("../tests/data/minisign-test.pub");
    const SIGNATURE: &str = include_str!("../tests/data/minisign-test.bin.sig");
    const FILE: &[u8] = include_bytes!("../tests/data/minisign-test.bin");

    #[test]
    fn only_a_signed_program_passes() {
        verify(FILE, SIGNATURE, KEY).unwrap();
        assert!(verify(b"devbenchd test binary, changed\n", SIGNATURE, KEY).is_err());
        assert!(verify(FILE, "not base64!", KEY).is_err());
        // the app's own key did not sign this file
        let app_key = include_str!("../../../apps/desktop/resources/update-key.pub");
        assert!(verify(FILE, SIGNATURE, app_key).is_err());
    }

    #[test]
    fn the_release_names_the_file_by_version() {
        let (file, sig) = release_urls("owner/devbench", "0.5.0");
        assert_eq!(file, "https://github.com/owner/devbench/releases/download/v0.5.0/devbenchd-linux-x86_64");
        assert_eq!(sig, format!("{file}.sig"));
    }

    #[test]
    fn the_service_runs_the_program_with_the_users_path() {
        let unit = unit("/home/you/.local/bin:/usr/bin");
        assert!(unit.contains("ExecStart=%h/.local/bin/devbenchd\n"));
        assert!(unit.contains("Environment=PATH=/home/you/.local/bin:/usr/bin\n"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn the_status_says_what_is_missing_and_how_to_fix_it() {
        let out = "devbenchd=devbenchd 0.5.0\nactive=active\nenabled=enabled\nlinger=yes\n\
                   tool.git=git version 2.43.0\ntool.gh=gh version 2.60.0 (2026-01-01)\ntool.claude=\nauth.gh=1\n";
        let s = parse_status(out);
        assert_eq!(s.version.as_deref(), Some("0.5.0"));
        assert!(s.running && s.enabled && s.lingering);
        let tools: Vec<_> =
            s.tools.iter().map(|t| (t.name.as_str(), t.version.is_some(), t.signed_in, t.fix.clone())).collect();
        assert_eq!(
            tools,
            [
                ("git", true, None, None),
                ("gh", true, Some(false), Some("gh auth login".into())),
                ("claude", false, None, Some("npm install -g @anthropic-ai/claude-code".into())),
            ]
        );
        let none = parse_status("devbenchd=\nactive=inactive\nenabled=\nlinger=no\n");
        assert_eq!((none.version, none.running, none.lingering), (None, false, false));
    }
}
