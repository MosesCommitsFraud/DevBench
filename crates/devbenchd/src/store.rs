//! The sessions and repositories the daemon knows, kept in SQLite so the list survives the daemon and the
//! computer. A row holds the session's info as JSON; the terminal contents stay in memory.

use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use devbench_proto::{IssueRef, LaneId, LaneInfo, RepoId, RepoInfo, SessionId, SessionInfo, SessionKind, Status};
use rusqlite::{Connection, params};

pub struct Store {
    db: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let db = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS sessions (id INTEGER PRIMARY KEY AUTOINCREMENT, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS repos (id INTEGER PRIMARY KEY AUTOINCREMENT, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS lanes (id INTEGER PRIMARY KEY AUTOINCREMENT, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS pr_watches (session INTEGER PRIMARY KEY, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS session_issues (session INTEGER PRIMARY KEY, repo INTEGER NOT NULL, issue INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS proofs (id INTEGER PRIMARY KEY AUTOINCREMENT, lane INTEGER NOT NULL, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS proof_places (role TEXT PRIMARY KEY, info TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS provider_settings (provider TEXT PRIMARY KEY, info TEXT NOT NULL);",
        )?;
        Ok(Store { db: Mutex::new(db) })
    }

    /// Stores a new repository and gives it its id.
    pub fn add_repo(&self, mut info: RepoInfo) -> Result<RepoInfo> {
        let db = self.db.lock().unwrap();
        db.execute("INSERT INTO repos (info) VALUES ('{}')", [])?;
        info.id = db.last_insert_rowid() as RepoId;
        db.execute("UPDATE repos SET info = ?1 WHERE id = ?2", params![serde_json::to_string(&info)?, info.id as i64])?;
        Ok(info)
    }

    pub fn remove_repo(&self, id: RepoId) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM repos WHERE id = ?1", params![id as i64])?;
        Ok(())
    }

    /// Stores a new lane and gives it its id.
    pub fn add_lane(&self, mut lane: LaneInfo) -> Result<LaneInfo> {
        let db = self.db.lock().unwrap();
        db.execute("INSERT INTO lanes (info) VALUES ('{}')", [])?;
        lane.id = db.last_insert_rowid() as LaneId;
        db.execute("UPDATE lanes SET info = ?1 WHERE id = ?2", params![serde_json::to_string(&lane)?, lane.id as i64])?;
        Ok(lane)
    }

    pub fn save_lane(&self, lane: &LaneInfo) -> Result<()> {
        let json = serde_json::to_string(lane)?;
        self.db.lock().unwrap().execute("UPDATE lanes SET info = ?1 WHERE id = ?2", params![json, lane.id as i64])?;
        Ok(())
    }

    pub fn remove_lane(&self, id: LaneId) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM lanes WHERE id = ?1", params![id as i64])?;
        Ok(())
    }

    pub fn lanes(&self) -> Result<Vec<LaneInfo>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM lanes ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|json| serde_json::from_str(&json).ok()).collect())
    }

    /// Stores a new proof and gives it its id.
    pub fn add_proof(&self, mut proof: devbench_proto::ProofInfo) -> Result<devbench_proto::ProofInfo> {
        let db = self.db.lock().unwrap();
        db.execute("INSERT INTO proofs (lane, info) VALUES (?1, '{}')", params![proof.lane as i64])?;
        proof.id = db.last_insert_rowid() as u64;
        db.execute(
            "UPDATE proofs SET info = ?1 WHERE id = ?2",
            params![serde_json::to_string(&proof)?, proof.id as i64],
        )?;
        Ok(proof)
    }

    pub fn save_proof(&self, proof: &devbench_proto::ProofInfo) -> Result<()> {
        let json = serde_json::to_string(proof)?;
        self.db.lock().unwrap().execute("UPDATE proofs SET info = ?1 WHERE id = ?2", params![json, proof.id as i64])?;
        Ok(())
    }

    /// Proofs, newest first: of one lane, or all.
    pub fn proofs(&self, lane: Option<LaneId>) -> Result<Vec<devbench_proto::ProofInfo>> {
        let db = self.db.lock().unwrap();
        let rows: Vec<String> = match lane {
            Some(l) => {
                let mut stmt = db.prepare("SELECT info FROM proofs WHERE lane = ?1 ORDER BY id DESC")?;
                stmt.query_map(params![l as i64], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()).collect()
            }
            None => {
                let mut stmt = db.prepare("SELECT info FROM proofs ORDER BY id DESC")?;
                stmt.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()).collect()
            }
        };
        Ok(rows.iter().filter_map(|json| serde_json::from_str(json).ok()).collect())
    }

    /// Where proof roles point on this machine, by role.
    pub fn proof_places(&self) -> Result<Vec<devbench_proto::ProofPlace>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM proof_places ORDER BY role")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|json| serde_json::from_str(&json).ok()).collect())
    }

    pub fn set_proof_place(&self, place: &devbench_proto::ProofPlace) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO proof_places (role, info) VALUES (?1, ?2)",
            params![place.role, serde_json::to_string(place)?],
        )?;
        Ok(())
    }

    pub fn remove_proof_place(&self, role: &str) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM proof_places WHERE role = ?1", params![role])?;
        Ok(())
    }

    pub fn provider_settings(&self) -> Result<Vec<devbench_proto::ProviderSettings>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM provider_settings")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|json| serde_json::from_str(&json).ok()).collect())
    }

    pub fn set_provider_settings(&self, settings: &devbench_proto::ProviderSettings) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO provider_settings (provider, info) VALUES (?1, ?2)",
            params![settings.provider.as_str(), serde_json::to_string(settings)?],
        )?;
        Ok(())
    }

    pub fn repos(&self) -> Result<Vec<RepoInfo>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM repos ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|json| serde_json::from_str(&json).ok()).collect())
    }

    /// A fresh id for a new session (never one used before, even after removals).
    pub fn new_id(&self) -> Result<SessionId> {
        let db = self.db.lock().unwrap();
        db.execute("INSERT INTO sessions (info) VALUES ('{}')", [])?;
        Ok(db.last_insert_rowid() as SessionId)
    }

    pub fn save(&self, info: &SessionInfo) -> Result<()> {
        let json = serde_json::to_string(info)?;
        self.db
            .lock()
            .unwrap()
            .execute("UPDATE sessions SET info = ?1 WHERE id = ?2", params![json, info.id as i64])?;
        Ok(())
    }

    pub fn remove(&self, id: SessionId) -> Result<()> {
        let db = self.db.lock().unwrap();
        db.execute("DELETE FROM sessions WHERE id = ?1", params![id as i64])?;
        db.execute("DELETE FROM session_issues WHERE session = ?1", params![id as i64])?;
        db.execute("DELETE FROM pr_watches WHERE session = ?1", params![id as i64])?;
        Ok(())
    }

    /// A session's watch of a pull request, as JSON (see watch.rs); one per session.
    pub fn save_watch(&self, session: SessionId, json: &str) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO pr_watches (session, info) VALUES (?1, ?2)",
            params![session as i64, json],
        )?;
        Ok(())
    }

    pub fn remove_watch(&self, session: SessionId) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM pr_watches WHERE session = ?1", params![session as i64])?;
        Ok(())
    }

    pub fn watches(&self) -> Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM pr_watches ORDER BY session")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The issue a session was attached to, if any.
    pub fn session_issue(&self, id: SessionId) -> Result<Option<IssueRef>> {
        Ok(self.session_issues()?.into_iter().find(|(s, _)| *s == id).map(|(_, i)| i))
    }

    pub fn set_session_issue(&self, id: SessionId, issue: Option<IssueRef>) -> Result<()> {
        let db = self.db.lock().unwrap();
        match issue {
            Some(i) => db.execute(
                "INSERT OR REPLACE INTO session_issues (session, repo, issue) VALUES (?1, ?2, ?3)",
                params![id as i64, i.repo as i64, i.number as i64],
            )?,
            None => db.execute("DELETE FROM session_issues WHERE session = ?1", params![id as i64])?,
        };
        Ok(())
    }

    /// Every session attached to an issue.
    pub fn session_issues(&self) -> Result<Vec<(SessionId, IssueRef)>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT session, repo, issue FROM session_issues ORDER BY session")?;
        let rows = stmt.query_map([], |r| {
            let (s, repo, n): (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok((s as SessionId, IssueRef { repo: repo as RepoId, number: n as u64 }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every stored session, oldest first. Rows that cannot be read (a session that never got
    /// its info) are skipped.
    pub fn all(&self) -> Result<Vec<SessionInfo>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT info FROM sessions ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|json| serde_json::from_str(&json).ok()).collect())
    }

    /// After the daemon starts, nothing runs yet: sessions that were running ended with the
    /// daemon or the computer. Agents can continue where they left off, other programs cannot.
    pub fn mark_ended(&self) -> Result<()> {
        for mut info in self.all()? {
            if info.status.is_live() {
                info.status = ended_status(&info.kind);
                self.save(&info)?;
            }
        }
        Ok(())
    }
}

/// What a session that stopped with the daemon becomes.
pub fn ended_status(kind: &SessionKind) -> Status {
    match kind {
        SessionKind::Claude { .. } => Status::Resumable,
        SessionKind::Shell { .. } => Status::Exited { code: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devbench_proto::Runner;

    fn info(id: SessionId, kind: SessionKind, status: Status) -> SessionInfo {
        SessionInfo {
            id,
            title: "t".into(),
            cwd: "/w".into(),
            kind,
            runner: Runner::Direct,
            status,
            cols: 80,
            rows: 24,
            created: 1,
            lane: None,
        }
    }

    #[test]
    fn keeps_sessions_and_ends_them_on_restart() {
        let dir = std::env::temp_dir().join(format!("devbenchd-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        {
            let store = Store::open(&path).unwrap();
            let a = store.new_id().unwrap();
            let b = store.new_id().unwrap();
            let c = store.new_id().unwrap();
            assert!(a < b && b < c);
            store.save(&info(a, SessionKind::Shell { argv: vec![] }, Status::Running)).unwrap();
            store.save(&info(b, SessionKind::Claude { claude_session: "x".into() }, Status::Working)).unwrap();
            store.save(&info(c, SessionKind::Shell { argv: vec![] }, Status::Exited { code: Some(1) })).unwrap();
        }
        let store = Store::open(&path).unwrap();
        store.mark_ended().unwrap();
        let all = store.all().unwrap();
        assert_eq!(
            all.iter().map(|i| i.status).collect::<Vec<_>>(),
            [Status::Exited { code: None }, Status::Resumable, Status::Exited { code: Some(1) }]
        );
        store.remove(all[0].id).unwrap();
        assert_eq!(store.all().unwrap().len(), 2);
        assert!(store.new_id().unwrap() > all[2].id, "ids are never reused");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
