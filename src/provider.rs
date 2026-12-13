//! Read-only adapter for the desktop session index and its turn history.
use crate::index::Index;
use crate::quote;
use std::env;
use std::ffi::{c_char, c_int, c_void, CString};
use std::fmt::Write;
use std::marker::PhantomData;

use std::ptr;

pub const PRIMARY: &str = "codex";
pub const HOSTS: &[&str] = &[PRIMARY, "codex-computer-use-swift", "codex-code-mode-host"];
pub const TAG: &str = "CODEX_THREAD_ID=";
pub const TOOL_HOSTS: &[&str] = &[
    "powershell",
    "pwsh",
    "cmd",
    "bash",
    "sh",
    "wsl",
    "python",
    "python3",
    "node",
    "node_repl",
    "codex-command-runner",
    "codex-windows-sandbox-runner",
    "codex-code-mode-host",
    "mcp-for-blender",
];

const QUIET_MS: u64 = 15 * 60 * 1000;
type Result<T> = std::result::Result<T, ()>;
pub type Roots = Index<String, String>;

// Retain every descendant edge, including closed agents with surviving processes.
// UNION, rather than UNION ALL, also terminates if a malformed edge creates a cycle.
const ROOTS: &str = "
    WITH RECURSIVE tree(id,root) AS (
        SELECT id,id FROM threads WHERE archived=0 AND thread_source='user'
        UNION
        SELECT e.child_thread_id,tree.root FROM tree
        JOIN thread_spawn_edges e ON e.parent_thread_id=tree.id
    ) SELECT id,root FROM tree ORDER BY id";

// The title and preview columns can be raw prompts. Only expose display names.
const THREADS: &str = "
    SELECT t.id, NULLIF(trim(t.name),''), p.name, t.cwd, t.model,
           coalesce(t.updated_at_ms, t.updated_at * 1000), t.tokens_used,
           t.thread_source, coalesce(t.agent_path,t.agent_role,'子代理')
    FROM threads t LEFT JOIN projects p ON p.id=t.project_id
    WHERE t.archived=0 AND (t.thread_source='user' OR
          (t.thread_source='subagent' AND coalesce(t.updated_at_ms,t.updated_at*1000) >= ?))
    ORDER BY t.updated_at_ms DESC";

// Export mode deliberately does not select names, project details, paths,
// models or tokens, and works without a projects table.
const SUMMARY_THREADS: &str = "
    SELECT id, coalesce(updated_at_ms, updated_at * 1000), thread_source
    FROM threads
    WHERE archived=0 AND (thread_source='user' OR
          (thread_source='subagent' AND coalesce(updated_at_ms,updated_at*1000) >= ?))
    ORDER BY updated_at_ms DESC";

// Indexed seeks only. Times for turns are seconds, item times are milliseconds.
const TURN: &str = "
    SELECT t.status, t.started_at*1000, t.completed_at*1000,
           i.item_type, coalesce(i.completed_at_ms,i.started_at_ms,i.created_at_ms), i.completed_at_ms
    FROM thread_turns t LEFT JOIN thread_items i ON i.rowid=(
        SELECT rowid FROM thread_items WHERE thread_id=t.thread_id
        AND turn_id=t.turn_id AND t.status='inProgress' ORDER BY rollout_ordinal DESC LIMIT 1)
    WHERE t.thread_id=? ORDER BY t.rollout_ordinal DESC LIMIT 1";

/// Main conversations only. The ID is an internal resource lookup key and must
/// be replaced by a per-run anonymous key before publishing this summary.
pub struct SessionSummary {
    pub id: String,
    pub status: &'static str,
    pub agents: usize,
}

pub struct Provider {
    export_only: bool,
    state: Option<Db>,
    history: Option<Db>,
    versions: Option<(u64, u64)>,
    reopen: u64,
    expire: u64,
    json: String,
    summaries: Vec<SessionSummary>,
    roots: Roots,
    warning: Option<&'static str>,
}

impl Provider {
    pub fn new(export_only: bool) -> Self {
        Self {
            export_only,
            state: None,
            history: None,
            versions: None,
            reopen: 0,
            expire: 0,
            json: "[]".into(),
            summaries: Vec::new(),
            roots: Roots::new(),
            warning: None,
        }
    }

    pub fn sessions_json(&self) -> &str {
        &self.json
    }
    pub fn summaries(&self) -> &[SessionSummary] {
        &self.summaries
    }
    pub fn roots(&self) -> &Roots {
        &self.roots
    }
    pub fn warning(&self) -> Option<&str> {
        self.warning
    }

    pub fn refresh(&mut self, now_ms: u64) {
        if self.read(now_ms).is_err() {
            self.state = None;
            self.history = None;
            self.versions = None;
            self.warning = Some(if self.roots.is_empty() {
                "无法读取本地会话索引"
            } else {
                "会话数据暂不可用，显示上次采样"
            });
        }
    }

    fn read(&mut self, now: u64) -> Result<()> {
        // Reopen periodically to follow version upgrades. No read transaction is
        // held between samples, so the desktop app can keep checkpointing its WAL.
        if self.state.is_none() || now >= self.reopen {
            self.state = Some(Db::open("state")?);
            self.history = Db::open("thread_history").ok();
            self.versions = None;
            self.reopen = now.saturating_add(if self.history.is_some() {
                60_000
            } else {
                5_000
            });
        }
        let state = self.state.as_ref().ok_or(())?;
        let versions = (
            state.version()?,
            self.history
                .as_ref()
                .map(Db::version)
                .transpose()?
                .unwrap_or(0),
        );
        if self.versions == Some(versions) && now < self.expire {
            return Ok(());
        }

        let mut roots = Roots::new();
        let mut edges = state.prepare(ROOTS)?;
        while edges.step()? {
            roots.insert(
                edges.text(0).ok_or(())?.to_owned(),
                edges.text(1).ok_or(())?.to_owned(),
            );
        }
        let (sql, time_idx, source_idx) = if self.export_only {
            (SUMMARY_THREADS, 1, 2)
        } else {
            (THREADS, 5, 7)
        };
        let mut rows = state.prepare(sql)?;
        rows.bind_num(now.saturating_sub(QUIET_MS))?;
        let mut history = self.history.as_ref().and_then(|db| db.prepare(TURN).ok());
        let mut json = String::with_capacity(if self.export_only {
            2
        } else {
            self.json.len().max(4096)
        });
        let mut summaries = Vec::with_capacity(self.summaries.len());
        let mut agent_counts = Index::<&str, usize>::new();
        let mut expire = u64::MAX;
        json.push('[');
        while rows.step()? {
            let id = rows.text(0).ok_or(())?;
            let agent = rows.text(source_idx) == Some("subagent");
            let parent = if agent {
                roots.get(id).map(String::as_str)
            } else {
                None
            };
            if agent && parent.is_none() {
                continue;
            }
            let mut turn = None;
            if let Some(query) = history.as_mut() {
                query.bind_text(id)?;
                if query.step()? {
                    turn = Some(&*query);
                }
            }
            let started = turn.and_then(|t| t.num(1));
            let ended = turn.and_then(|t| t.num(2));
            let indexed = rows.num(time_idx);
            let updated = [indexed, started, ended, turn.and_then(|t| t.num(4))]
                .into_iter()
                .flatten()
                .max()
                .unwrap_or(0);
            let item = turn.and_then(|t| t.text(3)).unwrap_or("");
            let status = match turn.and_then(|t| t.text(0)).unwrap_or("") {
                "inProgress"
                    if turn.and_then(|t| t.num(5)).is_none()
                        && matches!(
                            item,
                            "requestUserInput" | "toolRequestUserInput" | "approvalRequest"
                        ) =>
                {
                    "waiting"
                }
                "inProgress" if now.saturating_sub(updated) > QUIET_MS => "stale",
                "inProgress" => "running",
                "completed" => "completed",
                "interrupted" | "cancelled" => "interrupted",
                "failed" | "error" => "failed",
                "waitingForApproval" | "waitingForInput" => "waiting",
                _ => "unknown",
            };
            if agent && !matches!(status, "running" | "waiting") {
                continue;
            }
            if let Some(root) = parent {
                // Rows are ordered by recency, so children can precede their root.
                *agent_counts.ensure(root) += 1;
                // THREADS uses the index timestamp, even for waiting agents or
                // when turn history has advanced beyond the session index.
                expire = expire.min(indexed.unwrap_or(0).saturating_add(QUIET_MS + 1));
            } else {
                summaries.push(SessionSummary {
                    id: id.to_owned(),
                    status,
                    agents: 0,
                });
            }
            if status == "running" {
                expire = expire.min(updated.saturating_add(QUIET_MS + 1));
            }
            if self.export_only {
                continue;
            }
            let activity = match status {
                "running" => Some(activity(item)),
                "waiting" => Some("等待确认"),
                "stale" => Some("超过 15 分钟无更新"),
                _ => None,
            };
            let raw = rows.text(3).unwrap_or("");
            let unc;
            let cwd = if let Some(path) = raw.strip_prefix(r"\\?\UNC\") {
                unc = format!(r"\\{path}");
                &unc
            } else {
                raw.strip_prefix(r"\\?\").unwrap_or(raw)
            };
            let project = rows
                .text(2)
                .or_else(|| {
                    cwd.trim_end_matches(['\\', '/'])
                        .rsplit(['\\', '/'])
                        .next()
                        .filter(|v| !v.is_empty())
                })
                .unwrap_or("未分组");
            let fallback;
            let title = if let Some(name) = rows.text(1) {
                name
            } else if agent {
                rows.text(8).unwrap_or("子代理")
            } else {
                let suffix = id.get(id.len().saturating_sub(6)..).unwrap_or(id);
                fallback = format!("未命名对话 · {suffix}");
                &fallback
            };
            if json.len() > 1 {
                json.push(',');
            }
            json.push('{');
            for (key, value) in [
                ("id", Some(id)),
                ("title", Some(title)),
                ("project", Some(project)),
                ("cwd", Some(cwd)),
                ("model", rows.text(4)),
                ("status", Some(status)),
                ("activity", activity),
                ("parentId", parent),
            ] {
                write!(json, "\"{key}\":").unwrap();
                if let Some(s) = value {
                    quote(&mut json, s);
                } else {
                    json.push_str("null");
                }
                json.push(',');
            }
            for (key, value) in [
                ("startedMs", started),
                ("endedMs", ended),
                ("tokens", rows.num(6)),
            ] {
                write!(json, "\"{key}\":").unwrap();
                if let Some(n) = value {
                    write!(json, "{n}").unwrap();
                } else {
                    json.push_str("null");
                }
                json.push(',');
            }
            write!(json, "\"updatedMs\":{updated},\"isAgent\":{agent}}}").unwrap();
        }
        json.push(']');
        for summary in &mut summaries {
            summary.agents = agent_counts.get(summary.id.as_str()).copied().unwrap_or(0);
        }
        self.warning = history
            .is_none()
            .then_some("无法读取本地回合记录，部分状态未知");
        self.json = json;
        self.summaries = summaries;
        self.roots = roots;
        self.expire = expire;
        self.versions = Some(versions);
        Ok(())
    }
}

fn activity(item: &str) -> &'static str {
    match item {
        "userMessage" => "接收任务",
        "reasoning" => "推理",
        "agentMessage" => "生成回复",
        "commandExecution" => "执行命令",
        "fileChange" => "编辑文件",
        "webSearch" => "网络搜索",
        "mcpToolCall" | "dynamicToolCall" => "调用工具",
        "subAgentActivity" | "collabAgentToolCall" => "代理协作",
        "imageGeneration" => "生成图片",
        "imageView" => "查看图片",
        "contextCompaction" => "整理上下文",
        "sleep" => "定时等待",
        _ => "处理中",
    }
}

// Ask Windows for just the versioned files belonging to this provider.
// This also avoids scanning all other entries in a potentially large user profile.
#[repr(C)]
struct FindData {
    attributes: u32,
    times: [u32; 6],
    size: [u32; 2],
    reserved: [u32; 2],
    name: [u16; 260],
    short_name: [u16; 14],
}
#[link(name = "kernel32")]
extern "system" {
    fn FindFirstFileW(pattern: *const u16, row: *mut FindData) -> isize;
    fn FindNextFileW(handle: isize, row: *mut FindData) -> i32;
    fn FindClose(handle: isize) -> i32;
}
fn database(stem: &str) -> Result<String> {
    let base = env::var("CODEX_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env::var("USERPROFILE").ok().map(|s| format!("{s}\\.codex")))
        .ok_or(())?;
    let home = base.trim_end_matches(['\\', '/']);
    let prefix = format!("{stem}_");
    let pattern = crate::wide(&format!("{home}\\{prefix}*.sqlite"));
    let mut row: FindData = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(pattern.as_ptr(), &mut row) };
    if handle == -1 {
        return Err(());
    }
    let mut latest: Option<(u32, String)> = None;
    loop {
        if row.attributes & 0x10 == 0 {
            let end = row
                .name
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(row.name.len());
            if let Ok(name) = String::from_utf16(&row.name[..end]) {
                let v = name
                    .strip_prefix(&prefix)
                    .and_then(|n| n.strip_suffix(".sqlite"))
                    .and_then(|s| s.parse::<u32>().ok());
                if let Some(n) = v {
                    if latest.as_ref().is_none_or(|(prev, _)| n > *prev) {
                        latest = Some((n, name))
                    }
                }
            }
        }
        if unsafe { FindNextFileW(handle, &mut row) } == 0 {
            break;
        }
    }
    unsafe { FindClose(handle) };
    latest.map(|(_, name)| format!("{home}\\{name}")).ok_or(())
}
#[test]
fn find_data_layout() {
    assert_eq!(std::mem::size_of::<FindData>(), 592)
}

type Handle = *mut c_void;
struct Db(Handle);
struct Query<'a>(Handle, PhantomData<&'a Db>);

impl Db {
    fn open(stem: &str) -> Result<Self> {
        let file = CString::new(database(stem)?).map_err(|_| ())?;
        let mut handle = ptr::null_mut();
        // SQLITE_OPEN_READONLY. Keep the live WAL visible; never mark it immutable.
        let rc = unsafe { sqlite3_open_v2(file.as_ptr(), &mut handle, 1, ptr::null()) };
        let db = Self(handle);
        if rc != 0 {
            return Err(());
        }
        unsafe {
            sqlite3_busy_timeout(handle, 80);
        }
        // Per-connection limits only. These pragmas never update the database file.
        db.prepare("PRAGMA cache_size=-256")?.step()?;
        db.prepare("PRAGMA query_only=ON")?.step()?;
        Ok(db)
    }

    fn prepare(&self, sql: &str) -> Result<Query<'_>> {
        let mut q = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.0,
                sql.as_ptr().cast(),
                sql.len() as c_int,
                &mut q,
                ptr::null_mut(),
            )
        };
        if rc != 0 || q.is_null() {
            return Err(());
        }
        Ok(Query(q, PhantomData))
    }

    fn version(&self) -> Result<u64> {
        let mut q = self.prepare("PRAGMA data_version")?;
        if !q.step()? {
            return Err(());
        }
        q.num(0).ok_or(())
    }
}

impl Query<'_> {
    fn bind_num(&mut self, n: u64) -> Result<()> {
        if unsafe { sqlite3_bind_int64(self.0, 1, n as i64) } == 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    fn bind_text(&mut self, s: &str) -> Result<()> {
        // SQLITE_TRANSIENT copies the ID, so no borrowed data can escape the call.
        unsafe {
            if sqlite3_reset(self.0) != 0
                || sqlite3_bind_text(self.0, 1, s.as_ptr().cast(), s.len() as c_int, usize::MAX)
                    != 0
            {
                return Err(());
            }
        }
        Ok(())
    }

    fn step(&mut self) -> Result<bool> {
        match unsafe { sqlite3_step(self.0) } {
            100 => Ok(true),
            101 => Ok(false),
            _ => Err(()),
        }
    }

    fn num(&self, i: c_int) -> Option<u64> {
        unsafe {
            if sqlite3_column_type(self.0, i) == 5 {
                return None;
            }
            sqlite3_column_int64(self.0, i).try_into().ok()
        }
    }

    fn text(&self, i: c_int) -> Option<&str> {
        // All text columns here are UTF-8 reads only. step/reset require &mut self,
        // so references cannot outlive the current row.
        unsafe {
            let data = sqlite3_column_text(self.0, i);
            if data.is_null() {
                return None;
            }
            let len = sqlite3_column_bytes(self.0, i) as usize;
            std::str::from_utf8(std::slice::from_raw_parts(data, len)).ok()
        }
    }
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        unsafe {
            sqlite3_finalize(self.0);
        }
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        unsafe {
            sqlite3_close_v2(self.0);
        }
    }
}

#[link(name = "winsqlite3")]
extern "system" {
    fn sqlite3_open_v2(
        path: *const c_char,
        db: *mut Handle,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: Handle) -> c_int;
    fn sqlite3_busy_timeout(db: Handle, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(
        db: Handle,
        sql: *const c_char,
        bytes: c_int,
        stmt: *mut Handle,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_bind_int64(stmt: Handle, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_text(
        stmt: Handle,
        index: c_int,
        value: *const c_char,
        len: c_int,
        destructor: usize,
    ) -> c_int;
    fn sqlite3_reset(stmt: Handle) -> c_int;
    fn sqlite3_step(stmt: Handle) -> c_int;
    fn sqlite3_finalize(stmt: Handle) -> c_int;
    fn sqlite3_column_type(stmt: Handle, i: c_int) -> c_int;
    fn sqlite3_column_text(stmt: Handle, i: c_int) -> *const u8;
    fn sqlite3_column_bytes(stmt: Handle, i: c_int) -> c_int;
    fn sqlite3_column_int64(stmt: Handle, i: c_int) -> i64;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Private in-memory fixtures only. Never open a profile in these tests.
    fn fixture(sql: &[&str]) -> Db {
        let mut handle = ptr::null_mut();
        let rc = unsafe { sqlite3_open_v2(c":memory:".as_ptr(), &mut handle, 6, ptr::null()) };
        assert_eq!(rc, 0);
        let db = Db(handle);
        for statement in sql {
            assert!(!db.prepare(statement).unwrap().step().unwrap());
        }
        db
    }

    fn provider() -> Provider {
        let state = fixture(&[
            "CREATE TABLE threads(id, thread_source, updated_at_ms, archived DEFAULT 0,
             name, project_id, cwd, model, updated_at, tokens_used, agent_path, agent_role)",
            "CREATE TABLE projects(id, name)",
            "CREATE TABLE thread_spawn_edges(parent_thread_id, child_thread_id)",
            "INSERT INTO threads(id,thread_source,updated_at_ms) VALUES
             ('root','user',950),('other','user',1030),('a','subagent',1000),
             ('b','subagent',1010),('done','subagent',1020),('orphan','subagent',1030)",
            "INSERT INTO thread_spawn_edges VALUES ('root','a'),('a','b'),('other','done')",
        ]);
        let history = fixture(&[
            "CREATE TABLE thread_turns(thread_id, turn_id, status, started_at, completed_at, rollout_ordinal)",
            "CREATE TABLE thread_items(thread_id, turn_id, item_type, completed_at_ms,
             started_at_ms, created_at_ms, rollout_ordinal)",
            "INSERT INTO thread_turns VALUES ('root',1,'completed',0,0,1),('other',1,'inProgress',1,NULL,1),
             ('a',1,'waitingForInput',1,NULL,1),('b',1,'inProgress',2,NULL,1),
             ('done',1,'completed',1,1,1),('orphan',1,'inProgress',1,NULL,1)",
        ]);
        Provider {
            state: Some(state),
            history: Some(history),
            reopen: u64::MAX,
            ..Provider::new(false)
        }
    }

    #[test]
    fn export_does_not_need_dashboard_fields() {
        let mut p = provider();
        p.export_only = true;
        p.state=Some(fixture(&[
            "CREATE TABLE threads(id, thread_source, updated_at_ms, archived DEFAULT 0, updated_at)",
            "CREATE TABLE thread_spawn_edges(parent_thread_id, child_thread_id)",
            "INSERT INTO threads(id,thread_source,updated_at_ms) VALUES ('root','user',950),('a','subagent',1000)",
            "INSERT INTO thread_spawn_edges VALUES ('root','a')",
        ]));
        p.read(2000).unwrap();
        assert_eq!(p.sessions_json(), "[]");
        assert_eq!(p.summaries().len(), 1);
        assert_eq!(p.summaries()[0].agents, 1);
    }

    #[test]
    fn summaries_follow_visible_agents_and_cache_deadlines() {
        let mut p = provider();
        p.read(2000).unwrap();
        let rows = p.summaries();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].id.as_str(), rows[0].status, rows[0].agents),
            ("other", "running", 0)
        );
        assert_eq!(
            (rows[1].id.as_str(), rows[1].status, rows[1].agents),
            ("root", "completed", 2)
        );
        for (offset, expected) in [(1000, 2), (1001, 1), (1010, 1), (1011, 0)] {
            p.read(QUIET_MS + offset).unwrap();
            assert_eq!(p.summaries()[1].agents, expected);
            assert_eq!(
                p.sessions_json().matches("\"isAgent\":true").count(),
                expected
            );
        }
        p.read(QUIET_MS + 1030).unwrap();
        assert_eq!(p.summaries()[0].status, "running");
        p.read(QUIET_MS + 1031).unwrap();
        assert_eq!(p.summaries()[0].status, "stale");
    }

    #[test]
    fn summaries_and_dashboard_share_failure_behavior() {
        let mut p = provider();
        p.read(2000).unwrap();
        p.history = None;
        p.read(2001).unwrap();
        assert!(p.warning().is_some());
        assert_eq!(p.summaries().len(), 2);
        assert!(p
            .summaries()
            .iter()
            .all(|s| s.status == "unknown" && s.agents == 0));
        let snapshot = p.sessions_json().to_owned();
        p.state = Some(fixture(&[]));
        p.versions = None;
        p.refresh(2002);
        assert!(p.warning().is_some());
        assert_eq!(p.sessions_json(), snapshot);
        assert_eq!(p.summaries().len(), 2);
        assert!(p
            .summaries()
            .iter()
            .all(|s| s.status == "unknown" && s.agents == 0));
    }
}
