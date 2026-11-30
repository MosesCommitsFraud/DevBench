//! Proofs in devbenchd: a lane's agent shows its change working with pictures of the target its
//! project names (`[proof] target`, a role). devbenchd takes the pictures, not the agent, keeps
//! them in `<data>/proofs/<id>/<n>.png`, holds the target's lease (lease.rs), marks a proof stale
//! once the lane has newer commits, tells the lane's issue the verdict (no pictures, no paths), and
//! refuses shipping without a passing proof when the project requires one.
//!
//! Targets: a role points at this PC, a VM or a machine's desktop (over VNC, remote.rs) by the
//! user's choice on this machine (`proof.place.set`); `local` is this PC unless chosen otherwise.
//! A VM can start each proof from its snapshot.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use devbench_proto::{
    Event, LaneInfo, ProofAt, ProofId, ProofImage, ProofInfo, ProofPlace, ProofShot, Request, Response, SessionId,
    Verdict,
};

use crate::capture::{self, Rgba};
use crate::daemon::{Daemon, now};
use crate::lease::{Leases, Take};

/// How often a waiting `proof_begin` looks again.
const POLL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Proofs {
    pub(crate) leases: Mutex<Leases>,
    pub(crate) remote: crate::remote::Remote,
}

/// A proof's target as resolved on this machine.
struct Target {
    at: ProofAt,
    /// For people: "this PC", "the VM win11 on server".
    place: String,
    reset: bool,
}

impl Daemon {
    pub fn proof_request(&self, request: Request) -> Result<Response> {
        Ok(match request {
            Request::ProofBegin { session } => Response::Proof(Box::new(self.proof_begin(session)?)),
            Request::ProofShot { session, label } => {
                let proof = self.open_proof(session)?;
                let img = match ProofAt::from_key(&proof.lease).unwrap_or(ProofAt::Local) {
                    ProofAt::Local => capture::screen()?,
                    at => self.proofs.remote.screenshot(&at)?,
                };
                Response::ProofImage(Box::new(self.proof_picture(session, &label, img)?))
            }
            Request::ProofAdd { session, path, label } => {
                Response::ProofImage(Box::new(self.proof_add(session, &path, &label)?))
            }
            Request::ProofEnd { session, verdict, note } => {
                Response::Proof(Box::new(self.proof_end(session, verdict, &note)?))
            }
            Request::ProofList { lane } => Response::Proofs(self.proof_list(lane)?),
            Request::ProofImage { proof, n } => Response::ProofImage(Box::new(self.proof_image(proof, n)?)),
            Request::ProofLeases => Response::ProofLeases(self.proofs.leases.lock().unwrap().list(now())),
            Request::ProofRelease { target } => {
                self.proofs.leases.lock().unwrap().release(&target, None);
                log::info!("proof target {target} freed by the user");
                Response::Done
            }
            Request::ProofPlaces => Response::ProofPlaces(self.store.proof_places()?),
            Request::ProofPlaceSet { place } => {
                if place.role.trim().is_empty() {
                    bail!("A proof role needs a name, like windows-desktop.");
                }
                self.proofs.remote.describe(&place.at)?;
                if place.reset && !matches!(place.at, ProofAt::Vm { .. }) {
                    bail!("Only a VM can return to a snapshot before each proof.");
                }
                self.store.set_proof_place(&place)?;
                Response::ProofPlaces(self.store.proof_places()?)
            }
            Request::ProofPlaceRemove { role } => {
                self.store.remove_proof_place(&role)?;
                Response::ProofPlaces(self.store.proof_places()?)
            }
            Request::ProofSnapshot { machine, vm } => {
                self.proofs.remote.snapshot(&machine, &vm)?;
                Response::Message(format!(
                    "Took the snapshot {} of the VM: proofs with reset start from it.",
                    crate::remote::SNAPSHOT
                ))
            }
            other => bail!("not a proof request: {other:?}"),
        })
    }

    /// The project's proof role, resolved on this machine.
    fn proof_target(&self, lane: &LaneInfo) -> Result<Target> {
        let project = self.repo_project(lane.repo)?;
        let role = project.proof.target.trim();
        if role.is_empty() || role == "none" {
            bail!(
                "This project names no proof target. The user sets one in .devbench/project.toml: [proof] target = \"local\"."
            );
        }
        let place = self.store.proof_places()?.into_iter().find(|p| p.role == role);
        let place = match place {
            Some(p) => p,
            None if role == "local" => ProofPlace { role: role.into(), at: ProofAt::Local, reset: false },
            None => bail!(
                "The proof target `{role}` points nowhere on this computer yet. The user chooses a VM or desktop for it in DevBench, once."
            ),
        };
        let words = self.proofs.remote.describe(&place.at)?;
        Ok(Target { at: place.at, place: words, reset: place.reset })
    }

    fn proof_dir(&self, id: ProofId) -> PathBuf {
        self.data.join("proofs").join(id.to_string())
    }

    /// The session's proof that has not ended.
    fn open_proof(&self, session: SessionId) -> Result<ProofInfo> {
        let lane = self.lane_of_session(session)?;
        self.store
            .proofs(Some(lane.id))?
            .into_iter()
            .find(|p| p.session == session && p.ended.is_none())
            .ok_or_else(|| anyhow!("There is no proof going on: begin one with proof_begin."))
    }

    fn proof_changed(&self, proof: &ProofInfo) -> Result<()> {
        self.store.save_proof(proof)?;
        let _ = self.events.send(Event::ProofUpdated(Box::new(proof.clone())));
        Ok(())
    }

    fn proof_begin(&self, session: SessionId) -> Result<ProofInfo> {
        if let Ok(open) = self.open_proof(session) {
            return Ok(open);
        }
        let lane = self.lane_of_session(session)?;
        let target = self.proof_target(&lane)?;
        let key = target.at.key();
        let project = self.repo_project(lane.repo)?;
        let proof = self.store.add_proof(ProofInfo {
            id: 0,
            lane: lane.id,
            session,
            target: project.proof.target.trim().to_string(),
            place: target.place.clone(),
            commit: head(Path::new(&lane.path)),
            started: now(),
            ended: None,
            verdict: None,
            note: String::new(),
            shots: vec![],
            stale: false,
            posted: false,
            lease: key.clone(),
        })?;
        // Wait while another lane proves there.
        let deadline = std::time::Instant::now() + Duration::from_secs(project.proof.wait as u64 * 60);
        loop {
            let taken = self.proofs.leases.lock().unwrap().take(&key, lane.id, session, proof.id, now());
            match taken {
                Take::Got => break,
                Take::Busy(holder) if std::time::Instant::now() >= deadline => {
                    let mut gone = proof.clone();
                    gone.ended = Some(now());
                    gone.note = "Did not begin: the target was busy.".into();
                    self.store.save_proof(&gone)?;
                    let by = self.lane(holder.lane).map(|l| l.branch).unwrap_or_else(|_| holder.lane.to_string());
                    bail!(
                        "{} is busy: lane {by} has been proving there for {} minutes. Try again later, or ask the user to free it in DevBench.",
                        proof.place,
                        now().saturating_sub(holder.since) / 60
                    );
                }
                Take::Busy(_) => std::thread::sleep(POLL),
            }
        }
        // Every proof from the same state: the VM's snapshot.
        if let (true, ProofAt::Vm { machine, vm }) = (target.reset, &target.at)
            && let Err(e) = self.proofs.remote.revert(machine, vm)
        {
            self.proofs.leases.lock().unwrap().release(&key, Some(proof.id));
            let mut gone = proof.clone();
            gone.ended = Some(now());
            gone.note = format!("Did not begin: {e:#}");
            self.store.save_proof(&gone)?;
            return Err(e.context(format!("{} could not start from its snapshot", target.place)));
        }
        log::info!("lane {}: proof {} began on {key}", lane.id, proof.id);
        let _ = self.events.send(Event::ProofUpdated(Box::new(proof.clone())));
        Ok(proof)
    }

    /// Keeps `img` as the proof's next picture; answers a smaller copy for the agent.
    fn proof_picture(&self, session: SessionId, label: &str, img: Rgba) -> Result<ProofImage> {
        let mut proof = self.open_proof(session)?;
        self.proofs.leases.lock().unwrap().touch(proof.id, now());
        let n = proof.shots.len() as u32 + 1;
        let dir = self.proof_dir(proof.id);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::write(dir.join(format!("{n}.png")), capture::encode(&img)?)?;
        let shot = ProofShot { n, label: label.trim().to_string(), time: now(), width: img.width, height: img.height };
        proof.shots.push(shot.clone());
        self.proof_changed(&proof)?;
        let small = capture::shrink(&img, capture::AGENT_SIDE);
        let png_base64 = base64::engine::general_purpose::STANDARD.encode(capture::encode(&small)?);
        Ok(ProofImage { proof: proof.id, shot, png_base64 })
    }

    /// A PNG the agent made, from inside its lane's folder.
    fn proof_add(&self, session: SessionId, path: &str, label: &str) -> Result<ProofImage> {
        let lane = self.lane_of_session(session)?;
        let root = std::fs::canonicalize(&lane.path)?;
        let file = std::fs::canonicalize(root.join(path)).with_context(|| format!("{path} does not exist"))?;
        if !file.starts_with(&root) {
            bail!("{path} is outside the lane's folder: add pictures from inside it.");
        }
        let img = capture::decode(&std::fs::read(&file)?).with_context(|| format!("{path} is not a PNG"))?;
        self.proof_picture(session, label, img)
    }

    fn proof_end(&self, session: SessionId, verdict: Verdict, note: &str) -> Result<ProofInfo> {
        let mut proof = self.open_proof(session)?;
        if proof.shots.is_empty() && verdict == Verdict::Pass {
            bail!("A proof that passes shows something: take a screenshot with proof_shot (or add one) first.");
        }
        proof.ended = Some(now());
        proof.verdict = Some(verdict);
        proof.note = note.trim().to_string();
        self.proofs.leases.lock().unwrap().release(&proof.lease, Some(proof.id));
        let lane = self.lane(proof.lane)?;
        let project = self.repo_project(lane.repo)?;
        if project.proof.post
            && let Some(issue) = lane.issue
        {
            match self
                .github_slug(lane.repo)
                .and_then(|slug| self.github.comment(&slug, issue, &issue_comment(&proof, &lane.branch)))
            {
                Ok(()) => proof.posted = true,
                Err(e) => log::warn!("proof {}: telling issue #{issue}: {e:#}", proof.id),
            }
        }
        self.proof_changed(&proof)?;
        log::info!("lane {}: proof {} ended: {verdict:?}", lane.id, proof.id);
        Ok(proof)
    }

    pub(crate) fn proof_list(&self, lane: Option<devbench_proto::LaneId>) -> Result<Vec<ProofInfo>> {
        let lanes = self.store.lanes()?;
        let mut heads = std::collections::HashMap::new();
        let mut all = self.store.proofs(lane)?;
        for p in &mut all {
            let head = heads.entry(p.lane).or_insert_with(|| {
                lanes.iter().find(|l| l.id == p.lane).map(|l| head(Path::new(&l.path))).unwrap_or_default()
            });
            p.stale = !head.is_empty() && *head != p.commit;
        }
        Ok(all)
    }

    fn proof_image(&self, id: ProofId, n: u32) -> Result<ProofImage> {
        let proof = self
            .store
            .proofs(None)?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| anyhow!("There is no proof {id}."))?;
        let shot =
            proof.shots.iter().find(|s| s.n == n).cloned().ok_or_else(|| anyhow!("Proof {id} has no picture {n}."))?;
        let bytes = std::fs::read(self.proof_dir(id).join(format!("{n}.png")))?;
        Ok(ProofImage { proof: id, shot, png_base64: base64::engine::general_purpose::STANDARD.encode(bytes) })
    }

    /// The session ended: its target is free again.
    pub(crate) fn proof_session_ended(&self, session: SessionId) {
        self.proofs.leases.lock().unwrap().release_session(session);
    }

    /// Why the lane may not ship yet, when its project requires a proof.
    pub(crate) fn proof_missing(&self, lane: &LaneInfo) -> Result<Option<String>> {
        let project = self.repo_project(lane.repo)?;
        if !project.proof.required {
            return Ok(None);
        }
        let latest = self.proof_list(Some(lane.id))?.into_iter().find(|p| p.ended.is_some() && p.verdict.is_some());
        Ok(match latest {
            None => Some("The project requires a proof: show the change working with proof_begin, proof_shot and proof_end first.".into()),
            Some(p) if p.verdict != Some(Verdict::Pass) => {
                Some("The latest proof failed: fix the change and prove it again before shipping.".into())
            }
            Some(p) if p.stale => {
                Some("The proof is older than the latest commit: prove the change again before shipping.".into())
            }
            Some(_) => None,
        })
    }

    /// The pull request's proof section, from the lane's latest finished proof.
    pub(crate) fn proof_section(&self, lane: &LaneInfo) -> Option<String> {
        let p = self.proof_list(Some(lane.id)).ok()?.into_iter().find(|p| p.ended.is_some() && p.verdict.is_some())?;
        Some(pr_section(&p, now()))
    }
}

/// The commit a folder's checkout is on.
fn head(dir: &Path) -> String {
    devbench_git::command("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn verdict_word(p: &ProofInfo) -> &'static str {
    match p.verdict {
        Some(Verdict::Pass) => "passed",
        Some(Verdict::Fail) => "failed",
        None => "not finished",
    }
}

fn pictures(n: usize) -> String {
    if n == 1 { "1 screenshot".into() } else { format!("{n} screenshots") }
}

/// What the lane's issue is told: verdict, target role, pictures, time, branch, note. No path,
/// no machine name, no address (the role is the project's, not this machine's).
pub fn issue_comment(p: &ProofInfo, branch: &str) -> String {
    let when = p.ended.map(utc).unwrap_or_default();
    let mut t = format!(
        "**Proof {}** on `{}`: {}, {when}, branch `{branch}`.\n",
        verdict_word(p),
        p.target,
        pictures(p.shots.len())
    );
    if !p.note.is_empty() {
        t.push_str(&format!("\n{}\n", p.note));
    }
    t.push_str("\nThe screenshots are kept in DevBench, in the lane's proofs.\n");
    t
}

/// The pull request's proof section; `now` for its age.
pub fn pr_section(p: &ProofInfo, now: u64) -> String {
    let age = age(now.saturating_sub(p.ended.unwrap_or(p.started)));
    let mut t = format!(
        "## Proof\n- {} on `{}`, {}, {age} ago",
        capitalize(verdict_word(p)),
        p.target,
        pictures(p.shots.len())
    );
    if p.stale {
        t.push_str(", before the latest commit");
    }
    t.push('\n');
    for s in &p.shots {
        if !s.label.is_empty() {
            t.push_str(&format!("  {}. {}\n", s.n, s.label));
        }
    }
    if !p.note.is_empty() {
        t.push_str(&format!("- Note: {}\n", p.note));
    }
    t.push_str("- The screenshots are kept in DevBench, in the lane's proofs.\n");
    t
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn age(secs: u64) -> String {
    match secs {
        s if s < 120 => "a minute".into(),
        s if s < 2 * 3600 => format!("{} minutes", s / 60),
        s if s < 2 * 86400 => format!("{} hours", s / 3600),
        s => format!("{} days", s / 86400),
    }
}

/// `2026-11-30 19:10 UTC`.
fn utc(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let (h, m) = ((secs % 86400) / 3600, (secs % 3600) / 60);
    // Days since 1970 to a date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proof(verdict: Verdict, note: &str) -> ProofInfo {
        ProofInfo {
            id: 1,
            lane: 1,
            session: 1,
            target: "windows-desktop".into(),
            place: "my-vm".into(),
            commit: "abc".into(),
            started: 1_796_000_000,
            ended: Some(1_796_000_600),
            verdict: Some(verdict),
            note: note.into(),
            shots: vec![
                ProofShot { n: 1, label: "Login form".into(), time: 0, width: 10, height: 10 },
                ProofShot { n: 2, label: String::new(), time: 0, width: 10, height: 10 },
            ],
            stale: false,
            posted: false,
            lease: "vm:server/win".into(),
        }
    }

    #[test]
    fn the_issue_hears_the_verdict_without_paths_or_machines() {
        let c = issue_comment(&proof(Verdict::Pass, "Umlauts work."), "7-fix-login");
        assert!(c.starts_with("**Proof passed** on `windows-desktop`: 2 screenshots, 2026-11-30 01:03 UTC"), "{c}");
        assert!(c.contains("branch `7-fix-login`") && c.contains("Umlauts work."), "{c}");
        assert!(!c.contains("my-vm") && !c.contains('\\') && !c.contains(":/"), "no machine, no path: {c}");
    }

    #[test]
    fn the_pull_request_gets_verdict_labels_note_and_age() {
        let mut p = proof(Verdict::Fail, "Crashes on save.");
        p.stale = true;
        let s = pr_section(&p, 1_796_000_600 + 3 * 3600);
        assert!(
            s.starts_with(
                "## Proof\n- Failed on `windows-desktop`, 2 screenshots, 3 hours ago, before the latest commit\n"
            ),
            "{s}"
        );
        assert!(s.contains("  1. Login form\n") && !s.contains("  2."), "{s}");
        assert!(s.contains("- Note: Crashes on save.\n"), "{s}");
    }

    #[test]
    fn dates_in_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(1_796_068_200), "2026-11-30 19:50 UTC");
    }
}
