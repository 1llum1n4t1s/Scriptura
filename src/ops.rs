// 利用者の操作（監視範囲の編集・設定の編集・履歴の復元・run-now・文書の閲覧）の本体。
//
// CLI（src/cli.rs）と管理画面（src/ui/）が同じ処理を通るよう、cli.rs から取り出した。
// cli.rs は引数の解析と出力（JSON・人が読む形式）だけを持つ薄い層、画面はフォームの解析と表示だけを持つ。
//
// 設計上の要点:
// - 設定の書き込みはすべて `config::update_in`（設定ロック・版の照合・変更履歴・アトミック保存）を通す。
//   CLI は期待する版を省略（None）し、画面は表示時の版を必ず渡す。
// - 拒否される経路（絶対パスでない・存在しないフォルダー・壊れた設定）は、設定ロックを取る前に返す。
//   拒否しただけで状態フォルダーにロックや履歴を作らないため。ロック内でも同じ判定をやり直す
//   （ロック前の確認と保存の間に他で変更されうるため）。
// - `update_in` に渡す変更関数は純粋・短時間にする（Git・poll ロックを使わない）。監視の範囲が広がる操作
//   （フォルダーの追加・除外の解除・ブランチの追加）は、保存の前に poll ロックの下で
//   `maintenance::record_watch_expanded` を呼ぶ。ロックの順序は常に「poll → 設定」の一方向になり、
//   設定ロックを持ったまま poll ロックを待つことはない。範囲が狭まる操作は記録しない。
use std::path::{Path, PathBuf};

use crate::{
    config::{
        self, Config, Document, HistoryEntry, Loaded, Revision, SkipReason, Store, UpdateError,
        Updated, Watch, normalize_root,
    },
    kinds, maintenance, timing,
};

type OpResult<T> = Result<T, UpdateError>;

// ---------------------------------------------------------------------------
// 共通の補助
// ---------------------------------------------------------------------------

fn windows() -> bool {
    cfg!(windows)
}

/// 指定パスを含む Git リポジトリのルート（正規化済み）。Git リポジトリでなければエラー。
pub fn git_root(raw: &str) -> Result<PathBuf, String> {
    maintenance::resolve_repo_root(raw).ok_or_else(|| crate::t!("ops.not_git", path = raw))
}

/// ロックを取らずに現在の設定を読む（拒否経路の事前確認用）。壊れていれば `Broken`。
fn peek(store: &Store, expected: Option<&Revision>) -> OpResult<Option<Config>> {
    let snapshot = config::read_at(&store.config_file);
    if let Some(expected) = expected
        && *expected != snapshot.revision
    {
        return Err(UpdateError::Conflict {
            expected: expected.clone(),
            actual: snapshot.revision,
        });
    }
    match snapshot.loaded {
        Loaded::Ok(c) => Ok(Some(c)),
        Loaded::Missing => Ok(None),
        Loaded::Invalid(reason) => Err(UpdateError::Broken {
            path: store.config_file.clone(),
            reason,
        }),
    }
}

// ---------------------------------------------------------------------------
// 監視の範囲（[watch]）の編集
// ---------------------------------------------------------------------------

/// 監視の範囲の編集の結果。
#[derive(Clone, Debug, PartialEq)]
pub struct WatchChanged {
    /// 範囲が変わったか（同じ内容なら保存も履歴の退避もしない）。
    pub changed: bool,
    pub revision: Revision,
    /// 編集後の範囲。
    pub watch: Watch,
    /// この保存で旧形式（schema 1〜3）から schema 4 へ変換し、登録・方針を捨てたときの要約。
    /// 利用者へ 1 回だけ知らせるために CLI が使う（変換が済んだ後の保存では None）。
    pub legacy: Option<config::LegacyNotice>,
}

/// 設定へ保存するフォルダーの表記。絶対パスだけを受け付け、実在すれば正規化（シンボリックリンク・`..` の解決。
/// Windows の `\\?\` は除く）したパス、実在しなければ末尾の区切りを除いたそのパスを返す。
pub fn watch_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if !Path::new(trimmed).is_absolute() {
        return Err(crate::t!(
            "config.watch_not_absolute",
            field = "watch",
            value = trimmed
        ));
    }
    Ok(match std::fs::canonicalize(trimmed) {
        Ok(real) => maintenance::path_string(&real),
        Err(_) => {
            let mut text = trimmed.to_string();
            while text.len() > 1 && text.ends_with(['/', '\\']) {
                text.pop();
            }
            text
        }
    })
}

/// 一覧の中の、`raw` と同じ場所の項目を照合するための鍵（入力そのものと正規化後のどちらにも一致させる）。
fn match_keys(raw: &str) -> Vec<String> {
    let mut keys = vec![normalize_root(raw, windows())];
    if let Ok(path) = watch_path(raw) {
        keys.push(normalize_root(&path, windows()));
    }
    keys
}

fn contains_path(list: &[String], path: &str) -> bool {
    let key = normalize_root(path, windows());
    list.iter().any(|p| normalize_root(p, windows()) == key)
}

/// 監視の範囲が広がるか（`before` では対象外だったものが `after` で対象になりうるか）。
/// フォルダーの追加・除外の解除・ブランチの追加が当たる。広がる保存の前には記録が要る。
pub fn watch_expands(before: &Watch, after: &Watch) -> bool {
    after.folders.iter().any(|p| !contains_path(&before.folders, p))
        || before.exclude.iter().any(|p| !contains_path(&after.exclude, p))
        || {
            let known = before.effective_branches();
            after
                .effective_branches()
                .iter()
                .any(|b| !known.contains(b))
        }
}

/// 範囲が広がる保存の前に行う記録。poll ロックを取り（実行中なら拒否）、ロックを持ったまま返す。
fn record_expansion(before: &Watch, after: &Watch) -> OpResult<rusqlite::Connection> {
    let failed = |e: &dyn std::fmt::Display| {
        UpdateError::Io(crate::t!("ops.watch_record_failed", error = e))
    };
    let lock = maintenance::acquire_poll_lock()
        .map_err(|e| failed(&e))?
        .ok_or_else(|| UpdateError::Rejected(crate::t!("maint.busy").to_string()))?;
    maintenance::record_watch_expanded(before, after).map_err(|e| failed(&e))?;
    Ok(lock)
}

/// `[watch]` を `change` で書き換えて保存する共通処理。順序: 事前確認（ロックなし）→ 範囲が広がるなら記録 →
/// 設定ロック内で同じ変更を適用して保存。設定ファイルが無く変化もないときは何も作らない。
fn edit_watch(
    store: &Store,
    expected: Option<&Revision>,
    change: impl Fn(&mut Watch) -> Result<(), String>,
) -> OpResult<WatchChanged> {
    let current = peek(store, expected)?;
    let before = current
        .as_ref()
        .map_or_else(Watch::default, |c| c.watch.clone());
    let mut trial = before.clone();
    change(&mut trial).map_err(UpdateError::Rejected)?;
    if current.is_none() && trial == before {
        return Ok(WatchChanged {
            changed: false,
            revision: Revision::missing(),
            watch: before,
            legacy: None,
        });
    }
    let expands = watch_expands(&before, &trial);
    let _poll = if expands {
        Some(record_expansion(&before, &trial)?)
    } else {
        None
    };
    let updated = config::update_in(store, expected, |c, _| {
        let was = c.watch.clone();
        change(&mut c.watch)?;
        if !expands && watch_expands(&was, &c.watch) {
            return Err(crate::t!("ops.watch_changed").to_string());
        }
        Ok(was != c.watch)
    })?;
    Ok(WatchChanged {
        changed: updated.value,
        revision: updated.revision,
        watch: updated.config.watch,
        legacy: updated.legacy.filter(|l| updated.saved && l.changed_behavior()),
    })
}

/// 監視するフォルダーを足す。実在するフォルダー（絶対パス）だけを受け付ける。登録済みなら変更なし。
pub fn watch_add(
    store: &Store,
    path: &str,
    expected: Option<&Revision>,
) -> OpResult<WatchChanged> {
    let stored = watch_path(path).map_err(UpdateError::Rejected)?;
    if !Path::new(&stored).is_dir() {
        return Err(UpdateError::Rejected(crate::t!(
            "ops.watch_missing_folder",
            path = stored
        )));
    }
    edit_watch(store, expected, |w| {
        if !contains_path(&w.folders, &stored) {
            w.folders.push(stored.clone());
        }
        Ok(())
    })
}

/// 監視するフォルダーを外す（入力と同じ場所の項目をすべて外す。無ければ変更なし）。
pub fn watch_remove(
    store: &Store,
    path: &str,
    expected: Option<&Revision>,
) -> OpResult<WatchChanged> {
    let keys = match_keys(path.trim());
    edit_watch(store, expected, |w| {
        w.folders
            .retain(|p| !keys.contains(&normalize_root(p, windows())));
        Ok(())
    })
}

/// 対象外のフォルダーを足す（`excluded = true`）・外す（false）。一時停止・再開の代わり。
/// 実在しなくてもよい（絶対パスであること）。足すのは範囲が狭まる操作、外すのは広がる操作。
pub fn set_excluded(
    store: &Store,
    path: &str,
    excluded: bool,
    expected: Option<&Revision>,
) -> OpResult<WatchChanged> {
    let stored = watch_path(path).map_err(UpdateError::Rejected)?;
    let keys = match_keys(path.trim());
    edit_watch(store, expected, |w| {
        if excluded {
            if !contains_path(&w.exclude, &stored) {
                w.exclude.push(stored.clone());
            }
        } else {
            w.exclude
                .retain(|p| !keys.contains(&normalize_root(p, windows())));
        }
        Ok(())
    })
}

/// `root` 自身の除外項目を外しても `root` を対象外にしたままの、親フォルダーの除外項目（自身と親の両方で
/// 除外されている場合を含む）。親の除外のパスは正規化後の表記で返す。`resume` はこのときの再開を断る。
pub fn excluded_by_parent(watch: &Watch, root: &str) -> Option<String> {
    let keys = match_keys(root.trim());
    let mut rest = watch.clone();
    rest.exclude
        .retain(|p| !keys.contains(&normalize_root(p, windows())));
    let canonical = rest.canonicalized();
    canonical
        .exclude
        .into_iter()
        .find(|base| {
            let base_key = normalize_root(base, windows());
            keys.iter()
                .any(|key| *key != base_key && config::is_within(key, &base_key))
        })
}

/// `pause` の対（リポジトリのルートの除外を外す）。`root` 自身の除外項目を外した後も、親フォルダーの除外の
/// 配下に残るときは、外しても対象外のままなので、その親の除外のパスを示して断る（設定は書かない）。
pub fn resume(store: &Store, root: &str, expected: Option<&Revision>) -> OpResult<WatchChanged> {
    if let Some(config) = peek(store, expected)? {
        // 自身の項目を外した後の範囲で、親の除外が残るかを見る（自身と親の両方で除外されている場合を含む）。
        if let Some(parent) = excluded_by_parent(&config.watch, root) {
            return Err(UpdateError::Rejected(crate::t!(
                "ops.resume_parent_excluded",
                path = parent
            )));
        }
    }
    set_excluded(store, root, false, expected)
}

/// 対象ブランチを置き換える。空なら既定（main・master）へ戻す。重複と前後の空白は除く。
pub fn set_branches(
    store: &Store,
    branches: Vec<String>,
    expected: Option<&Revision>,
) -> OpResult<WatchChanged> {
    let mut list: Vec<String> = Vec::new();
    for branch in branches.iter().map(|b| b.trim().to_string()) {
        if !list.contains(&branch) {
            list.push(branch);
        }
    }
    edit_watch(store, expected, |w| {
        w.branches = list.clone();
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Web サイトの指定（`[kinds.changelog.changelog] sites`）
// ---------------------------------------------------------------------------

/// 指定・解除の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteChanged {
    /// 一覧が変わったか（同じ内容なら保存も履歴の退避もしない）。
    pub changed: bool,
    pub revision: Revision,
}

/// `sites` へ保存・照合する表記。指定（`site = true`）は実在する Git リポジトリ内のパスだけを受け付けて
/// そのルートを返し、解除は消えたフォルダーも外せるよう `watch_path` の表記を返す。
pub fn site_path(raw: &str, site: bool) -> Result<String, String> {
    let path = watch_path(raw)?;
    if site {
        git_root(&path).map(|root| maintenance::path_string(&root))
    } else {
        Ok(path)
    }
}

/// `config` の `sites` へ `stored`（`site_path` の結果）を足す・外す（純粋な設定の変更。管理画面の
/// 確認の試行にも使う）。手書きの別表記も同じ場所として扱う。外すものが無ければ何も作らない。
pub fn apply_site(config: &mut Config, stored: &str, site: bool) {
    let keys = match_keys(stored);
    let same = |item: &String| match_keys(item).iter().any(|k| keys.contains(k));
    let id = Document::Changelog.id();
    if site {
        let list = &mut config
            .kinds
            .entry(id.to_string())
            .or_default()
            .changelog
            .get_or_insert_default()
            .sites;
        if !list.iter().any(same) {
            list.push(stored.to_string());
        }
    } else if let Some(c) = config.kinds.get_mut(id).and_then(|k| k.changelog.as_mut()) {
        c.sites.retain(|item| !same(item));
    }
}

/// CHANGELOG が削除対象になる指定（対象の文書に CHANGELOG があり `skip_sites` が ON のときの `sites`）。
fn site_removals(config: &Config) -> Vec<String> {
    if !config.defaults.documents.contains(&Document::Changelog) {
        return Vec::new();
    }
    config
        .kinds
        .get(Document::Changelog.id())
        .and_then(|k| k.changelog.as_ref())
        .filter(|c| c.skip_sites.unwrap_or(true))
        .map_or_else(Vec::new, |c| c.sites.clone())
}

/// `before` から `after` への変更で、新たに CHANGELOG の削除対象になるサイト。空でなければ管理画面は
/// 二段階確認する（指定・`skip_sites` を ON に戻す・CHANGELOG を対象へ戻す・履歴の復元）。
/// 監視の範囲は見ない（範囲が広がる操作は `watch_expands` で別に確認する）。
pub fn added_site_removals(before: &Config, after: &Config) -> Vec<String> {
    let known: Vec<String> = site_removals(before)
        .iter()
        .flat_map(|p| match_keys(p))
        .collect();
    site_removals(after)
        .into_iter()
        .filter(|p| !match_keys(p).iter().any(|k| known.contains(k)))
        .collect()
}

/// リポジトリを Web サイトに指定する（`site = true`）・解除する。監視の範囲は変わらないので記録は要らない。
pub fn set_site(
    store: &Store,
    path: &str,
    site: bool,
    expected: Option<&Revision>,
) -> OpResult<SiteChanged> {
    let stored = site_path(path, site).map_err(UpdateError::Rejected)?;
    // 事前確認（ロックなし）。
    let current = peek(store, expected)?;
    let before = current.clone().unwrap_or_default();
    let mut trial = before.clone();
    apply_site(&mut trial, &stored, site);
    if current.is_none() && trial == before {
        return Ok(SiteChanged {
            changed: false,
            revision: Revision::missing(),
        });
    }
    trial.validate().map_err(UpdateError::Invalid)?;
    let updated = edit(store, expected, |c| {
        let was = c.clone();
        apply_site(c, &stored, site);
        Ok(was != *c)
    })?;
    Ok(SiteChanged {
        changed: updated.value,
        revision: updated.revision,
    })
}

// ---------------------------------------------------------------------------
// 汎用の編集（worker 設定・種類の設定・defaults など。管理画面が使う）
// ---------------------------------------------------------------------------

/// 設定を任意に変更する。`f` は純粋・短時間にすること（設定ロックを持ったまま呼ぶ）。
/// 壊れた設定は書き換えない（`Broken`）。変更後に検証が通らなければ何も書かない（`Invalid`）。
pub fn edit<T>(
    store: &Store,
    expected: Option<&Revision>,
    f: impl FnOnce(&mut Config) -> Result<T, String>,
) -> OpResult<Updated<T>> {
    config::update_in(store, expected, |c, _| f(c))
}

/// 種類の設定（`[kinds.<id>]`）を置き換える。None は定義を消す（対象に挙げたカスタム種類の定義を
/// 消すと検証に通らず何も書かない）。
pub fn set_kind(
    store: &Store,
    id: &str,
    settings: Option<config::KindSettings>,
    expected: Option<&Revision>,
) -> OpResult<Updated<()>> {
    if !config::is_valid_kind_id(id) {
        return Err(UpdateError::Rejected(crate::t!(
            "ops.invalid_kind_id",
            id = id
        )));
    }
    edit(store, expected, |c| {
        match settings {
            Some(s) => {
                c.kinds.insert(id.to_string(), s);
            }
            None => {
                c.kinds.remove(id);
            }
        }
        Ok(())
    })
}

/// worker 設定を置き換える。
pub fn set_worker(
    store: &Store,
    worker: config::Worker,
    expected: Option<&Revision>,
) -> OpResult<Updated<()>> {
    edit(store, expected, |c| {
        c.worker = worker;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 変更履歴
// ---------------------------------------------------------------------------

/// 変更履歴の一覧（新しい順）。
pub fn history(store: &Store) -> OpResult<Vec<HistoryEntry>> {
    config::history_in(store)
        .map_err(|e| UpdateError::Io(crate::t!("ops.history_unreadable", error = e)))
}

/// 変更履歴 1 件の生のバイト列と解釈結果。
pub fn read_history(store: &Store, id: &str) -> OpResult<(Vec<u8>, Loaded)> {
    config::history_read_in(store, id).map_err(UpdateError::Rejected)
}

/// 変更履歴の版へ戻す。履歴を読み、検証に通るものだけを `update_in(expected)` で保存する。
/// 復元前の内容も履歴に退避されるので、復元自体も取り消せる。
/// 書き込むのは解釈した設定を整形し直した内容（意味は同じ。コメントや書式は戻らない）。
///
/// 監視の範囲が広がる復元（解除済みのフォルダーが戻る・除外が外れる・ブランチが増える）は、保存の前に
/// poll ロックの下で `maintenance::record_watch_expanded(before, after)`（`before` は復元前の範囲）を
/// 記録する（範囲外だった間の push を、範囲に戻った後の最初の hook で処理しないため。フォルダーの追加と
/// 同じ理由）。保守の実行中は poll ロックを待たずに断る（`maint.busy`）。ロック内で範囲が広がると
/// 分かったのに記録していなければ（間に設定が変わった）、何も書かずに拒否する。
pub fn restore(store: &Store, id: &str, expected: Option<&Revision>) -> OpResult<Updated<()>> {
    let (_, loaded) = read_history(store, id)?;
    let restored = match loaded {
        Loaded::Ok(c) => c,
        Loaded::Invalid(reason) => {
            return Err(UpdateError::Invalid(crate::t!(
                "ops.restore_unreadable",
                id = id,
                reason = reason.lines().next().unwrap_or("").trim()
            )));
        }
        Loaded::Missing => {
            return Err(UpdateError::Rejected(crate::t!(
                "config.history_not_found",
                id = id
            )));
        }
    };
    // 事前確認（ロックなし）: 範囲が広がるなら記録する。
    let current = peek(store, expected)?.unwrap_or_default();
    let expands = watch_expands(&current.watch, &restored.watch);
    let _poll = if expands {
        Some(record_expansion(&current.watch, &restored.watch)?)
    } else {
        None
    };
    edit(store, expected, |c| {
        // ロック内で同じ判定をやり直す（事前確認と保存の間に設定が変わりうるため）。
        if !expands && watch_expands(&c.watch, &restored.watch) {
            return Err(crate::t!("ops.watch_changed").to_string());
        }
        *c = restored;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// run-now
// ---------------------------------------------------------------------------

/// 判定で見送ったときの利用者向けの説明。
pub fn skip_message(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::NotWatched => crate::t!("ops.skip_not_watched"),
        SkipReason::Excluded => crate::t!("ops.skip_excluded"),
        SkipReason::BranchNotAllowed => crate::t!("ops.skip_branch"),
    }
}

/// run-now の結果。propose（更新案）を廃止したので、実行できたときは常に push まで済ませた `Completed`。
#[derive(Clone, Debug, PartialEq)]
pub enum RunNow {
    /// 保守を実行した（変更があれば commit と push 済み）。
    Completed,
}

/// 処理済み位置に関わらず、現在の upstream の状態を保守する。設定は書き換えない。
/// Err は利用者に見せる説明（見送り・失敗・実行中）。
pub fn run_now(store: &Store, root: &Path) -> Result<RunNow, String> {
    run_now_for(store, root, None)
}

/// `run-now --documents` の絞り込み。指定した種類だけを処理するオプションを作る。
/// 拒否するもの: 設定に定義が無いカスタム種類、対象の文書（`defaults.documents`）にない種類
/// （有効にしていない種類を run-now で勝手に動かさない）、Web サイトの指定があるリポジトリの CHANGELOG。
/// worker を起動する前に判定する。
fn narrow_to_documents(
    config: &Config,
    decision: &config::Decision,
    options: maintenance::MaintenanceOptions,
    wanted: &[Document],
) -> Result<maintenance::MaintenanceOptions, String> {
    if decision.changelog_site && wanted.contains(&Document::Changelog) {
        return Err(crate::t!("ops.kind_site").into());
    }
    let decision_documents = &decision.documents;
    for doc in wanted {
        if matches!(doc, Document::Custom(id) if !config.kinds.contains_key(id.as_str())) {
            return Err(crate::t!("ops.kind_undefined", name = doc.name()));
        }
        if !decision_documents.contains(doc) {
            let enabled: Vec<&str> = decision_documents.iter().map(Document::name).collect();
            return Err(crate::t!(
                "ops.kind_not_enabled",
                name = doc.name(),
                enabled = if enabled.is_empty() {
                    crate::t!("cli.none").to_string()
                } else {
                    enabled.join(", ")
                }
            ));
        }
    }
    let selected: Vec<kinds::ResolvedKind> = options
        .resolved_kinds()
        .into_iter()
        .filter(|k| wanted.contains(&k.document))
        .collect();
    if selected.is_empty() {
        return Err(crate::t!("ops.kind_unresolved").into());
    }
    Ok(timing::narrow_options(&options, &selected))
}

/// `run_now` の本体。`documents` が Some なら、その種類だけを処理する（`run-now --documents`）。
pub fn run_now_for(
    store: &Store,
    root: &Path,
    documents: Option<&[Document]>,
) -> Result<RunNow, String> {
    run_now_reported(store, root, documents).map(|(result, _)| result)
}

/// 止まった publication の記録を見せる／`apply` なら記録だけを消す（`recover`）。設定は読まない・書かない。
pub fn recover(root: &Path, apply: bool) -> Result<maintenance::RecoverReport, String> {
    if crate::app_update::update_applying() {
        return Err(crate::t!("ops.recover_update_applying").into());
    }
    maintenance::recover_publication(root, apply)
}

/// `run_now_for` と同じ処理で、成功した保守の通知（上限を超えたまま commit した警告・出力を破棄した旨）も返す。
pub fn run_now_reported(
    store: &Store,
    root: &Path,
    documents: Option<&[Document]>,
) -> Result<(RunNow, Vec<String>), String> {
    if crate::app_update::update_applying() {
        return Err(crate::t!("ops.update_applying").into());
    }
    let config = match config::load_from(&store.config_file) {
        Loaded::Ok(c) => c,
        Loaded::Missing => {
            return Err(crate::t!("ops.run_no_config").into());
        }
        Loaded::Invalid(reason) => {
            return Err(crate::t!(
                "ops.run_config_invalid",
                path = store.config_file.display(),
                reason = reason.lines().next().unwrap_or("").trim()
            ));
        }
    };
    // サブモジュールは hook と同じ判定で断る（監視の対象外）。
    if maintenance::is_submodule(root) {
        return Err(crate::t!("ops.skip_submodule").into());
    }
    let (branch, _urls) = maintenance::push_target(root).ok_or(crate::t!("ops.run_no_upstream"))?;
    let decision = config::resolve(&config.with_canonical_watch(), root, &branch);
    if let Some(reason) = decision.skip_reason {
        return Err(skip_message(reason).into());
    }
    let mut options = maintenance::MaintenanceOptions::from(&decision);
    if let Some(wanted) = documents {
        options = narrow_to_documents(&config, &decision, options, wanted)?;
    }
    let report = maintenance::run_now_reported(root, options)?;
    match report.message {
        // Some は失敗や実行中の通知（成功時は None）。
        Some(message) => Err(message),
        None => Ok((RunNow::Completed, report.notes)),
    }
}

// ---------------------------------------------------------------------------
// 文書の種類の閲覧（docs list / docs show。管理画面も同じ構造を使う）
// ---------------------------------------------------------------------------

/// 対象ファイル 1 件の現状。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KindFileView {
    /// リポジトリルート相対（`/` 区切り）。
    pub path: String,
    pub exists: bool,
    /// 存在するときの文字数・バイト数（大きすぎるファイルの文字数は None）。
    pub chars: Option<u64>,
    pub bytes: Option<u64>,
}

/// テンプレートの状態。`Error` には読めない理由（1 行）を入れる。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateState {
    /// 使わない（`none`。CHANGELOG 以外の `builtin` も実体が無いのでこれ）。
    None,
    /// 組み込みテンプレート（CHANGELOG の新規作成）。
    Builtin,
    /// 設定フォルダーの `templates/` のファイルを検査して読めた。
    Ok { bytes: u64 },
    /// 読めない（保守はこの理由で見送られる）。
    Error(String),
}

/// 1 種類の解決済み設定と、そのリポジトリでの現状。
#[derive(Clone, Debug, PartialEq)]
pub struct KindView {
    pub kind: kinds::ResolvedKind,
    /// 監視の対象で、対象の文書（`defaults.documents`）に含まれているか（`site` なら false）。
    pub enabled: bool,
    /// CHANGELOG だけ: このリポジトリは Web サイトの指定で、作らず追跡済みなら削除する。
    pub site: bool,
    pub files: Vec<KindFileView>,
    /// 設定上のテンプレート指定（`builtin` / `none` / `templates/<名前>.md`）。
    pub template_spec: String,
    pub template: TemplateState,
    pub last_done: Option<timing::KindRun>,
}

/// `docs list` の結果。
#[derive(Clone, Debug, PartialEq)]
pub struct DocsOverview {
    /// 設定ファイルがあるか（無いときは組み込み既定だけを示す）。
    pub config_present: bool,
    /// 監視フォルダーの配下にあり、除外されていないか（ブランチは問わない）。
    pub watched: bool,
    pub kinds: Vec<KindView>,
}

/// 状態の読み取り用に大きすぎるファイルの文字数は数えない上限。
const COUNT_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

fn file_view(root: &Path, rel: &str) -> KindFileView {
    let path = root.join(rel);
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {
            let chars = (meta.len() <= COUNT_LIMIT_BYTES)
                .then(|| std::fs::read(&path).ok())
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).chars().count() as u64);
            KindFileView {
                path: rel.to_string(),
                exists: true,
                chars,
                bytes: Some(meta.len()),
            }
        }
        _ => KindFileView {
            path: rel.to_string(),
            exists: false,
            chars: None,
            bytes: None,
        },
    }
}

fn template_view(
    store: &Store,
    root: &Path,
    kind: &kinds::ResolvedKind,
) -> (String, TemplateState) {
    match &kind.template {
        kinds::TemplateSpec::None => ("none".into(), TemplateState::None),
        kinds::TemplateSpec::Builtin => (
            "builtin".into(),
            if kind.document == Document::Changelog {
                TemplateState::Builtin
            } else {
                TemplateState::None
            },
        ),
        kinds::TemplateSpec::File(spec) => {
            let dir = store
                .config_file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            // 保守の実行時と同じ検査（16 KiB・リンク・templates 外・リポジトリ内・`<<<` など）を通す。
            let state = match kinds::load_templates(std::slice::from_ref(kind), &dir, root) {
                Ok(loaded) => TemplateState::Ok {
                    bytes: loaded.first().map_or(0, |t| t.body.len() as u64),
                },
                Err(message) => TemplateState::Error(crate::cli::one_line(&message)),
            };
            (spec.clone(), state)
        }
    }
}

/// そのリポジトリで解決された文書の種類の一覧（組み込み 4 種 → 定義済みカスタムの順）を作る。
/// 読み取り専用（設定・状態 DB・リポジトリのどれも書き換えない）。設定が壊れていれば Err。
/// 設定が無いときは組み込みの既定だけを返す（`config_present = false`）。
pub fn docs_overview(store: &Store, root: &Path) -> Result<DocsOverview, String> {
    let (config, config_present) = match config::load_from(&store.config_file) {
        Loaded::Ok(c) => (c, true),
        Loaded::Missing => (Config::default(), false),
        Loaded::Invalid(reason) => {
            return Err(crate::t!(
                "ops.config_invalid",
                path = store.config_file.display(),
                reason = reason.lines().next().unwrap_or("").trim()
            ));
        }
    };
    // ブランチは問わない（フォルダーの配下かどうかだけを見るので、実効ブランチの先頭を渡す）。
    let branch = config
        .watch
        .effective_branches()
        .into_iter()
        .next()
        .unwrap_or_default();
    let decision = config::resolve(&config.with_canonical_watch(), root, &branch);
    let watched = !matches!(
        decision.skip_reason,
        Some(SkipReason::NotWatched | SkipReason::Excluded)
    );
    let enabled_docs: &[Document] = if watched {
        &config.defaults.documents
    } else {
        &[]
    };
    let mut runs = timing::read_kind_runs(root);
    // 表示順: 組み込み 4 種、続いて定義済みのカスタム（id 順）。
    let mut documents: Vec<Document> = Document::BUILTIN.to_vec();
    documents.extend(
        config
            .kinds
            .keys()
            .filter(|id| !kinds::is_builtin_id(id))
            .map(|id| Document::Custom(id.clone())),
    );
    let kinds = documents
        .iter()
        .filter_map(|d| kinds::resolve_kind(&config, d))
        .map(|kind| {
            let (template_spec, template) = template_view(store, root, &kind);
            let site = decision.changelog_site && kind.document == Document::Changelog;
            KindView {
                enabled: !site && enabled_docs.contains(&kind.document),
                site,
                files: kinds::default_paths(&kind)
                    .iter()
                    .map(|p| file_view(root, p))
                    .collect(),
                template_spec,
                template,
                last_done: runs.remove(kind.id()),
                kind,
            }
        })
        .collect();
    Ok(DocsOverview {
        config_present,
        watched,
        kinds,
    })
}
