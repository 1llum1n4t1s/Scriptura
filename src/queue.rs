//! 保守待ちの列: 別の保守がロックを持っていて待ちきれなかった（または待たずに返した）push を、リポジトリごとに
//! 1 行だけ状態 DB の `poll_queue` 表へ残し、ロックを取った次の hook が続けて処理できるようにする。
//!
//! - push の検出は upstream の reflog と処理済み位置の比較で行うので、push ごとに積まない。行は「このリポジトリに
//!   未処理の push があるかもしれない」という印で、新しい登録のたびに `generation` が増える。
//! - 行を処理するのは `maintenance` の hook（ロックを持つ側）。ここは表の読み書きだけを持ち、保守は呼ばない。
//! - `STATE_SCHEMA_VERSION` は上げない（表を `CREATE TABLE IF NOT EXISTS` で足すだけ）。表を作れなくても保守は止めない。
//! - 管理画面は [`load`]（読み取り専用。DB・表が無ければ作らず空）だけを使う。
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

pub const DDL: &str = "CREATE TABLE IF NOT EXISTS poll_queue (repo_root TEXT PRIMARY KEY, root TEXT NOT NULL, cwd TEXT NOT NULL, generation INTEGER NOT NULL, enqueued_at REAL NOT NULL, updated_at REAL NOT NULL, deadline_at REAL NOT NULL, waiter_pid INTEGER, waiter_started INTEGER, attempts INTEGER NOT NULL DEFAULT 0, last_message TEXT);";

/// 他のリポジトリの hook が処理してよい試行回数の上限（これ以上は、そのリポジトリ自身の hook だけが処理する）。
pub const MAX_ATTEMPTS: u32 = 3;
/// 更新がこの秒数より古い行は、列の処理のときに消す。
pub const STALE_SECS: f64 = 24.0 * 60.0 * 60.0;
/// 直近のメッセージの最大文字数。
pub const MESSAGE_LIMIT: usize = 500;

/// 列の 1 行。時刻は UNIX 秒。
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 正規化したリポジトリのパス（`push_snapshot` の `repo_root` と同じ）。
    pub repo_root: String,
    pub root: String,
    pub cwd: String,
    pub generation: i64,
    pub enqueued_at: f64,
    pub updated_at: f64,
    /// 最後に登録した hook の締め切り（のうち大きい方）。
    pub deadline_at: f64,
    /// 最後に登録した hook の PID と開始時刻の識別値（待っている hook がいるかの判定に使う）。
    pub waiter_pid: Option<u32>,
    pub waiter_started: Option<u64>,
    pub attempts: u32,
    pub last_message: Option<String>,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        repo_root: r.get(0)?,
        root: r.get(1)?,
        cwd: r.get(2)?,
        generation: r.get(3)?,
        enqueued_at: r.get(4)?,
        updated_at: r.get(5)?,
        deadline_at: r.get(6)?,
        waiter_pid: r
            .get::<_, Option<i64>>(7)?
            .and_then(|v| u32::try_from(v).ok()),
        waiter_started: r
            .get::<_, Option<i64>>(8)?
            .and_then(|v| u64::try_from(v).ok()),
        attempts: u32::try_from(r.get::<_, i64>(9)?).unwrap_or(u32::MAX),
        last_message: r.get(10)?,
    })
}

const COLUMNS: &str = "repo_root,root,cwd,generation,enqueued_at,updated_at,deadline_at,waiter_pid,waiter_started,attempts,last_message";

/// 登録する。行が無ければ作り、あれば上書きして `generation` を 1 増やす（`enqueued_at` と試行回数は保つ）。
/// 待つ登録（`waiter` あり）は、待っている hook と締め切りをその組へそろえて差し替える。待たない登録や識別値が
/// 取れないとき（`waiter` なし）は、既存の待っている hook と締め切りを保つ。登録後の `generation` を返す。
pub fn enqueue(
    db: &Connection,
    repo_key: &str,
    root: &str,
    cwd: &str,
    deadline_at: f64,
    waiter: Option<(u32, u64)>,
) -> Result<i64, String> {
    let now = crate::timing::now_secs();
    let (pid, started) = waiter.map_or((None, None), |(p, s)| (Some(i64::from(p)), Some(s as i64)));
    db.query_row(
        "INSERT INTO poll_queue (repo_root,root,cwd,generation,enqueued_at,updated_at,deadline_at,waiter_pid,waiter_started,attempts,last_message) VALUES (?1,?2,?3,1,?4,?4,?5,?6,?7,0,NULL) ON CONFLICT(repo_root) DO UPDATE SET root=excluded.root,cwd=excluded.cwd,generation=poll_queue.generation+1,updated_at=excluded.updated_at,deadline_at=CASE WHEN excluded.waiter_pid IS NULL THEN poll_queue.deadline_at ELSE excluded.deadline_at END,waiter_pid=CASE WHEN excluded.waiter_pid IS NULL THEN poll_queue.waiter_pid ELSE excluded.waiter_pid END,waiter_started=CASE WHEN excluded.waiter_pid IS NULL THEN poll_queue.waiter_started ELSE excluded.waiter_started END RETURNING generation",
        params![repo_key, root, cwd, now, deadline_at, pid, started],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// リポジトリの行の `generation`（無ければ None）。
pub fn generation(db: &Connection, repo_key: &str) -> Option<i64> {
    db.query_row(
        "SELECT generation FROM poll_queue WHERE repo_root=?1",
        [repo_key],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// `generation` が指定以下の行を消す（自分の保守が始まった時点までの登録は、その保守が処理した）。
pub fn remove_upto(db: &Connection, repo_key: &str, generation: i64) {
    let _ = db.execute(
        "DELETE FROM poll_queue WHERE repo_root=?1 AND generation<=?2",
        params![repo_key, generation],
    );
}

/// `generation` が指定と同じ行だけ消す（処理中に新しく登録されていれば残す）。
pub fn remove_exact(db: &Connection, repo_key: &str, generation: i64) {
    let _ = db.execute(
        "DELETE FROM poll_queue WHERE repo_root=?1 AND generation=?2",
        params![repo_key, generation],
    );
}

/// リポジトリの行を消す（run-now の成功）。
pub fn remove(db: &Connection, repo_key: &str) {
    let _ = db.execute("DELETE FROM poll_queue WHERE repo_root=?1", [repo_key]);
}

/// 登録の古い順（同じなら鍵の順）の全行。
pub fn list(db: &Connection) -> Vec<Entry> {
    let sql = format!("SELECT {COLUMNS} FROM poll_queue ORDER BY enqueued_at, repo_root");
    let Ok(mut stmt) = db.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map([], row)
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// 処理を始める印（試行回数を 1 増やす）。
pub fn begin_attempt(db: &Connection, repo_key: &str) {
    let _ = db.execute(
        "UPDATE poll_queue SET attempts=attempts+1 WHERE repo_root=?1",
        [repo_key],
    );
}

/// 直近のメッセージを残す（登録時刻・`updated_at` は変えない）。
pub fn note(db: &Connection, repo_key: &str, message: &str) {
    let text: String = message.chars().take(MESSAGE_LIMIT).collect();
    let _ = db.execute(
        "UPDATE poll_queue SET last_message=?2 WHERE repo_root=?1",
        params![repo_key, text],
    );
}

/// 更新が `STALE_SECS` より古い行を消す。
pub fn purge_stale(db: &Connection, now: f64) {
    let _ = db.execute(
        "DELETE FROM poll_queue WHERE updated_at<?1",
        [now - STALE_SECS],
    );
}

/// 管理画面用: 全行を読み取り専用で返す。状態 DB・表が無ければ作らずに空を返す。
pub fn load() -> Vec<Entry> {
    let path = crate::maintenance::state_db_path();
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(db) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    list(&db)
}
