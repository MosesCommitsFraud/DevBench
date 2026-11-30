//! The `claude-sandbox` runner's guard: before Claude uses a tool, this decides whether it may.
//! A path outside the session's folder is refused, for the file tools and for paths that appear
//! in shell commands.
//!
//! It guards against accidents, not against an agent that tries to get around it: a command
//! can build a path the guard never sees. The hard boundary is the sandbox of phase 6.
//!
//! Allowed outside the folder: the temp folder, the null device, and the operating system's own
//! folders, which a normal user cannot change anyway (reading `/usr/include` or
//! `C:\Windows\System32\drivers\etc\hosts` is fine).

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

pub struct Guard {
    root: PathBuf,
    allowed: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Guard {
    pub fn new(root: &Path) -> Guard {
        let mut allowed = vec![canonical(&std::env::temp_dir())];
        if cfg!(windows) {
            for var in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(dir) = std::env::var_os(var) {
                    allowed.push(canonical(Path::new(&dir)));
                }
            }
        } else {
            for dir in ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt", "/proc", "/sys", "/dev/null"] {
                allowed.push(PathBuf::from(dir));
            }
        }
        Guard { root: canonical(root), allowed, home: std::env::var_os("HOME").or_else(home_var).map(PathBuf::from) }
    }

    /// `None` lets the tool run; `Some(reason)` refuses it, with a reason for the agent.
    pub fn check(&self, tool: &str, input: &Value, cwd: &Path) -> Option<String> {
        let field = |name: &str| input.get(name).and_then(Value::as_str);
        let paths: Vec<String> = match tool {
            "Read" | "Write" | "Edit" | "MultiEdit" => field("file_path").into_iter().map(String::from).collect(),
            "NotebookEdit" | "NotebookRead" => field("notebook_path").into_iter().map(String::from).collect(),
            "Glob" | "Grep" | "LS" => field("path").into_iter().map(String::from).collect(),
            "Bash" | "PowerShell" => match field("command") {
                Some(cmd) => {
                    if let Some(var) = home_reference(cmd) {
                        return Some(format!(
                            "{var} points outside this session's folder ({}). Use paths inside it, or ask the user.",
                            self.root.display()
                        ));
                    }
                    command_paths(cmd)
                }
                None => vec![],
            },
            _ => vec![],
        };
        paths.iter().filter(|raw| !git_bash_system(raw)).find_map(|raw| {
            let path = self.resolve(raw, cwd);
            (!self.permitted(&path)).then(|| {
                format!(
                    "{raw} is outside this session's folder ({}). This session may only work inside it; ask the user to do this or to start a session there.",
                    self.root.display()
                )
            })
        })
    }

    fn permitted(&self, path: &Path) -> bool {
        inside(path, &self.root) || self.allowed.iter().any(|a| inside(path, a))
    }

    /// The path a tool would touch: `~` and Git Bash's `/c/...` expanded, relative paths taken
    /// from `cwd`, `.` and `..` removed, and symlinks of the part that exists followed.
    fn resolve(&self, raw: &str, cwd: &Path) -> PathBuf {
        let raw = raw.trim_matches(|c| c == '"' || c == '\'');
        let expanded = if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            self.home.clone().unwrap_or_default().join(rest)
        } else if raw == "~" {
            self.home.clone().unwrap_or_default()
        } else if let Some(p) = git_bash_drive(raw) {
            p
        } else {
            PathBuf::from(raw)
        };
        let joined = if expanded.is_absolute() || is_rooted(&expanded) { expanded } else { cwd.join(expanded) };
        canonical(&lexical(&joined))
    }
}

fn home_var() -> Option<std::ffi::OsString> {
    std::env::var_os("USERPROFILE")
}

/// Shell variables that name the user's folders: `$HOME`, `%USERPROFILE%`, `$env:APPDATA`, ...
fn home_reference(cmd: &str) -> Option<&'static str> {
    let lower = cmd.to_ascii_lowercase();
    [
        ("$home", "$HOME"),
        ("${home}", "$HOME"),
        ("%userprofile%", "%USERPROFILE%"),
        ("$env:userprofile", "$env:USERPROFILE"),
        ("%appdata%", "%APPDATA%"),
        ("$env:appdata", "$env:APPDATA"),
        ("%localappdata%", "%LOCALAPPDATA%"),
        ("$env:localappdata", "$env:LOCALAPPDATA"),
        ("%homedrive%", "%HOMEDRIVE%"),
        ("$env:homedrive", "$env:HOMEDRIVE"),
    ]
    .into_iter()
    .find(|(needle, _)| lower.contains(needle))
    .map(|(_, name)| name)
}

/// Words of a shell command that look like paths: absolute ones (`/x/y`, `C:\x`, `\\server\x`),
/// the home folder (`~`), and relative ones that climb out with `..`. Switches such as `/c` of
/// `cmd /c` and URLs are not paths.
fn command_paths(cmd: &str) -> Vec<String> {
    words(cmd)
        .iter()
        .flat_map(|w| w.split('='))
        .filter(|w| !w.is_empty() && !w.contains("://"))
        .filter(|w| {
            let unix_abs = w.starts_with('/') && w[1..].contains('/') || w.starts_with("//");
            let unix_root_word = w.starts_with('/') && w.len() > 2 && !cfg!(windows);
            let drive = w.len() >= 2 && w.as_bytes()[1] == b':' && w.as_bytes()[0].is_ascii_alphabetic();
            // `\\server\share`, `\\?\C:\x` or `\\.\pipe`; not a regex such as `\\(a|b)\\`.
            let unc = w
                .strip_prefix("\\\\")
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_alphanumeric() || c == '.' || c == '?');
            let home = *w == "~" || w.starts_with("~/") || w.starts_with("~\\");
            let climbs = w.split(['/', '\\']).any(|part| part == "..");
            unix_abs || unix_root_word || drive || unc || home || climbs
        })
        .map(String::from)
        .collect()
}

/// The words of a command the way a shell splits them: at spaces and at `; | & < > ( )`, but
/// not inside quotes, so `"C:\My Project\x"` stays one word (without its quotes).
fn words(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    for c in cmd.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() || ";|&<>()".contains(c) => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Git Bash's own folders on Windows (Claude runs its shell commands there): `/dev/null`,
/// `/tmp` and the folders of Git's installation, which are not the user's files.
fn git_bash_system(raw: &str) -> bool {
    cfg!(windows)
        && ["/dev/null", "/tmp", "/usr/", "/bin/", "/etc/", "/mingw64/", "/proc/"]
            .iter()
            .any(|p| raw == p.trim_end_matches('/') || raw.starts_with(p) || raw.starts_with(&format!("{p}/")))
}

/// Git Bash on Windows writes `C:\Users` as `/c/Users`.
fn git_bash_drive(raw: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let b = raw.as_bytes();
    (b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/'))
        .then(|| PathBuf::from(format!("{}:\\{}", b[1].to_ascii_uppercase() as char, raw.get(3..).unwrap_or(""))))
}

/// On Windows `\x` and `/x` are rooted on the current drive without being absolute.
fn is_rooted(p: &Path) -> bool {
    p.has_root()
}

/// Removes `.` and `..` without touching the file system.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Follows symlinks for the longest part of `p` that exists and keeps the rest as written, so a
/// link inside the folder that points out of it is seen for what it is.
fn canonical(p: &Path) -> PathBuf {
    let mut existing = p.to_path_buf();
    let mut rest = Vec::new();
    while !existing.as_os_str().is_empty() {
        if let Ok(c) = std::fs::canonicalize(&existing) {
            let mut out = strip_verbatim(c);
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    p.to_path_buf()
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\server\x` → `\\server\x`.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

fn inside(path: &Path, base: &Path) -> bool {
    if cfg!(windows) {
        let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
        let (p, b) = (norm(path), norm(base));
        p == b || p.starts_with(&format!("{b}\\"))
    } else {
        path.starts_with(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture {
        dir: PathBuf,
        guard: Guard,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            // Under the build folder, not the temp folder, which is allowed anyway.
            let base = lexical(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/guard-test").join(name));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("my project/src")).unwrap();
            std::fs::create_dir_all(base.join("other dir")).unwrap();
            let guard = Guard::new(&base.join("my project"));
            Fixture { dir: base, guard }
        }
        fn project(&self) -> PathBuf {
            self.dir.join("my project")
        }
        fn file(&self, path: &str) -> Option<String> {
            self.guard.check("Edit", &json!({ "file_path": path }), &self.project())
        }
        fn bash(&self, cmd: &str) -> Option<String> {
            self.guard.check("Bash", &json!({ "command": cmd }), &self.project())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn paths_inside_the_folder_pass() {
        let f = Fixture::new("inside");
        assert_eq!(f.file("src/main.rs"), None);
        assert_eq!(f.file("./src/../Cargo.toml"), None);
        assert_eq!(f.file(&f.project().join("src/new.rs").display().to_string()), None);
        assert_eq!(f.bash("cargo test && git status"), None);
        assert_eq!(f.bash("cat src/main.rs | grep fn > out.txt"), None);
    }

    #[test]
    fn climbing_out_is_refused() {
        let f = Fixture::new("climb");
        assert!(f.file("../other/x.txt").is_some());
        assert!(f.file("src/../../other/x.txt").is_some());
        assert!(f.bash(r#"rm -rf "../other dir""#).is_some());
        assert!(f.bash("cp src/main.rs ../../x").is_some());
    }

    #[test]
    fn absolute_paths_outside_are_refused() {
        let f = Fixture::new("absolute");
        let other = f.dir.join("other dir").join("x.txt").display().to_string();
        assert!(f.file(&other).is_some());
        assert!(f.bash(&format!("rm \"{other}\"")).is_some());
        assert!(f.guard.check("Read", &json!({ "file_path": other }), &f.project()).is_some());
        assert!(
            f.guard
                .check("Grep", &json!({ "pattern": "x", "path": f.dir.display().to_string() }), &f.project())
                .is_some()
        );
    }

    #[test]
    fn the_home_folder_is_refused() {
        let f = Fixture::new("home");
        assert!(f.file("~/.ssh/id_ed25519").is_some());
        assert!(f.bash("cat ~/.ssh/id_ed25519").is_some());
        assert!(f.bash("ls $HOME").is_some());
        assert!(f.bash("dir %USERPROFILE%\\Documents").is_some());
        assert!(f.bash("Get-ChildItem $env:APPDATA").is_some());
    }

    #[test]
    fn temp_and_null_and_switches_pass() {
        let f = Fixture::new("temp");
        let tmp = std::env::temp_dir().join("x.log").display().to_string();
        assert_eq!(f.file(&tmp), None);
        assert_eq!(f.bash("cargo build > /dev/null 2>&1"), None);
        assert_eq!(f.bash("curl https://example.com/a/b -o out.html"), None);
        if cfg!(windows) {
            assert_eq!(f.bash("cmd /c dir /s /b"), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_drives_unc_and_git_bash_paths() {
        let f = Fixture::new("windows");
        assert!(f.file(r"Z:\elsewhere\x").is_some());
        assert!(f.bash(r"del /q Z:\elsewhere\x").is_some());
        assert!(f.file(r"\\server\share\x").is_some());
        assert!(f.bash(r"copy x \\server\share\x").is_some());
        assert!(f.bash("rm -rf /z/elsewhere").is_some());
        // The same folder through Git Bash's spelling and in another case is still inside.
        let p = f.project().display().to_string();
        let bash_style = format!("/{}/{}", p[..1].to_lowercase(), p[3..].replace('\\', "/"));
        assert_eq!(f.bash(&format!("ls '{bash_style}/src'")), None, "{bash_style}");
        assert_eq!(f.file(&p.to_uppercase()), None);
        // The system's own folders may be read.
        let hosts = format!("{}\\System32\\drivers\\etc\\hosts", std::env::var("SystemRoot").unwrap());
        assert_eq!(f.guard.check("Read", &json!({ "file_path": hosts }), &f.project()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_folder_is_seen_through() {
        let f = Fixture::new("symlink");
        std::os::unix::fs::symlink(f.dir.join("other dir"), f.project().join("link")).unwrap();
        assert!(f.file("link/x.txt").is_some());
        assert_eq!(f.guard.check("Read", &json!({ "file_path": "/usr/include/stdio.h" }), &f.project()), None);
    }

    #[test]
    fn words_keep_quoted_spaces() {
        assert_eq!(words(r#"rm -rf "C:\My Project\x" 'a b'; ls"#), [r"rm", "-rf", r"C:\My Project\x", "a b", "ls"]);
        assert_eq!(words("a|b&&c>out.txt (d)"), ["a", "b", "c", "out.txt", "d"]);
        assert_eq!(words(r#"say "it's""#), ["say", "it's"]);
    }

    /// A session folder with a space in its name (`my project`): the path must not be cut at the
    /// space, neither into something outside (refusing what is inside) nor the other way round.
    #[test]
    fn quoted_paths_with_spaces() {
        let f = Fixture::new("spaces");
        let inside = f.project().join("sub dir").display().to_string();
        assert_eq!(f.bash(&format!("rm -rf \"{inside}\"")), None);
        assert_eq!(f.bash(&format!("Remove-Item -Recurse -Force '{inside}'")), None);
        let ps = format!(
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory('{inside}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
        );
        assert_eq!(f.bash(&ps), None);
        let outside = f.dir.join("other dir").join("x").display().to_string();
        let refused = f.bash(&format!("Remove-Item -Recurse \"{outside}\"")).expect("refused");
        assert!(refused.starts_with(&outside), "{refused}");
    }

    /// Commands an agent ran in a folder named `Backlog of Stuff`, which the guard refused.
    #[test]
    fn real_commands_in_a_folder_with_spaces() {
        let f = Fixture::new("real-spaces");
        let p = f.project().display().to_string();
        let bash_style =
            if cfg!(windows) { format!("/{}/{}", p[..1].to_lowercase(), p[3..].replace('\\', "/")) } else { p.clone() };
        let cd = format!(
            "cd \"{bash_style}\" && ls -la && find . -maxdepth 3 -not -path '*/node_modules*' -not -path '*/.git/*' | head -100"
        );
        assert_eq!(f.bash(&cd), None, "{cd}");
        let regex = r"Get-ChildItem -Recurse -File | Where-Object { $_.FullName -notmatch '\\(node_modules|\.git|\.next)\\' } | Format-Table";
        assert_eq!(f.guard.check("PowerShell", &json!({ "command": regex }), &f.project()), None);
        let target = f.project().join("Portfolio Attempts").join("portfolio").display().to_string();
        let delete = format!(
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory(\"{target}\", 'OnlyErrorDialogs', 'SendToRecycleBin'); Test-Path \"{target}\""
        );
        assert_eq!(f.guard.check("PowerShell", &json!({ "command": delete }), &f.project()), None, "{delete}");
        // A real share is still a path (on Windows; elsewhere `\\nas\backup` is a file name).
        if cfg!(windows) {
            assert!(f.bash(r"Get-ChildItem \\nas\backup").is_some());
        }
    }

    #[test]
    fn other_tools_are_not_judged() {
        let f = Fixture::new("other-tools");
        assert_eq!(f.guard.check("WebFetch", &json!({ "url": "https://example.com" }), &f.project()), None);
        assert_eq!(f.guard.check("TodoWrite", &json!({ "todos": [] }), &f.project()), None);
    }
}
