//! A real sshd on this machine for this user, on a free localhost port, with its own host key, a
//! client key and the environment a login on a server would have; and DevBench's settings that
//! name it as the machine `server`. Unix only.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct Sshd {
    pub root: PathBuf,
    /// The user's runtime folder there.
    pub run: PathBuf,
    /// The home folder logins there get.
    pub home: PathBuf,
    pub children: Vec<Child>,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn keygen(file: &Path) {
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(file)
        .status()
        .expect("ssh-keygen")
        .success();
    assert!(ok, "ssh-keygen");
}

fn sshd_program() -> PathBuf {
    ["/usr/sbin/sshd", "/usr/bin/sshd", "/usr/local/sbin/sshd"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .expect("sshd is installed (openssh-server)")
}

impl Sshd {
    /// Starts sshd and writes DevBench's settings for it to `<root>/app-config`, which
    /// `DEVBENCH_CONFIG_DIR` should name before `Core::load`.
    pub fn start(name: &str) -> Sshd {
        use std::os::unix::fs::PermissionsExt;
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let run = root.join("run");
        let home = root.join("home");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        keygen(&root.join("host_key"));
        keygen(&root.join("client_key"));
        std::fs::copy(root.join("client_key.pub"), root.join("authorized_keys")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let user =
            String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string();
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {r}/host_key\nPidFile {r}/sshd.pid\n\
             AuthorizedKeysFile {r}/authorized_keys\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nAllowStreamLocalForwarding yes\n\
             SetEnv XDG_RUNTIME_DIR={run} HOME={home}\n",
            r = root.display(),
            run = run.display(),
            home = home.display(),
        );
        std::fs::write(root.join("sshd_config"), config).unwrap();
        let sshd = Command::new(sshd_program())
            .args(["-D", "-e", "-f"])
            .arg(root.join("sshd_config"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let app = root.join("app-config");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("config.toml"),
            format!(
                "[[machines]]\nid = \"server\"\nname = \"Test server\"\nssh_host = \"127.0.0.1\"\nssh_port = {port}\n\
                 ssh_user = \"{user}\"\nssh_key = \"{}\"\n",
                root.join("client_key").display()
            ),
        )
        .unwrap();
        let host_key = std::fs::read_to_string(root.join("host_key.pub")).unwrap();
        std::fs::write(app.join("known_hosts"), format!("[127.0.0.1]:{port} {}", host_key.trim())).unwrap();
        Sshd { root, run, home, children: vec![sshd] }
    }

    pub fn app_config(&self) -> PathBuf {
        self.root.join("app-config")
    }
}
