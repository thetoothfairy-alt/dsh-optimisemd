use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;

/// Caps for each whole track, in characters of entry text across every scope and location. The
/// published budgets were user 2000 and agent 4000; they live in code so a config mistake cannot
/// lift them silently.
#[derive(Debug, Clone, Copy)]
pub struct Budgets {
    pub user: usize,
    pub agent: usize,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            user: 2000,
            agent: 4000,
        }
    }
}

/// One row of the store's audit table: what was asked, when, and by which session.
#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub seq: i64,
    pub ts: i64,
    pub action: String,
    pub track: String,
    pub scope: String,
    pub entry_id: String,
    pub text: String,
    pub outcome: String,
    pub source: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: String,
    pub track: String,
    pub scope: String,
    pub workspace_key: String,
    pub agent_key: String,
    pub text: String,
    pub tags: Vec<String>,
    pub source: String,
    pub created_at: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("store: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("not found: no entry contains {0:?}")]
    NotFound(String),
    #[error("ambiguous: {0} entries contain the match")]
    Ambiguous(usize),
    #[error("budget: {track} track would reach {after} of {cap} characters; consolidate first")]
    Budget {
        track: String,
        after: usize,
        cap: usize,
    },
}

pub struct Store {
    conn: Connection,
    budgets: Budgets,
    /// True for the handle `open_readonly` builds: a recall on it must not try to write the audit row.
    readonly: bool,
}

/// A write transaction that holds the database's write lock from the first statement (BEGIN IMMEDIATE),
/// so the cap check and the insert it guards cannot interleave with another writer. Rolls back on drop
/// unless `commit` was reached.
struct Tx<'c> {
    conn: &'c Connection,
    active: bool,
}

impl<'c> Tx<'c> {
    fn begin(conn: &'c Connection) -> Result<Self, StoreError> {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        Ok(Self { conn, active: true })
    }

    fn commit(mut self) -> Result<(), StoreError> {
        self.conn.execute_batch("COMMIT")?;
        self.active = false;
        Ok(())
    }
}

impl Drop for Tx<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

impl Store {
    pub fn open(path: &Path, budgets: Budgets) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // Two sessions writing at once must queue, not fail instantly on SQLITE_BUSY.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "create table if not exists entries (
                 id text primary key,
                 track text not null,
                 scope text not null,
                 workspace_key text not null default '',
                 agent_key text not null default '',
                 text text not null,
                 tags text not null default '[]',
                 source text not null default 'memory-tool',
                 created_at integer not null
             );
             create index if not exists entries_track_scope on entries(track, scope);
             create table if not exists audit (
                 seq integer primary key autoincrement,
                 ts integer not null,
                 action text not null,
                 track text not null,
                 scope text not null,
                 entry_id text not null default '',
                 text text not null default '',
                 outcome text not null default '',
                 source text not null default '',
                 session_id text not null default ''
             );",
        )?;
        Ok(Self {
            conn,
            budgets,
            readonly: false,
        })
    }

    /// A read-only handle for the read paths (list, query, verify, history, export): it creates
    /// nothing and writes nothing — reading the legacy dsh-memento store must not touch it.
    pub fn open_readonly(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self {
            conn,
            budgets: Budgets::default(),
            readonly: true,
        })
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    // Nine named fields on one audit row is the shape the plugin's table has; grouping them into a struct would only
    // move the same list to the call site.
    #[allow(clippy::too_many_arguments)]
    fn audit(
        &self,
        action: &str,
        track: &str,
        scope: &str,
        id: &str,
        text: &str,
        outcome: &str,
        source: &str,
        session: &str,
    ) -> Result<(), StoreError> {
        // The audit row is a write, so a read-only handle (the CLI's tier0 reads) cannot record it;
        // querying must still work there, and the doc comment on open_readonly promises no writes.
        if self.readonly {
            return Ok(());
        }
        self.conn.execute(
            "insert into audit (ts,action,track,scope,entry_id,text,outcome,source,session_id) values (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![Self::now_ms(), action, track, scope, id, text, outcome, source, session],
        )?;
        Ok(())
    }

    /// Characters held by one track, across every scope, workspace and agent. The published cap is
    /// one budget per track, so every limit and usage report reads this total.
    pub fn usage_track(&self, track: &str) -> Result<usize, StoreError> {
        let used: i64 = self.conn.query_row(
            "select coalesce(sum(length(text)),0) from entries where track=?1",
            rusqlite::params![track],
            |r| r.get(0),
        )?;
        Ok(used as usize)
    }

    /// Characters in one track/scope pair, for display only. Caps and writes use `usage_track`.
    pub fn usage(&self, track: &str, scope: &str) -> Result<usize, StoreError> {
        let used: i64 = self.conn.query_row(
            "select coalesce(sum(length(text)),0) from entries where track=?1 and scope=?2",
            rusqlite::params![track, scope],
            |r| r.get(0),
        )?;
        Ok(used as usize)
    }

    /// The audit table, newest first: every add, replace, remove, query, merge and import the store recorded.
    pub fn history(&self, limit: usize) -> Result<Vec<HistoryRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "select seq,ts,action,track,scope,entry_id,text,outcome,source,session_id from audit \
             order by seq desc limit ?1",
        )?;
        let rows = stmt.query_map(rusqlite::params![limit.max(1) as i64], |r| {
            Ok(HistoryRow {
                seq: r.get(0)?,
                ts: r.get(1)?,
                action: r.get(2)?,
                track: r.get(3)?,
                scope: r.get(4)?,
                entry_id: r.get(5)?,
                text: r.get(6)?,
                outcome: r.get(7)?,
                source: r.get(8)?,
                session_id: r.get(9)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn cap(&self, track: &str) -> usize {
        match track {
            "user" => self.budgets.user,
            _ => self.budgets.agent,
        }
    }

    pub fn list_entries(&self) -> Result<Vec<Entry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "select id,track,scope,workspace_key,agent_key,text,tags,source,created_at from entries order by created_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Entry {
                id: r.get(0)?,
                track: r.get(1)?,
                scope: r.get(2)?,
                workspace_key: r.get(3)?,
                agent_key: r.get(4)?,
                text: r.get(5)?,
                tags: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                source: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &self,
        track: &str,
        scope: &str,
        text: &str,
        tags: &[String],
        source: &str,
        workspace_key: &str,
        agent_key: &str,
        session: &str,
    ) -> Result<String, StoreError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::Invalid("text is empty".into()));
        }
        if text.contains('\n') || text.contains('\r') {
            return Err(StoreError::Invalid(
                "entry text must be one line — no newline".into(),
            ));
        }
        if track != "user" && track != "agent" {
            return Err(StoreError::Invalid(format!("unknown track {track:?}")));
        }
        if scope != "user-global" && scope != "workspace" {
            return Err(StoreError::Invalid(format!("unknown scope {scope:?}")));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let tags_json = serde_json::to_string(tags).unwrap_or_else(|_| "[]".into());
        // The cap check and the insert move together: two sessions writing at once must not both
        // pass the check and jointly exceed the budget.
        let tx = Tx::begin(&self.conn)?;
        let after = self.usage_track(track)? + text.chars().count();
        let cap = self.cap(track);
        if after > cap {
            return Err(StoreError::Budget {
                track: track.into(),
                after,
                cap,
            });
        }
        self.conn.execute(
            "insert into entries (id,track,scope,workspace_key,agent_key,text,tags,source,created_at) values (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![id, track, scope, workspace_key, agent_key, text, tags_json, source, Self::now_ms()],
        )?;
        self.audit("add", track, scope, &id, text, "applied", source, session)?;
        tx.commit()?;
        Ok(id)
    }

    fn find_matches(&self, needle: &str) -> Result<Vec<Entry>, StoreError> {
        let all = self.list_entries()?;
        let lower = needle.to_lowercase();
        Ok(all
            .into_iter()
            .filter(|e| e.text.to_lowercase().contains(&lower))
            .collect())
    }

    pub fn replace(&self, needle: &str, text: &str, session: &str) -> Result<Entry, StoreError> {
        let text = self.replacement_text(text)?;
        let matches = self.find_matches(needle)?;
        self.replace_matches(needle, text, session, matches)
    }

    /// Replace one match visible to the session that asked. Notes in other workspaces or other
    /// agents' private layers are neither candidates nor ambiguities.
    pub fn replace_visible(
        &self,
        needle: &str,
        text: &str,
        session: &str,
        workspace_key: &str,
        agent_key: &str,
    ) -> Result<Entry, StoreError> {
        let text = self.replacement_text(text)?;
        let matches = self.visible_matches(needle, workspace_key, agent_key)?;
        self.replace_matches(needle, text, session, matches)
    }

    fn replacement_text<'a>(&self, text: &'a str) -> Result<&'a str, StoreError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::Invalid("text is empty".into()));
        }
        if text.contains('\n') || text.contains('\r') {
            return Err(StoreError::Invalid(
                "entry text must be one line — no newline".into(),
            ));
        }
        Ok(text)
    }

    fn replace_matches(
        &self,
        needle: &str,
        text: &str,
        session: &str,
        matches: Vec<Entry>,
    ) -> Result<Entry, StoreError> {
        if matches.is_empty() {
            return Err(StoreError::NotFound(needle.into()));
        }
        if matches.len() > 1 {
            return Err(StoreError::Ambiguous(matches.len()));
        }
        let old = matches.into_iter().next().expect("one match");
        let tx = Tx::begin(&self.conn)?;
        let delta = text.chars().count() as isize - old.text.chars().count() as isize;
        let after = (self.usage_track(&old.track)? as isize + delta).max(0) as usize;
        if after > self.cap(&old.track) {
            return Err(StoreError::Budget {
                track: old.track.clone(),
                after,
                cap: self.cap(&old.track),
            });
        }
        self.conn.execute(
            "update entries set text=?1 where id=?2",
            rusqlite::params![text, old.id],
        )?;
        self.audit(
            "replace",
            &old.track,
            &old.scope,
            &old.id,
            text,
            "applied",
            "memory-tool",
            session,
        )?;
        tx.commit()?;
        self.get(&old.id)?
            .ok_or_else(|| StoreError::NotFound(old.id.clone()))
    }

    pub fn remove(&self, needle: &str, session: &str) -> Result<Entry, StoreError> {
        let matches = self.find_matches(needle)?;
        self.remove_matches(needle, session, matches)
    }

    /// Remove one match visible to the session that asked; hidden notes never make it ambiguous.
    pub fn remove_visible(
        &self,
        needle: &str,
        session: &str,
        workspace_key: &str,
        agent_key: &str,
    ) -> Result<Entry, StoreError> {
        let matches = self.visible_matches(needle, workspace_key, agent_key)?;
        self.remove_matches(needle, session, matches)
    }

    fn visible_matches(
        &self,
        needle: &str,
        workspace_key: &str,
        agent_key: &str,
    ) -> Result<Vec<Entry>, StoreError> {
        Ok(self
            .find_matches(needle)?
            .into_iter()
            .filter(|e| crate::snapshot::entry_is_visible(e, workspace_key, agent_key))
            .collect())
    }

    fn remove_matches(
        &self,
        needle: &str,
        session: &str,
        matches: Vec<Entry>,
    ) -> Result<Entry, StoreError> {
        if matches.is_empty() {
            return Err(StoreError::NotFound(needle.into()));
        }
        if matches.len() > 1 {
            return Err(StoreError::Ambiguous(matches.len()));
        }
        let old = matches.into_iter().next().expect("one match");
        self.conn
            .execute("delete from entries where id=?1", rusqlite::params![old.id])?;
        self.audit(
            "remove",
            &old.track,
            &old.scope,
            &old.id,
            &old.text,
            "applied",
            "memory-tool",
            session,
        )?;
        Ok(old)
    }

    pub fn get(&self, id: &str) -> Result<Option<Entry>, StoreError> {
        let mut stmt = self.conn.prepare("select id,track,scope,workspace_key,agent_key,text,tags,source,created_at from entries where id=?1")?;
        let row = stmt
            .query_row(rusqlite::params![id], |r| {
                Ok(Entry {
                    id: r.get(0)?,
                    track: r.get(1)?,
                    scope: r.get(2)?,
                    workspace_key: r.get(3)?,
                    agent_key: r.get(4)?,
                    text: r.get(5)?,
                    tags: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                    source: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    /// Case-insensitive substring search over every entry, newest first.
    pub fn query(
        &self,
        pattern: &str,
        limit: usize,
        session: &str,
    ) -> Result<Vec<Entry>, StoreError> {
        let needle = pattern.to_lowercase();
        let mut hits: Vec<Entry> = self
            .list_entries()?
            .into_iter()
            .filter(|e| e.text.to_lowercase().contains(&needle))
            .collect();
        hits.sort_by_key(|e| std::cmp::Reverse(e.created_at));
        hits.truncate(limit.max(1));
        self.audit("recalled", "", "", "", "", "ok", "query", session)?;
        Ok(hits)
    }

    /// Search only the notes this session can see: global user preferences, its workspace's notes,
    /// and the shared or its own agent layer.
    pub fn query_visible(
        &self,
        pattern: &str,
        limit: usize,
        session: &str,
        workspace_key: &str,
        agent_key: &str,
    ) -> Result<Vec<Entry>, StoreError> {
        let needle = pattern.to_lowercase();
        let mut hits: Vec<Entry> = self
            .list_entries()?
            .into_iter()
            .filter(|e| crate::snapshot::entry_is_visible(e, workspace_key, agent_key))
            .filter(|e| e.text.to_lowercase().contains(&needle))
            .collect();
        hits.sort_by_key(|e| std::cmp::Reverse(e.created_at));
        hits.truncate(limit.max(1));
        self.audit("recalled", "", "", "", "", "ok", "query", session)?;
        Ok(hits)
    }

    /// A consistent copy of the live database (VACUUM INTO replays the WAL), the merge's safety net.
    pub fn backup_to(&self, dest: &Path) -> Result<(), StoreError> {
        let dest = dest.display().to_string();
        self.conn
            .execute("VACUUM INTO ?1", rusqlite::params![dest])?;
        Ok(())
    }

    /// Consolidate several entries into one (the old maintenance script's `merge`): every match must
    /// name exactly one entry, the survivors are deleted, the replacement is inserted, and the audit
    /// records the whole move. The replacement keeps a location the victims share; call `merge_at`
    /// to choose one explicitly when they differ.
    pub fn merge(
        &self,
        matches: &[String],
        track: &str,
        scope: &str,
        text: &str,
        tags: &[String],
        source: &str,
    ) -> Result<String, StoreError> {
        self.merge_at(matches, track, scope, text, tags, source, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn merge_at(
        &self,
        matches: &[String],
        track: &str,
        scope: &str,
        text: &str,
        tags: &[String],
        source: &str,
        workspace: Option<&str>,
        agent: Option<&str>,
    ) -> Result<String, StoreError> {
        if matches.is_empty() {
            return Err(StoreError::Invalid(
                "merge needs at least one --match".into(),
            ));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::Invalid(
                "merge needs --text (the one entry that survives)".into(),
            ));
        }
        if text.contains('\n') || text.contains('\r') {
            return Err(StoreError::Invalid(
                "entry text must be one line — no newline".into(),
            ));
        }
        let all = self.list_entries()?;
        let mut victims: Vec<&Entry> = Vec::new();
        for m in matches {
            // Match only inside the destination track/scope and, when one was given, destination
            // location. A visible merge must not consume a note in another workspace or layer.
            let hits: Vec<&Entry> = all
                .iter()
                .filter(|e| e.track == track && e.scope == scope)
                .filter(|e| workspace.is_none_or(|w| e.workspace_key == w))
                .filter(|e| agent.is_none_or(|a| e.agent_key == a))
                .filter(|e| e.text.contains(m.as_str()))
                .collect();
            match hits.len() {
                0 => return Err(StoreError::NotFound(m.clone())),
                1 => {
                    let hit = hits[0];
                    if victims.iter().any(|v| v.id == hit.id) {
                        return Err(StoreError::Invalid(format!(
                            "{m:?} resolves to the same entry as another match"
                        )));
                    }
                    victims.push(hit);
                }
                n => return Err(StoreError::Ambiguous(n)),
            }
        }
        let same_workspace = victims
            .iter()
            .all(|v| v.workspace_key == victims[0].workspace_key);
        let same_agent = victims.iter().all(|v| v.agent_key == victims[0].agent_key);
        let destination_workspace =
            match workspace {
                Some(w) => w.to_string(),
                None if same_workspace => victims[0].workspace_key.clone(),
                // Workspace is irrelevant to a global user preference and to a user's private layer.
                None if track == "user" || scope == "user-global" => String::new(),
                None => return Err(StoreError::Invalid(
                    "merge spans different workspaces; pass --workspace to choose the destination"
                        .into(),
                )),
            };
        if scope == "workspace" && destination_workspace.is_empty() {
            return Err(StoreError::Invalid(
                "a workspace-scoped merge needs a destination workspace; pass --workspace".into(),
            ));
        }
        let destination_agent =
            match agent {
                Some(a) => a.to_string(),
                None if same_agent => victims[0].agent_key.clone(),
                None if track == "user" => String::new(),
                None => return Err(StoreError::Invalid(
                    "merge spans different agent layers; pass --agent to choose the destination"
                        .into(),
                )),
            };
        // A consolidation replaces its victims: the budget is what the whole track ends up holding,
        // not what it holds plus the whole new text. The check and the writes move in ONE
        // transaction — the usage is read after BEGIN IMMEDIATE, so a concurrent writer cannot slip
        // past the cap between the check and the deletes (v0.4.9).
        let victims_chars: usize = victims.iter().map(|v| v.text.chars().count()).sum();
        let id = uuid::Uuid::new_v4().to_string();
        let tags_json = serde_json::to_string(tags).unwrap_or_else(|_| "[]".into());
        let tx = Tx::begin(&self.conn)?;
        let after = self.usage_track(track)?.saturating_sub(victims_chars) + text.chars().count();
        let cap = self.cap(track);
        if after > cap {
            return Err(StoreError::Budget {
                track: track.into(),
                after,
                cap,
            });
        }
        for v in &victims {
            self.conn
                .execute("delete from entries where id=?1", rusqlite::params![v.id])?;
            self.audit(
                "remove",
                &v.track,
                &v.scope,
                &v.id,
                &v.text,
                "consolidated",
                source,
                "",
            )?;
        }
        self.conn.execute(
            "insert into entries (id,track,scope,workspace_key,agent_key,text,tags,source,created_at) values (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![
                id,
                track,
                scope,
                destination_workspace,
                destination_agent,
                text,
                tags_json,
                source,
                Self::now_ms()
            ],
        )?;
        self.audit(
            "consolidate",
            track,
            scope,
            &id,
            text,
            "applied",
            source,
            "",
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// One snapshot body per session: the caller freezes it.
    pub fn snapshot(&self, workspace_key: &str, agent_key: &str) -> Result<String, StoreError> {
        Ok(crate::snapshot::render_snapshot(
            &self.list_entries()?,
            &self.budgets,
            workspace_key,
            agent_key,
        ))
    }

    /// Import from a dsh-memento database; idempotent by id.
    pub fn import_from_memento(&self, memento_path: &Path) -> Result<usize, StoreError> {
        if !memento_path.exists() {
            return Ok(0);
        }
        // The source is read-only here too: importing must never write to the legacy store.
        let src =
            Connection::open_with_flags(memento_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut stmt = src.prepare("select id,track,scope,workspace_key,agent_key,text,tags,source,created_at from entries")?;
        let rows = stmt.query_map([], |r| {
            Ok(Entry {
                id: r.get(0)?,
                track: r.get(1)?,
                scope: r.get(2)?,
                workspace_key: r.get(3)?,
                agent_key: r.get(4)?,
                text: r.get(5)?,
                tags: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                source: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        let mut imported = 0;
        for row in rows {
            let e = row?;
            let exists: Option<String> = self
                .conn
                .query_row(
                    "select id from entries where id=?1",
                    rusqlite::params![e.id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                continue;
            }
            // The caps hold at import too: a legacy entry that would blow the budget is skipped and
            // audited as such, never silently loaded past the store's own limits.
            let after = self.usage_track(&e.track)? + e.text.chars().count();
            if after > self.cap(&e.track) {
                self.audit(
                    "import",
                    &e.track,
                    &e.scope,
                    &e.id,
                    &e.text,
                    "skipped: over budget",
                    "migration",
                    "",
                )?;
                continue;
            }
            self.conn.execute(
                "insert into entries (id,track,scope,workspace_key,agent_key,text,tags,source,created_at) values (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![e.id, e.track, e.scope, e.workspace_key, e.agent_key, e.text, serde_json::to_string(&e.tags).unwrap_or_else(|_| "[]".into()), e.source, e.created_at],
            )?;
            self.audit(
                "import",
                &e.track,
                &e.scope,
                &e.id,
                &e.text,
                "imported from dsh-memento",
                "migration",
                "",
            )?;
            imported += 1;
        }
        Ok(imported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn merge_replaces_the_matches_inside_one_track_and_refuses_ambiguity() {
        let dir = std::env::temp_dir().join(format!("optimisemd-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::open(&dir.join("m.db"), Budgets::default()).unwrap();
        store
            .add(
                "user",
                "user-global",
                "Prefer short answers.",
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        store
            .add(
                "user",
                "user-global",
                "Prefer plain words.",
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "A fact that mentions Prefer.",
                &[],
                "test",
                "ws",
                "",
                "",
            )
            .unwrap();
        // the match only counts inside the destination track/scope, as the old merge did
        store
            .merge(
                &["Prefer short".into()],
                "user",
                "user-global",
                "Prefer short, plain answers.",
                &[],
                "test",
            )
            .unwrap();
        let texts: Vec<String> = store
            .list_entries()
            .unwrap()
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert!(texts.contains(&"Prefer short, plain answers.".to_string()));
        assert!(!texts.contains(&"Prefer short answers.".to_string()));
        assert!(texts.contains(&"A fact that mentions Prefer.".to_string()));
        // "Prefer" now matches one user row and the agent row — but only the user row is in scope
        store
            .merge_at(
                &["Prefer".into()],
                "agent",
                "workspace",
                "A fact.",
                &[],
                "test",
                Some("ws"),
                None,
            )
            .unwrap();
        let texts: Vec<String> = store
            .list_entries()
            .unwrap()
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert!(texts.contains(&"A fact.".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fresh(tag: &str) -> (PathBuf, Store) {
        let dir =
            std::env::temp_dir().join(format!("optimisemd-hard-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::open(&dir.join("m.db"), Budgets::default()).unwrap();
        (dir, store)
    }

    #[test]
    fn merge_budget_counts_the_victims_it_replaces() {
        let (dir, store) = fresh("budget");
        let big = "A".repeat(1900);
        store
            .add("user", "user-global", &big, &[], "test", "", "", "")
            .unwrap();
        store
            .add(
                "user",
                "user-global",
                "B".repeat(50).as_str(),
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        // A consolidation that shrinks the pair must not be refused: 400 chars replace 1950.
        let id = store
            .merge(
                &["AAAA".into(), "BBBBB".into()],
                "user",
                "user-global",
                "C".repeat(400).as_str(),
                &[],
                "test",
            )
            .expect("a shrinking merge fits the cap");
        assert!(store.get(&id).unwrap().is_some());
        let (dir2, store2) = fresh("budget2");
        store2
            .add("user", "user-global", &big, &[], "test", "", "", "")
            .unwrap();
        // A merge that grows the pair past the cap is still refused — and refused *whole*: the
        // victim is still there, the replacement is not, and the usage did not move.
        let before: Vec<String> = store2
            .list_entries()
            .unwrap()
            .iter()
            .map(|e| e.id.clone())
            .collect();
        let usage_before = store2.usage("user", "user-global").unwrap();
        assert!(matches!(
            store2.merge(
                &["AAAA".into()],
                "user",
                "user-global",
                &"D".repeat(2500),
                &[],
                "test"
            ),
            Err(StoreError::Budget { .. })
        ));
        let after_ids: Vec<String> = store2
            .list_entries()
            .unwrap()
            .iter()
            .map(|e| e.id.clone())
            .collect();
        assert_eq!(
            before, after_ids,
            "a refused merge must not delete anything"
        );
        assert_eq!(
            usage_before,
            store2.usage("user", "user-global").unwrap(),
            "a refused merge must not change the usage"
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);
    }

    // The cap check must run INSIDE the write transaction: a row committed by another writer while
    // the merge waits for the lock has to count. With the read outside BEGIN IMMEDIATE the merge
    // reads the pre-commit usage and writes a store that is over its cap (red before 0.4.10).
    #[test]
    fn a_merge_counts_a_row_committed_while_it_waited_for_the_lock() {
        let (dir, store) = fresh("merge-lock");
        store
            .add(
                "user",
                "user-global",
                "AAAA".repeat(475).as_str(), // 1900 chars
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        let path = dir.join("m.db");
        let other = Connection::open(&path).unwrap();
        other
            .busy_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        other
            .execute(
                "insert into entries (id,track,scope,workspace_key,agent_key,text,tags,source,created_at) values (?1,?2,?3,'','',?4,?5,?6,?7)",
                rusqlite::params![
                    "other-row",
                    "user",
                    "user-global",
                    "X".repeat(1900),
                    "[]",
                    "test",
                    1_763_000_000i64
                ],
            )
            .unwrap();
        let dir2 = dir.clone();
        let waiter = std::thread::spawn(move || {
            let s = Store::open(&dir2.join("m.db"), Budgets::default()).unwrap();
            s.merge(
                &["AAAA".into()],
                "user",
                "user-global",
                &"C".repeat(200),
                &[],
                "test",
            )
        });
        // Let the merge block on the lock, then commit: 1900 + 1900 + 200 - 1900 > 2000.
        std::thread::sleep(std::time::Duration::from_millis(400));
        other.execute_batch("COMMIT").unwrap();
        let result = waiter.join().unwrap();
        assert!(
            matches!(result, Err(StoreError::Budget { .. })),
            "the merge must count the row committed while it waited: {result:?}"
        );
        // The refusal is whole: both rows are still there and the survivor was not written.
        let texts: Vec<String> = store
            .list_entries()
            .unwrap()
            .into_iter()
            .map(|e| e.text)
            .collect();
        assert_eq!(texts.len(), 2, "a refused merge deletes nothing: {texts:?}");
        assert!(
            !texts.iter().any(|t| t.starts_with("CCCC")),
            "a refused merge writes nothing: {texts:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_refuses_empty_text() {
        let (dir, store) = fresh("empty");
        store
            .add(
                "user",
                "user-global",
                "Hello world",
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        assert!(matches!(
            store.replace("Hello", "   ", "s1"),
            Err(StoreError::Invalid(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn entry_text_must_be_one_line() {
        let (dir, store) = fresh("newline");
        assert!(matches!(
            store.add("user", "user-global", "a\nb", &[], "test", "", "", ""),
            Err(StoreError::Invalid(_))
        ));
        store
            .add(
                "user",
                "user-global",
                "Hello world",
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        assert!(matches!(
            store.replace("Hello", "line one\nline two", "s1"),
            Err(StoreError::Invalid(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_and_remove_match_case_insensitively() {
        let (dir, store) = fresh("case");
        store
            .add(
                "user",
                "user-global",
                "Hello World",
                &[],
                "test",
                "",
                "",
                "",
            )
            .unwrap();
        let e = store.replace("hello wor", "Howdy World", "s1").unwrap();
        assert_eq!(e.text, "Howdy World");
        store.remove("HOWDY", "s1").unwrap();
        assert!(store.list_entries().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_skips_entries_over_the_cap() {
        let (dir, store) = fresh("import");
        let src_dir =
            std::env::temp_dir().join(format!("optimisemd-memento-{}", std::process::id()));
        let _ = fs::remove_dir_all(&src_dir);
        let src = Store::open(
            &src_dir.join("m.db"),
            Budgets {
                user: 100_000,
                agent: 100_000,
            },
        )
        .unwrap();
        src.add(
            "user",
            "user-global",
            &"X".repeat(5000),
            &[],
            "test",
            "",
            "",
            "",
        )
        .unwrap();
        src.add(
            "user",
            "user-global",
            "a small fact",
            &[],
            "test",
            "",
            "",
            "",
        )
        .unwrap();
        let n = store.import_from_memento(&src_dir.join("m.db")).unwrap();
        assert_eq!(n, 1, "the over-cap entry must not import");
        assert_eq!(
            store.usage("user", "user-global").unwrap(),
            "a small fact".len()
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&src_dir);
    }

    #[test]
    fn visible_query_ignores_notes_from_another_workspace_or_agent() {
        let (dir, store) = fresh("visible-query");
        let add = |track: &str, scope: &str, text: &str, ws: &str, agent: &str| {
            store
                .add(track, scope, text, &[], "test", ws, agent, "")
                .unwrap();
        };
        add("user", "user-global", "visible shared user", "ws-a", "");
        add("user", "user-global", "visible other user", "ws-b", "");
        add("user", "workspace", "visible private user", "ws-a", "");
        add(
            "user",
            "workspace",
            "visible user with other agent",
            "ws-a",
            "other",
        );
        add("agent", "workspace", "visible shared agent", "ws-a", "");
        add(
            "agent",
            "workspace",
            "visible preset agent",
            "ws-a",
            "preset",
        );
        add(
            "agent",
            "user-global",
            "visible global shared agent",
            "ws-b",
            "",
        );
        add(
            "agent",
            "user-global",
            "visible global preset agent",
            "ws-b",
            "preset",
        );
        add("user", "workspace", "hidden private user", "ws-b", "");
        add("agent", "workspace", "hidden shared agent", "ws-b", "");
        add("agent", "workspace", "hidden other agent", "ws-a", "other");
        add(
            "agent",
            "user-global",
            "hidden global other agent",
            "ws-b",
            "other",
        );

        let hits = store
            .query_visible("visible", 50, "s1", "ws-a", "preset")
            .unwrap();
        let mut texts: Vec<&str> = hits.iter().map(|e| e.text.as_str()).collect();
        texts.sort();
        assert_eq!(
            texts,
            vec![
                "visible global preset agent",
                "visible global shared agent",
                "visible other user",
                "visible preset agent",
                "visible private user",
                "visible shared agent",
                "visible shared user",
                "visible user with other agent",
            ]
        );
        assert!(store
            .query_visible("hidden", 50, "s1", "ws-a", "preset")
            .unwrap()
            .is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scoped_replace_and_remove_cannot_touch_hidden_notes() {
        let (dir, store) = fresh("visible-mutate");
        store
            .add(
                "user",
                "workspace",
                "visible private user",
                &[],
                "test",
                "ws-a",
                "",
                "",
            )
            .unwrap();
        store
            .add(
                "user",
                "workspace",
                "hidden private user",
                &[],
                "test",
                "ws-b",
                "",
                "",
            )
            .unwrap();
        // A hidden hit with the same words must not make the visible hit ambiguous.
        store
            .add(
                "user",
                "workspace",
                "hidden duplicate visible private user",
                &[],
                "test",
                "ws-b",
                "",
                "",
            )
            .unwrap();

        let changed = store
            .replace_visible(
                "visible private user",
                "updated visible user",
                "s1",
                "ws-a",
                "",
            )
            .unwrap();
        assert_eq!(changed.text, "updated visible user");
        let all = store.list_entries().unwrap();
        assert_eq!(
            all.iter()
                .filter(|e| e.text == "updated visible user")
                .count(),
            1
        );
        assert_eq!(
            all.iter()
                .filter(|e| e.text == "hidden private user")
                .count(),
            1
        );
        assert_eq!(
            all.iter()
                .filter(|e| e.text == "hidden duplicate visible private user")
                .count(),
            1
        );

        assert!(matches!(
            store.remove_visible("hidden private user", "s1", "ws-a", ""),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.replace_visible(
                "hidden duplicate visible private user",
                "no",
                "s1",
                "ws-a",
                ""
            ),
            Err(StoreError::NotFound(_))
        ));
        assert_eq!(store.list_entries().unwrap().len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_keeps_the_location_the_visible_notes_shared() {
        let (dir, store) = fresh("merge-location");
        store
            .add(
                "agent",
                "workspace",
                "alpha one",
                &[],
                "test",
                "ws-a",
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "alpha two",
                &[],
                "test",
                "ws-a",
                "preset",
                "",
            )
            .unwrap();
        let id = store
            .merge(
                &["alpha one".into(), "alpha two".into()],
                "agent",
                "workspace",
                "combined alpha",
                &[],
                "test",
            )
            .unwrap();
        let merged = store.get(&id).unwrap().unwrap();
        assert_eq!(merged.workspace_key, "ws-a");
        assert_eq!(merged.agent_key, "preset");
        let hidden = store
            .snapshot("ws-b", "preset")
            .unwrap()
            .contains("combined alpha");
        assert!(!hidden, "the merged note vanished from its own workspace");
        assert!(store
            .snapshot("ws-a", "preset")
            .unwrap()
            .contains("combined alpha"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn budgets_are_one_total_for_the_whole_track() {
        let (dir, store) = fresh("track-budget");
        store
            .add(
                "user",
                "workspace",
                &"A".repeat(1100),
                &[],
                "test",
                "ws-a",
                "",
                "",
            )
            .unwrap();
        let err = store
            .add(
                "user",
                "user-global",
                &"B".repeat(1100),
                &[],
                "test",
                "ws-a",
                "",
                "",
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                StoreError::Budget {
                    after: 2200,
                    cap: 2000,
                    ..
                }
            ),
            "{err:?}"
        );

        let (dir2, store2) = fresh("track-budget-agent");
        store2
            .add(
                "agent",
                "workspace",
                &"C".repeat(2100),
                &[],
                "test",
                "ws-a",
                "",
                "",
            )
            .unwrap();
        let err = store2
            .add(
                "agent",
                "user-global",
                &"D".repeat(2000),
                &[],
                "test",
                "ws-a",
                "",
                "",
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                StoreError::Budget {
                    after: 4100,
                    cap: 4000,
                    ..
                }
            ),
            "{err:?}"
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);
    }

    #[test]
    fn an_over_cap_store_loads_only_its_newest_notes() {
        let dir = std::env::temp_dir().join(format!(
            "optimisemd-hard-legacy-load-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("m.db");
        // The old accounting enforced the cap per scope, so a user track could hold 3000 chars.
        let legacy = Store::open(
            &path,
            Budgets {
                user: 4000,
                agent: 8000,
            },
        )
        .unwrap();
        let old = format!("OLD {}", "A".repeat(1496));
        let new = format!("NEW {}", "B".repeat(1496));
        legacy
            .add("user", "user-global", &old, &[], "test", "ws-a", "", "")
            .unwrap();
        legacy
            .add("user", "workspace", &new, &[], "test", "ws-a", "", "")
            .unwrap();
        legacy
            .conn
            .execute(
                "update entries set created_at = case when text like 'OLD %' then 1000 else 2000 end",
                [],
            )
            .unwrap();
        drop(legacy);

        let store = Store::open(&path, Budgets::default()).unwrap();
        let snap = store.snapshot("ws-a", "").unwrap();
        assert!(
            snap.contains("Tier-0 memory — user 3000/2000 · agent 0/4000"),
            "{snap}"
        );
        assert!(snap.contains(&new), "{snap}");
        assert!(!snap.contains(&old), "{snap}");
        assert!(
            !snap.contains("[user/user-global]"),
            "the oldest note should not be loaded: {snap}"
        );
        assert_eq!(
            store.list_entries().unwrap().len(),
            2,
            "trimming the loaded set must not delete stored notes"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use std::fs;

    #[test]
    fn history_lists_every_operation_newest_first() {
        let dir = std::env::temp_dir().join(format!("optimisemd-history-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::open(&dir.join("m.db"), Budgets::default()).unwrap();
        let tags: Vec<String> = Vec::new();
        store
            .add(
                "user",
                "user-global",
                "first fact",
                &tags,
                "test",
                "/ws",
                "",
                "s1",
            )
            .unwrap();
        store.replace("first", "second fact", "s1").unwrap();
        store.remove("second", "s1").unwrap();
        store.query("second", 5, "s1").unwrap();
        let rows = store.history(10).unwrap();
        let actions: Vec<&str> = rows.iter().map(|r| r.action.as_str()).collect();
        assert_eq!(actions, ["recalled", "remove", "replace", "add"]);
    }

    #[test]
    fn query_works_on_the_readonly_handle_without_writing_an_audit_row() {
        let dir = std::env::temp_dir().join(format!("optimisemd-readonly-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("m.db");
        {
            let store = Store::open(&path, Budgets::default()).unwrap();
            store
                .add(
                    "user",
                    "user-global",
                    "telegram watchdog runs every minute",
                    &[],
                    "test",
                    "",
                    "",
                    "",
                )
                .unwrap();
        }
        let hits = {
            let read = Store::open_readonly(&path).unwrap();
            let hits = read.query("watchdog", 5, "").unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(read.history(10).unwrap().len(), 1);
            hits
        };
        assert_eq!(hits[0].text, "telegram watchdog runs every minute");
    }
}
