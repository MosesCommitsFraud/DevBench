//! Screens on other machines for proofs: a VM's or a machine's own desktop, over the VNC
//! connections DevBench already makes (through SSH, see devbench-core), and the VM snapshot a
//! proof can start from. The machines are the user's, from DevBench's settings.
//!
//! devbenchd's proof requests run on blocking threads, so these wait for the async work on the
//! daemon's runtime.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use devbench_core::Core;
use devbench_core::ssh::sh_quote;
use devbench_core::vncclient::Screen;
use devbench_proto::ProofAt;

use crate::capture::{self, Rgba};

/// The snapshot proofs with `reset` return to.
pub const SNAPSHOT: &str = "devbench-clean";

/// The longest side asked of a remote screen: its real size for any usual monitor.
const FULL_SIDE: usize = 8192;

#[derive(Default)]
pub struct Remote {
    core: OnceLock<Arc<Core>>,
    /// Open VNC connections by lease key, kept for the next picture.
    screens: Mutex<HashMap<String, Arc<Screen>>>,
}

fn runtime() -> Result<tokio::runtime::Handle> {
    tokio::runtime::Handle::try_current().context("devbenchd's runtime")
}

impl Remote {
    fn core(&self) -> Arc<Core> {
        self.core
            .get_or_init(|| {
                let (core, err) = Core::load();
                if let Some(e) = err {
                    log::warn!("DevBench's settings: {e}");
                }
                Arc::new(core)
            })
            .clone()
    }

    /// The machine's and VM's names as the user calls them, from DevBench's settings.
    pub fn describe(&self, at: &ProofAt) -> Result<String> {
        let core = self.core();
        core.refresh_config()?;
        let cfg = core.config();
        Ok(match at {
            ProofAt::Local => "this PC".into(),
            ProofAt::Vm { machine, vm } => {
                let m = cfg.machine(machine)?;
                format!("the VM {} on {}", m.vm(vm)?.name, m.name)
            }
            ProofAt::Desktop { machine } => {
                let m = cfg.machine(machine)?;
                if m.desktop_vnc_port == 0 {
                    bail!("{} has no desktop in DevBench's settings (its VNC port).", m.name);
                }
                format!("the desktop of {}", m.name)
            }
        })
    }

    /// A picture of a VM's or machine's screen, at its own size.
    pub fn screenshot(&self, at: &ProofAt) -> Result<Rgba> {
        let key = at.key();
        let core = self.core();
        core.refresh_config()?;
        let open = self.screens.lock().unwrap().get(&key).filter(|s| s.is_alive()).cloned();
        let rt = runtime()?;
        let screen = match open {
            Some(s) => s,
            None => {
                let at = at.clone();
                let core2 = core.clone();
                let screen = rt.block_on(async move {
                    let cfg = core2.config();
                    let (conn, ch, password) = match &at {
                        ProofAt::Vm { machine, vm } => {
                            let password = cfg.machine(machine)?.vm(vm)?.vnc_password.clone();
                            let (conn, ch, _) = core2.vnc_channel(machine, vm).await?;
                            (conn, ch, password)
                        }
                        ProofAt::Desktop { machine } => {
                            let (conn, ch, _) = core2.machine_vnc_channel(machine).await?;
                            (conn, ch, String::new())
                        }
                        ProofAt::Local => bail!("this PC's screen is not taken over VNC"),
                    };
                    Screen::connect(conn, ch, password).await
                })?;
                let screen = Arc::new(screen);
                self.screens.lock().unwrap().insert(key, screen.clone());
                screen
            }
        };
        let shot = rt.block_on(screen.screenshot(FULL_SIDE))?;
        capture::decode(&shot.png)
    }

    /// Returns a VM to its snapshot, running.
    pub fn revert(&self, machine: &str, vm: &str) -> Result<()> {
        let cmd = self.virsh(machine, vm, &format!("snapshot-revert {{vm}} {SNAPSHOT} --running"))?;
        self.run(machine, &cmd, Duration::from_secs(180))
            .with_context(|| format!("returning the VM to its snapshot {SNAPSHOT}"))?;
        // The VNC connection may not survive the revert.
        self.screens.lock().unwrap().remove(&ProofAt::Vm { machine: machine.into(), vm: vm.into() }.key());
        Ok(())
    }

    /// Takes the VM's snapshot, replacing an older one.
    pub fn snapshot(&self, machine: &str, vm: &str) -> Result<()> {
        let delete = self.virsh(machine, vm, &format!("snapshot-delete {{vm}} {SNAPSHOT}"))?;
        let create = self.virsh(machine, vm, &format!("snapshot-create-as {{vm}} {SNAPSHOT} --atomic"))?;
        self.run(machine, &format!("{delete} >/dev/null 2>&1; {create}"), Duration::from_secs(300))
            .with_context(|| format!("taking the snapshot {SNAPSHOT}"))
    }

    /// `virsh -c <uri> <args>` for the VM, `{vm}` in `args` standing for its libvirt name.
    fn virsh(&self, machine: &str, vm: &str, args: &str) -> Result<String> {
        let core = self.core();
        core.refresh_config()?;
        let cfg = core.config();
        let v = cfg.machine(machine)?.vm(vm)?;
        Ok(virsh_line(&v.libvirt_uri, &v.libvirt_name, args))
    }

    fn run(&self, machine: &str, cmd: &str, timeout: Duration) -> Result<()> {
        let core = self.core();
        let (machine, cmd) = (machine.to_string(), cmd.to_string());
        let out = runtime()?.block_on(async move { core.exec(&machine, None, &cmd, timeout).await })?;
        if out.code != Some(0) {
            let msg = if out.stderr.trim().is_empty() { out.stdout.trim() } else { out.stderr.trim() };
            return Err(anyhow!("{msg}"));
        }
        Ok(())
    }
}

pub fn virsh_line(uri: &str, name: &str, args: &str) -> String {
    format!("LC_ALL=C virsh -c {} {}", sh_quote(uri), args.replace("{vm}", &sh_quote(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virsh_lines_quote_the_vm() {
        assert_eq!(
            virsh_line("qemu:///system", "win 11", &format!("snapshot-revert {{vm}} {SNAPSHOT} --running")),
            "LC_ALL=C virsh -c 'qemu:///system' snapshot-revert 'win 11' devbench-clean --running"
        );
    }

    /// Run by hand against a machine from DevBench's settings:
    /// `DEVBENCH_PROOF_VM=<machine>/<vm>` and/or `DEVBENCH_PROOF_DESKTOP=<machine>`, then
    /// `cargo test -p devbenchd --bins real_remote_screens -- --ignored --nocapture`. Writes the
    /// pictures to the temp folder.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a machine from DevBench's settings"]
    async fn real_remote_screens() {
        let mut targets = vec![];
        if let Ok(v) = std::env::var("DEVBENCH_PROOF_VM") {
            let (machine, vm) = v.split_once('/').expect("<machine>/<vm>");
            targets.push(ProofAt::Vm { machine: machine.into(), vm: vm.into() });
        }
        if let Ok(m) = std::env::var("DEVBENCH_PROOF_DESKTOP") {
            targets.push(ProofAt::Desktop { machine: m });
        }
        assert!(!targets.is_empty(), "set DEVBENCH_PROOF_VM or DEVBENCH_PROOF_DESKTOP");
        let remote = Arc::new(Remote::default());
        for (n, at) in targets.into_iter().enumerate() {
            let r = remote.clone();
            let (words, img) =
                tokio::task::spawn_blocking(move || (r.describe(&at).unwrap(), r.screenshot(&at).unwrap()))
                    .await
                    .unwrap();
            let file = std::env::temp_dir().join(format!("devbench-remote-{n}.png"));
            std::fs::write(&file, capture::encode(&capture::shrink(&img, 800)).unwrap()).unwrap();
            eprintln!("{words}: {}x{} -> {}", img.width, img.height, file.display());
        }
    }

    #[test]
    fn lease_keys_go_both_ways() {
        for at in [
            ProofAt::Local,
            ProofAt::Vm { machine: "server".into(), vm: "win".into() },
            ProofAt::Desktop { machine: "server".into() },
        ] {
            assert_eq!(ProofAt::from_key(&at.key()), Some(at));
        }
    }
}
