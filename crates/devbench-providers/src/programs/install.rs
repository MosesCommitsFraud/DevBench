//! How a program was installed, read from where it lies, and its versions. The update always goes
//! through the tool that installed it: an npm install is not moved to another package manager
//! behind the user's back. An install DevBench cannot place gets no button, only the command to run
//! by hand.

use std::collections::HashSet;
use std::sync::OnceLock;

use devbench_proto::{Install, InstallKind, ProviderId};
use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub id: ProviderId,
    /// The command on the PATH.
    pub command: &'static str,
    pub name: &'static str,
    /// Its package in the npm registry; the version there is the newest release.
    pub package: &'static str,
    /// What Homebrew calls it, and whether it is a cask.
    pub brew: (&'static str, bool),
    pub winget: &'static str,
    pub chocolatey: &'static str,
    /// The program's own installer put it here: one of these is part of its path.
    pub native_paths: &'static [&'static str],
    /// What the program is called with to update itself.
    pub native_update: &'static [&'static str],
    /// How to sign in, in a terminal.
    pub sign_in: &'static str,
}

pub const PROGRAMS: [Program; 3] = [
    Program {
        id: ProviderId::Claude,
        command: "claude",
        name: "Claude Code",
        package: "@anthropic-ai/claude-code",
        brew: ("claude-code", true),
        winget: "Anthropic.ClaudeCode",
        chocolatey: "claude-code",
        native_paths: &["/.local/bin/claude.exe", "/.local/bin/claude", "/.local/share/claude/", "/claude/versions/"],
        native_update: &["update"],
        sign_in: "claude auth login",
    },
    Program {
        id: ProviderId::Codex,
        command: "codex",
        name: "Codex",
        package: "@openai/codex",
        brew: ("codex", false),
        winget: "OpenAI.Codex",
        chocolatey: "codex",
        native_paths: &["/.codex/"],
        native_update: &["update"],
        sign_in: "codex login",
    },
    Program {
        id: ProviderId::Opencode,
        command: "opencode",
        name: "OpenCode",
        package: "opencode-ai",
        brew: ("opencode", false),
        winget: "SST.opencode",
        chocolatey: "opencode",
        native_paths: &["/.opencode/bin/"],
        // the method is named so that OpenCode does not have to guess it from how it was started
        native_update: &["upgrade", "--method", "curl"],
        sign_in: "opencode auth login",
    },
];

/// The program as it is installed here. OpenCode 2 is another npm package than OpenCode 1, and an
/// update stays within the one that is installed: moving on to 2 converts the user's OpenCode data,
/// which is theirs to decide.
pub fn program_of(id: ProviderId, version: Option<&str>) -> Program {
    let program = PROGRAMS.iter().find(|p| p.id == id).cloned().unwrap_or_else(|| PROGRAMS[0].clone());
    let major = version.and_then(|v| v.split('.').next()).and_then(|major| major.parse::<u64>().ok());
    if id == ProviderId::Opencode && major.is_some_and(|major| major >= 2) {
        return Program { package: "@opencode/cli", ..program };
    }
    program
}

/// The command DevBench runs to update a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateRun {
    pub command: String,
    pub args: Vec<String>,
    /// Two programs installed with the same tool are not updated at the same time.
    pub lock: String,
}

/// A path as the checks below read it: forward slashes, lower case.
fn normalize(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

fn yarn_global() -> &'static Regex {
    static YARN: OnceLock<Regex> = OnceLock::new();
    YARN.get_or_init(|| Regex::new(r"/yarn/(?:data/)?global/node_modules/").unwrap())
}

fn homebrew() -> &'static Regex {
    static BREW: OnceLock<Regex> = OnceLock::new();
    BREW.get_or_init(|| Regex::new(r"/(cellar|caskroom)/").unwrap())
}

/// How the program was installed, from its paths (the PATH entry and what it links to); `program`
/// is the file the native update runs.
pub fn detect_install(p: &Program, paths: &[String], program: Option<&str>) -> (Install, Option<UpdateRun>) {
    let mut seen = HashSet::new();
    let all: Vec<String> = paths
        .iter()
        .filter(|path| !path.is_empty())
        .map(|path| normalize(path))
        .filter(|path| seen.insert(path.clone()))
        .collect();
    let some = |test: &dyn Fn(&str) -> bool| all.iter().any(|path| test(path));
    let manual = |kind: InstallKind, label: &str, command: Option<String>, note: Option<&str>| {
        (
            Install {
                kind,
                label: label.into(),
                update_command: command,
                can_update: false,
                note: note.map(str::to_string),
            },
            None,
        )
    };
    let packaged = |tool: &str, args: Vec<String>, kind: InstallKind, label: &str, note: Option<String>| {
        let line = std::iter::once(tool.to_string()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
        (
            Install { kind, label: label.into(), update_command: Some(line), can_update: true, note },
            Some(UpdateRun { command: tool.into(), args, lock: tool.into() }),
        )
    };
    let latest = format!("{}@latest", p.package);

    if all.is_empty() {
        return manual(InstallKind::Unknown, "not found", None, None);
    }
    // WinGet's and Chocolatey's own update ends without error but updates nothing when started from here
    if some(&|path| path.contains("/winget/")) {
        return manual(
            InstallKind::Winget,
            "installed with WinGet",
            Some(format!("winget upgrade {}", p.winget)),
            None,
        );
    }
    if some(&|path| path.contains("/chocolatey/")) {
        return manual(
            InstallKind::Chocolatey,
            "installed with Chocolatey",
            Some(format!("choco upgrade {}", p.chocolatey)),
            None,
        );
    }
    if some(&|path| path.contains("/.bun/")) {
        return packaged("bun", vec!["i".into(), "-g".into(), latest], InstallKind::Bun, "installed with Bun", None);
    }
    if some(&|path| {
        path.contains("/.local/share/pnpm/")
            || path.contains("/library/pnpm/")
            || path.contains("/appdata/local/pnpm/")
            || path.contains("/pnpm/global/")
    }) {
        return packaged(
            "pnpm",
            vec!["add".into(), "-g".into(), latest],
            InstallKind::Pnpm,
            "installed with pnpm",
            None,
        );
    }
    if some(&|path| yarn_global().is_match(path)) {
        return packaged(
            "yarn",
            vec!["global".into(), "add".into(), latest],
            InstallKind::Yarn,
            "installed with Yarn",
            None,
        );
    }
    if some(&|path| path.contains("/.volta/")) {
        return packaged("volta", vec!["install".into(), latest], InstallKind::Volta, "installed with Volta", None);
    }
    // npm: the package lies under a node_modules of its own name, or the command is npm's script in its folder
    let in_package = format!("/node_modules/{}/", p.package.to_lowercase());
    if some(&|path| path.contains(&in_package) || path.contains("/appdata/roaming/npm/")) {
        let note = cfg!(windows).then(|| {
            "On Windows a session that runs this program can keep npm from replacing it; end it and try again."
                .to_string()
        });
        return packaged(
            "npm",
            vec!["install".into(), "-g".into(), latest],
            InstallKind::Npm,
            "installed with npm",
            note,
        );
    }
    if some(&|path| homebrew().is_match(path)) {
        let (name, cask) = p.brew;
        let args = if cask {
            vec!["upgrade".into(), "--cask".into(), name.into()]
        } else {
            vec!["upgrade".into(), name.into()]
        };
        return packaged("brew", args, InstallKind::Homebrew, "installed with Homebrew", None);
    }
    // the program's own installer: it knows how to update itself
    let line = std::iter::once(p.command).chain(p.native_update.iter().copied()).collect::<Vec<_>>().join(" ");
    let native = some(&|path| {
        p.native_paths.iter().any(|part| if part.ends_with('/') { path.contains(part) } else { path.ends_with(part) })
    });
    if native && let Some(program) = program.filter(|program| !program.is_empty()) {
        return (
            Install {
                kind: InstallKind::Native,
                label: "installed with its own installer".into(),
                update_command: Some(line),
                can_update: true,
                note: None,
            },
            Some(UpdateRun {
                command: program.into(),
                args: p.native_update.iter().map(|arg| arg.to_string()).collect(),
                lock: format!("native:{}", p.command),
            }),
        );
    }
    manual(
        InstallKind::Unknown,
        "installed in a way DevBench does not know",
        Some(line),
        Some("Update it the way you installed it."),
    )
}

/// The order of two versions like "2.1.45"; what is not a number counts as 0.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    fn parts(version: &str) -> Vec<u64> {
        let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
        version
            .split(['.', '+', '-'])
            .map(|part| {
                part.trim_start().chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
            })
            .collect()
    }
    let (left, right) = (parts(a), parts(b));
    (0..left.len().max(right.len()).max(3))
        .map(|i| left.get(i).copied().unwrap_or(0).cmp(&right.get(i).copied().unwrap_or(0)))
        .find(|order| order.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// The version in a line like "2.1.45 (Claude Code)" or "codex-cli 0.152.1".
pub fn version_in(text: &str) -> Option<String> {
    static VERSION: OnceLock<Regex> = OnceLock::new();
    let version = VERSION.get_or_init(|| Regex::new(r"\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.]+)?").unwrap());
    version.find(text).map(|found| found.as_str().to_string())
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::*;

    fn kind(id: ProviderId, path: &str) -> (InstallKind, Option<String>, bool) {
        let (install, run) = detect_install(&program_of(id, None), &[path.to_string()], Some(path));
        (install.kind, install.update_command, run.is_some())
    }

    #[test]
    fn the_installing_tool_is_read_from_the_path() {
        let npm = kind(ProviderId::Claude, r"C:\Users\you\AppData\Roaming\npm\claude.cmd");
        assert_eq!(npm, (InstallKind::Npm, Some("npm install -g @anthropic-ai/claude-code@latest".into()), true));
        assert_eq!(kind(ProviderId::Codex, "/home/you/.local/share/pnpm/codex").0, InstallKind::Pnpm);
        assert_eq!(kind(ProviderId::Codex, "/home/you/.bun/bin/codex").0, InstallKind::Bun);
        assert_eq!(
            kind(ProviderId::Codex, "/home/you/.config/yarn/global/node_modules/@openai/codex/bin").0,
            InstallKind::Yarn
        );
        assert_eq!(kind(ProviderId::Claude, "/home/you/.volta/bin/claude").0, InstallKind::Volta);
        assert_eq!(
            kind(ProviderId::Claude, "/opt/homebrew/Caskroom/claude-code/2.0.0/claude"),
            (InstallKind::Homebrew, Some("brew upgrade --cask claude-code".into()), true)
        );
        // WinGet and Chocolatey: the command to run by hand, no button
        assert_eq!(
            kind(ProviderId::Codex, r"C:\Users\you\AppData\Local\Microsoft\WinGet\Links\codex.exe"),
            (InstallKind::Winget, Some("winget upgrade OpenAI.Codex".into()), false)
        );
        assert_eq!(kind(ProviderId::Codex, r"C:\ProgramData\chocolatey\bin\codex.exe").0, InstallKind::Chocolatey);
        // the native installer updates the program itself
        let (install, run) = detect_install(
            &program_of(ProviderId::Claude, None),
            &["/home/you/.local/bin/claude".into()],
            Some("/home/you/.local/bin/claude"),
        );
        assert_eq!((install.kind, install.update_command.as_deref()), (InstallKind::Native, Some("claude update")));
        assert_eq!(
            run.map(|r| (r.command, r.args)),
            Some(("/home/you/.local/bin/claude".into(), vec!["update".into()]))
        );
        assert_eq!(
            kind(ProviderId::Claude, "/srv/tools/claude"),
            (InstallKind::Unknown, Some("claude update".into()), false)
        );
        assert_eq!(detect_install(&PROGRAMS[0], &[], None).0.label, "not found");
    }

    #[test]
    fn opencode_two_is_its_own_package() {
        assert_eq!(program_of(ProviderId::Opencode, Some("1.19.6")).package, "opencode-ai");
        assert_eq!(program_of(ProviderId::Opencode, Some("2.0.1")).package, "@opencode/cli");
    }

    #[test]
    fn versions_are_found_and_compared_by_number() {
        assert_eq!(version_in("2.1.332 (Claude Code)").as_deref(), Some("2.1.332"));
        assert_eq!(version_in("codex-cli 0.171.0").as_deref(), Some("0.171.0"));
        assert_eq!(version_in("1.2.3-beta.4").as_deref(), Some("1.2.3-beta.4"));
        assert_eq!(version_in("no version"), None);
        assert_eq!(compare_versions("2.1.10", "2.1.9"), Ordering::Greater);
        assert_eq!(compare_versions("v1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.9.9", "1.0.0"), Ordering::Less);
    }
}
