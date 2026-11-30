//! A probe run against real GitHub, in a repository you name: a lane made from a description
//! files its ticket as an issue under your account, its branch gets the number, a commit loses
//! an agent's attribution line, the agent's own pull request is held back until it names the
//! issue and it may not merge, and shipping (checks, push, draft pull request) goes through
//! devbenchd. Through the issue tracker it then makes, comments, closes and reopens an issue, and
//! reads it back from GitHub. Everything it makes on GitHub is labelled `devbench-test` and closed
//! again (issues, pull request, branch), also when it fails.
//!
//! Uses `gh` and git as you are signed in, so it is not part of CI:
//! `DEVBENCH_PROBE_REPO=owner/name cargo test -p devbenchd --test real_github -- --ignored --nocapture`
//! The repository needs the label `devbench-test`.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use devbench_client::Client;
use devbench_proto::{
    Brief, CreateLane, HookEvent, HookVerdict, IssueRef, IssueStates, LaneFrom, NewIssue, PrAction, PrRef, PrState,
    Request, Response, Runner, SessionId,
};

struct Daemon {
    child: Child,
    data: std::path::PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// What the probe made on GitHub; closed when it goes out of scope.
struct OnGitHub {
    slug: String,
    issue: Option<u64>,
    pr: Option<u64>,
    branch: Option<String>,
    /// Issues made through the issue tracker.
    more: Vec<u64>,
}

impl Drop for OnGitHub {
    fn drop(&mut self) {
        let gh = |args: &[&str]| {
            let ok = Command::new("gh").args(args).status().is_ok_and(|s| s.success());
            eprintln!("cleanup: gh {} -> {}", args.join(" "), if ok { "ok" } else { "FAILED" });
        };
        if let Some(pr) = self.pr {
            gh(&["pr", "close", &pr.to_string(), "-R", &self.slug, "--delete-branch"]);
        } else if let Some(b) = &self.branch {
            gh(&["api", "-X", "DELETE", &format!("repos/{}/git/refs/heads/{b}", self.slug)]);
        }
        // CI started for the pull request: not needed.
        if let Some(b) = &self.branch {
            let runs = Command::new("gh")
                .args(["run", "list", "-R", &self.slug, "--branch", b, "--json", "databaseId,status"])
                .output()
                .ok()
                .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
                .unwrap_or_default();
            for run in runs.as_array().into_iter().flatten().filter(|r| r["status"] != "completed") {
                gh(&["run", "cancel", "-R", &self.slug, &run["databaseId"].to_string()]);
            }
        }
        for n in &self.more {
            gh(&["issue", "close", &n.to_string(), "-R", &self.slug, "--reason", "not planned"]);
        }
        if let Some(n) = self.issue {
            gh(&["issue", "close", &n.to_string(), "-R", &self.slug, "--reason", "not planned"]);
        }
    }
}

fn fake_claude(data: &std::path::Path) -> std::path::PathBuf {
    if cfg!(windows) {
        return std::path::PathBuf::from(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()));
    }
    let path = data.join("fake-claude");
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(&path, "#!/bin/sh\nexec cat\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn gh_json(args: &[&str]) -> serde_json::Value {
    let out = Command::new("gh").args(args).output().unwrap();
    assert!(out.status.success(), "gh {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[tokio::test]
#[ignore = "uses real GitHub as the signed-in user"]
async fn a_probe_run_on_github() {
    let slug = std::env::var("DEVBENCH_PROBE_REPO").expect("set DEVBENCH_PROBE_REPO=owner/name");
    let me = gh_json(&["api", "user"])["login"].as_str().unwrap().to_string();
    let data = std::env::temp_dir().join(format!("devbenchd-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let endpoint = if cfg!(windows) {
        format!(r"\\.\pipe\devbenchd-probe-{}", std::process::id())
    } else {
        data.join("d.sock").display().to_string()
    };
    let _daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_devbenchd"))
            .env("DEVBENCHD_ENDPOINT", &endpoint)
            .env("DEVBENCHD_DATA", &data)
            .env("DEVBENCH_CONFIG_DIR", data.join("config"))
            .env("DEVBENCHD_SANDBOX", data.join("sandbox"))
            .env("DEVBENCHD_CLAUDE", fake_claude(&data))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        data: data.clone(),
    };
    let endpoint = devbench_proto::endpoint::parse(&endpoint);
    let mut client = None;
    for _ in 0..100 {
        if let Ok(c) = Client::connect(&endpoint, "probe").await {
            client = Some(c);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut c = client.expect("devbenchd answers");
    let mut made = OnGitHub { slug: slug.clone(), issue: None, pr: None, branch: None, more: vec![] };

    // The repository, cloned into the sandbox; the ticket rule only for this probe.
    let Response::Repo(repo) = c.request(Request::RepoAdd { source: slug.clone() }).await.unwrap() else { panic!() };
    eprintln!("cloned {} to {}", slug, repo.path);
    let local = data.join("config/repos").join(format!("{}.toml", repo.name));
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    // A quick check instead of the repository's own (a full build).
    let settings =
        "checks = [\"git --version\"]\n[ticket]\ncreate = \"now\"\nreview = false\nlabels = [\"devbench-test\"]\n";
    std::fs::write(&local, settings).unwrap();

    let create = CreateLane {
        repo: repo.id,
        from: LaneFrom::Describe { text: "Probe run: check the lane flow against GitHub".into() },
        agent: Some(Runner::ClaudeSandbox),
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    };
    let Response::Lane(lane) = c.request(Request::LaneCreate(create)).await.unwrap() else { panic!() };
    let session: SessionId = lane.session.unwrap();
    made.branch = Some(lane.branch.clone());
    let pre = |command: &str| Request::Hook {
        session,
        hook: HookEvent::PreToolUse {
            tool: "Bash".into(),
            input: serde_json::json!({ "command": command }),
            cwd: None,
        },
    };

    // No ticket yet: no push.
    let Response::Hook(Some(HookVerdict::Deny { reason })) = c.request(pre("git push -u origin HEAD")).await.unwrap()
    else {
        panic!("a push without a ticket went through")
    };
    eprintln!("refused: {reason}");

    let brief = Brief {
        title: "Probe run: lane flow".into(),
        goal: "Shows that a lane files its ticket, pushes and opens a draft pull request.".into(),
        done_when: vec!["The probe closes everything again".into()],
    };
    let Response::Message(m) = c.request(Request::LaneTicket { session, brief }).await.unwrap() else { panic!() };
    eprintln!("ticket: {m}");
    let Response::Lane(lane) = c.request(Request::LaneOfSession { session }).await.unwrap() else { panic!() };
    let n = lane.issue.expect("the lane has its issue");
    made.issue = Some(n);
    made.branch = Some(lane.branch.clone());
    assert!(lane.branch.starts_with(&format!("{n}-")), "{}", lane.branch);

    let issue = gh_json(&["issue", "view", &n.to_string(), "-R", &slug, "--json", "author,body,labels,title"]);
    eprintln!("issue #{n}: {}", issue["title"]);
    assert_eq!(issue["author"]["login"], me.as_str());
    assert!(issue["labels"].as_array().unwrap().iter().any(|l| l["name"] == "devbench-test"));
    let body = issue["body"].as_str().unwrap();
    for word in ["Claude", "Generated with", "Co-Authored-By"] {
        assert!(!body.contains(word), "the issue names an agent: {body}");
    }

    // A commit with an agent's attribution line loses it.
    std::fs::write(std::path::Path::new(&lane.path).join("devbench-probe.txt"), "probe\n").unwrap();
    git(&lane.path, &["add", "devbench-probe.txt"]);
    git(&lane.path, &["commit", "-q", "-m", "Probe commit\n\nCo-Authored-By: Claude <noreply@anthropic.com>"]);
    let message = git(&lane.path, &["log", "-1", "--format=%B"]);
    assert!(!message.contains("Co-Authored-By"), "{message}");
    // An agent's own pull request must name the issue.
    let create_pr = |body: &str| format!("gh pr create --draft --title \"Probe run\" --body \"{body}\"");
    let Response::Hook(Some(HookVerdict::Deny { reason })) = c.request(pre(&create_pr("A probe."))).await.unwrap()
    else {
        panic!("a pull request without the issue went through")
    };
    eprintln!("refused: {reason}");
    assert!(matches!(c.request(pre(&create_pr(&format!("Closes #{n}")))).await.unwrap(), Response::Hook(None)));
    // ... and it may not merge or mark ready.
    let Response::Hook(Some(HookVerdict::Deny { .. })) = c.request(pre("gh pr merge --squash")).await.unwrap() else {
        panic!("an agent could merge")
    };

    // Shipping: devbenchd runs the checks, pushes and opens the draft pull request.
    let Response::Ship(shipped) = c.request(Request::LaneShip { lane: lane.id }).await.unwrap() else { panic!() };
    eprintln!("ship: {}", shipped.message);
    assert!(shipped.pushed && shipped.created, "{shipped:?}");
    let pr = shipped.pr.clone().expect("a pull request");
    made.pr = Some(pr.number);
    assert_eq!((pr.state, pr.draft), (PrState::Open, true));
    let _ = Command::new("gh")
        .args(["pr", "edit", &pr.number.to_string(), "-R", &slug, "--add-label", "devbench-test"])
        .status();
    let on_github =
        gh_json(&["pr", "view", &pr.number.to_string(), "-R", &slug, "--json", "author,body,isDraft,commits"]);
    assert_eq!(on_github["author"]["login"], me.as_str());
    assert_eq!(on_github["isDraft"], true);
    let body = on_github["body"].as_str().unwrap();
    assert!(body.starts_with(&format!("Closes #{n}")), "{body}");
    for word in ["Claude", "Generated with", "Co-Authored-By"] {
        assert!(!body.contains(word), "the pull request names an agent: {body}");
    }
    let message = on_github["commits"][0]["messageBody"].as_str().unwrap_or_default();
    assert!(!message.contains("Co-Authored-By"), "{message}");

    // devbenchd sees it.
    let Response::Lanes(lanes) = c.request(Request::LaneRefresh).await.unwrap() else { panic!() };
    let seen = lanes.iter().find(|l| l.lane.id == lane.id).and_then(|l| l.lane.pr.clone()).expect("the lane's PR");
    eprintln!("devbenchd: {seen:?}");
    assert_eq!((Some(seen.number), seen.state, seen.draft), (made.pr, PrState::Open, true));

    // The pull request view: list, detail, a comment, ready and back to draft (never merged).
    let pr_ref = PrRef { repo: repo.id, number: seen.number };
    let Response::Prs(list) = c.request(Request::PrList { repo: Some(repo.id), refresh: true }).await.unwrap() else {
        panic!()
    };
    let listed = list.prs.iter().find(|p| p.number == seen.number).expect("the pull request is listed");
    assert_eq!((listed.lane, listed.draft), (Some(lane.id), true));
    let Response::Pr(view) = c.request(Request::PrView { pr: pr_ref }).await.unwrap() else { panic!() };
    assert_eq!(view.commits.len(), 1);
    assert_eq!(view.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["devbench-probe.txt"]);
    let comment = Request::PrComment { pr: pr_ref, body: "A comment from the probe.".into(), reply_to: None };
    let Response::Pr(view) = c.request(comment).await.unwrap() else { panic!() };
    assert_eq!(view.comments.last().map(|c| c.author.as_str()), Some(me.as_str()));
    let Response::Pr(view) = c.request(Request::PrAction { pr: pr_ref, action: PrAction::Ready }).await.unwrap() else {
        panic!()
    };
    assert!(!view.pr.draft);
    let Response::Pr(view) = c.request(Request::PrAction { pr: pr_ref, action: PrAction::Draft }).await.unwrap() else {
        panic!()
    };
    assert!(view.pr.draft);
    let on_github = gh_json(&["pr", "view", &seen.number.to_string(), "-R", &slug, "--json", "isDraft,comments"]);
    assert_eq!(on_github["isDraft"], true);
    assert_eq!(on_github["comments"][0]["author"]["login"], me.as_str());
    eprintln!("pull request view: listed, viewed, commented, ready and back to draft");

    // The issue tracker: make, comment, close, reopen; GitHub has it the same way.
    let new = NewIssue {
        repo: repo.id,
        title: "Probe run: issue tracker".into(),
        body: "Made by the probe run of DevBench's issue tracker; closed again at once.".into(),
        labels: vec!["devbench-test".into()],
        assignees: vec![me.clone()],
    };
    let Response::Issue(d) = c.request(Request::IssueCreate(new)).await.unwrap() else { panic!() };
    made.more.push(d.issue.number);
    let issue = IssueRef { repo: repo.id, number: d.issue.number };
    eprintln!("tracker: issue #{}", issue.number);
    let Response::Issue(d) =
        c.request(Request::IssueComment { issue, body: "A comment from the probe.".into() }).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(d.comments.len(), 1);
    let Response::Issue(d) = c.request(Request::IssueSetOpen { issue, open: false }).await.unwrap() else { panic!() };
    assert!(!d.issue.open);
    let Response::Issue(d) = c.request(Request::IssueSetOpen { issue, open: true }).await.unwrap() else { panic!() };
    assert!(d.issue.open);
    let on_github = gh_json(&[
        "issue",
        "view",
        &issue.number.to_string(),
        "-R",
        &slug,
        "--json",
        "author,state,comments,assignees,labels",
    ]);
    assert_eq!(on_github["author"]["login"], me.as_str());
    assert_eq!(on_github["state"], "OPEN");
    assert_eq!(on_github["comments"][0]["author"]["login"], me.as_str());
    assert_eq!(on_github["comments"][0]["body"], "A comment from the probe.");
    assert_eq!(on_github["assignees"][0]["login"], me.as_str());
    let Response::IssueList(list) =
        c.request(Request::IssueList { repo: Some(repo.id), state: IssueStates::Open, refresh: false }).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(list.login.as_deref(), Some(me.as_str()));
    assert!(list.issues.iter().any(|i| i.number == issue.number), "the new issue is in the list");

    // The lane goes; what is on GitHub is closed when `made` drops.
    c.request(Request::LaneRemove { lane: lane.id, force: true }).await.unwrap();
}
