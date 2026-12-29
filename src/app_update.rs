//! Setup（Velopack）導入版の更新・登録の処理。
//!
//! # 目的
//! AI 初心者がコマンドを打たずに、Setup で導入し、常に最新版で使えるようにする。共通仕様は
//! `D:\Dev\APP-DISTRIBUTION.md`（単一常駐型と多プロセス型）。参考実装は Remnifold の
//! `native/src/app_update.rs`（同じ Velopack の版・同じ方式）。
//!
//! # 多プロセス型としての設計
//! Scriptura の `hook` は Claude Code の hook（git push 直後・セッション開始時）で起動し、worker（`claude -p`）の終了まで同期で待つ
//! （async・timeout 1800 秒）。`ui` も最長 60 分動き、複数のセッションが並行する。Velopack の適用
//! （Windows の `Update.exe apply`）は導入先から動く自分以外の全プロセスを強制終了するため、日中に適用すると
//! 保守中の hook（git 操作の途中のこともある）を殺してしまう。そこで次のように分ける。
//! - 起動時の自動適用は全サブコマンドで切る（[`startup`]）。
//! - 確認と取得は、`hook` の本処理の後に同期で 1 回だけ行う（[`after_hook`]）。取得だけで適用しない。
//!   スレッドにしないのは、hook のプロセスが終わるとスレッドも途中で消えるため。
//! - 適用は、ログオン時の `update-apply`（[`update_apply`]）と、利用者が管理画面の「更新をインストール」を押したとき
//!   （[`panel_install`]）だけ。どちらも [`apply_pending`] で、導入先に他のプロセスが無いことを確かめ、署名者を検証してから
//!   適用する（`update-apply` は、ログオン時の常駐が ON のときだけ、入れ替えの後に更新器が新しい版の常駐を
//!   起動する（[`resident_restart_args`]）。OFF なら再起動しない。管理画面は応答の後に終了し、常駐なら更新器が新しい版を起動する）。
//! - Claude Code への登録（settings.json の hook）とログオン時の適用の登録は、全 OS で
//!   [`registration`] が状態ファイル（`setup-registration.json`）とあわせて行う。Windows では Velopack の
//!   フック（install / updated / uninstall）からも呼び、いずれも必ず終了コード 0 で終える。macOS・Linux には
//!   フックもアンインストーラーも無いため、引数なしの起動とログオン時の `update-apply` で登録し、解除は利用者が
//!   `uninstall-setup --apply` で行う（[`uninstall_setup`]）。
//! - Remnifold と違い、Scriptura には MCP も CLI 呼び出しも無い。登録は `connect` が
//!   settings.json を直接編集するだけなので、CLI の時間制限の仕組みは持たない。
//!
//! # packId
//! 本番の packId は `ScripturaApp`。`Scriptura` は使えない（`%LOCALAPPDATA%\Scriptura` が config.toml と状態の置き場で、
//! Velopack の導入先 `%LOCALAPPDATA%\<packId>` と衝突し、アンインストールで消えるため）。実際の処理は manifest の
//! id（[`SetupContext::app_id`]）を使い、定数としては持たない（E2E のテスト用 packId でも本番名の Run 値などを書かないため）。
//!
//! # 保存先
//! 設定（`auto_update`）と確認・失敗時刻は、状態フォルダー（`paths::state_dir()`）の `app-update.json` に置く。
//! Velopack の導入先（`current\`）は更新で入れ替わるため使わない。プロセス間の排他は同じ場所の
//! `app-update.lock` を try-lock して行う。
//!
//! # 管理外のビルド
//! 開発ビルド・プラグイン同梱の実行ファイル・従来の単独 `install` 版は Velopack の管理下ではない。
//! その場合このモジュールの公開関数は、状態フォルダーの読み書きやログの出力より前に何もせず戻る
//! （`SCRIPTURA_DB` だけで隔離したテストで、実際の状態フォルダーに触れないため）。
//!
//! # フィード
//! 更新元の生成は [`update_source`] の 1 か所に閉じる。どの更新元も [`source::GuardedSource`] で包み、
//! フィードの項目の制限・取得直後の署名者の検証・通信の時間制限を足す。
use crate::{connect, paths};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use velopack::{
    ApplyWaitMode, UpdateCheck, UpdateManager, VelopackApp,
    locator::{self, LocationContext, VelopackLocator},
    sources::UpdateSource,
};

mod logon;
pub(crate) mod processes;
// 登録の要否の判定と状態の読み書き（全 OS 共通）。
mod registration;
// 更新元を包む検査と時間制限。
mod source;
mod trust;

/// 本番の更新元（バケット直下）。`releases.<channel>.json` と `*-full.nupkg` をここから配信する。
const FEED_URL: &str = "https://scriptura-updates.kagayoi.com";
/// 設定・確認時刻を保存するファイル名（状態フォルダー直下）。
const SETTINGS_FILE: &str = "app-update.json";
/// プロセス間の排他に使うファイル名（状態フォルダー直下）。
const LOCK_FILE: &str = "app-update.lock";
/// 診断用の小さなログ（hook やログオン時の起動はコンソールを持たないため、結果はこのファイルで確かめる）。
const LOG_FILE: &str = "app-update.log";
/// ログがこの大きさを超えたら作り直す。
const LOG_LIMIT: u64 = 64 * 1024;
/// 更新の適用中を示す印のファイル名（状態フォルダー直下）。
const APPLYING_FILE: &str = "app-update-applying.json";
/// 印が有効な時間（秒）。更新器の待機（60 秒）と適用の所要より十分長く、残った印で保守が止まり続けない長さ。
const APPLYING_TTL_SECS: u64 = 600;
/// 印として読むファイルの最大バイト数。
const APPLYING_MAX_BYTES: u64 = 4096;
/// 前回の確認（成功・失敗のどちらも）からこの時間が過ぎるまでは、ネットワークへ出ない。
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// 設定ファイルのキー名（`parse_settings` と書き込みで共有する）。
const AUTO_UPDATE_KEY: &str = "auto_update";
const LAST_CHECKED_KEY: &str = "last_checked_at";
const LAST_FAILED_KEY: &str = "last_failed_at";
/// ログオン時に管理画面を常駐させるかのキー。未設定は true（既定 ON）。
const TRAY_AUTOSTART_KEY: &str = "tray_autostart";

// ───────────────────────── 共通の小さな補助 ─────────────────────────

/// ログオン時の起動に引き継ぐ `SCRIPTURA_HOME`（絶対パスのときだけ。paths の解決規則と同じ）。
pub(crate) fn scriptura_home() -> Option<PathBuf> {
    std::env::var_os("SCRIPTURA_HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

// ───────────────────────── 設定（auto_update と時刻） ─────────────────────────

/// 自動更新の設定と、前回の確認・失敗時刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AutoUpdateSettings {
    /// 確認・取得と、ログオン時の適用を自動で行うか。未設定は `true`（既定 ON）。キー名は `auto_update`。
    auto_update: bool,
    /// ログオン時に管理画面を常駐させるか。未設定は `true`（既定 ON）で、利用者が明示的に false を保存したときだけ
    /// OFF（ファイルが無い・壊れている・型が違うときは ON）。キー名は `tray_autostart`。
    tray_autostart: bool,
    /// 前回の確認に成功した時刻（UNIX 秒）。
    last_checked_at: Option<u64>,
    /// 前回の確認に失敗した時刻（UNIX 秒）。失敗しても 24 時間は再試行しない（頻繁に起動する hook が
    /// ネットワークの不調のたびに通信しないため）。
    last_failed_at: Option<u64>,
}

impl Default for AutoUpdateSettings {
    fn default() -> Self {
        Self {
            auto_update: true,
            tray_autostart: true,
            last_checked_at: None,
            last_failed_at: None,
        }
    }
}

/// JSON から設定を作る。壊れた JSON・型の違う項目は項目ごとに既定値へ戻し、決して失敗しない
/// （更新機能の不調で hook を止めないため）。
fn parse_settings(bytes: &[u8]) -> AutoUpdateSettings {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return AutoUpdateSettings::default();
    };
    AutoUpdateSettings {
        auto_update: value
            .get(AUTO_UPDATE_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(true),
        tray_autostart: value
            .get(TRAY_AUTOSTART_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(true),
        last_checked_at: value.get(LAST_CHECKED_KEY).and_then(Value::as_u64),
        last_failed_at: value.get(LAST_FAILED_KEY).and_then(Value::as_u64),
    }
}

/// 通常ファイルだけを読む。無い・読めない・リンクやフォルダーのときは None（状態の読み取りの共通の入口）。
fn read_regular(path: &Path) -> Option<Vec<u8>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path).ok(),
        _ => None,
    }
}

/// 状態フォルダーから設定を読む。無い・読めない・通常ファイルでない場合は既定値。
fn load_settings(state_dir: &Path) -> AutoUpdateSettings {
    read_regular(&state_dir.join(SETTINGS_FILE))
        .map(|bytes| parse_settings(&bytes))
        .unwrap_or_default()
}

/// 設定ファイルの 1 項目だけを書き換える。ファイルにある他のキー（利用者が足した項目を含む）は保つ。
/// 書き込み側は排他ロックの保持者だけなので、読み取り→変更→原子的置換で足りる。
fn record_value(state_dir: &Path, key: &str, value: Value) -> Result<(), String> {
    let path = state_dir.join(SETTINGS_FILE);
    let mut current = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})),
        Ok(_) => return Err("The update settings path is not a regular file.".into()),
        Err(_) => json!({}),
    };
    current[key] = value;
    let mut bytes = serde_json::to_vec_pretty(&current).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    crate::config::write_atomic(&path, &bytes).map_err(|e| e.to_string())
}

// ───────────────────────── 管理画面の常駐（ログオン時の起動） ─────────────────────────

/// ログオン時に管理画面を常駐させる設定。Setup 版でなければ None（自動起動は Setup 版だけの機能）。
pub fn tray_autostart() -> Option<bool> {
    locate()?;
    Some(load_settings(&paths::state_dir()).tray_autostart)
}

/// ログオン時の常駐を切り替える。戻り値は値が変わったか。Setup 版でなければ、状態フォルダーに触れずに断る
/// （プラグイン同梱・単独 install の実行ファイルは場所が変わるため、ログオン時の起動を持たせない）。
pub fn set_tray_autostart(on: bool) -> Result<bool, String> {
    if locate().is_none() {
        return Err(crate::t!("setup.tray_unmanaged").into());
    }
    let state_dir = paths::state_dir();
    let Some(_lock) = try_lock(&state_dir) else {
        return Err(crate::t!("setup.busy").into());
    };
    let before = load_settings(&state_dir).tray_autostart;
    record_value(&state_dir, TRAY_AUTOSTART_KEY, json!(on))?;
    Ok(before != on)
}

/// ログオン時の常駐が ON のとき、更新の適用後に更新器へ渡す再起動引数（常駐を起動する引数）。
/// OFF・対応外の OS・管理画面を含まないビルドでは None（従来どおり、再起動なしで適用する）。
fn resident_restart_args() -> Option<Vec<String>> {
    #[cfg(all(feature = "ui", any(windows, target_os = "macos")))]
    if tray_autostart() == Some(true) {
        return Some(crate::ui::resident_args(None, false, false));
    }
    None
}

/// ログオン時の `update-apply` の後に呼ぶ。常駐の設定が ON なら、管理画面の常駐を別プロセスで起動する
/// （ブラウザーは開かない。既に常駐中なら、起動した側が黙って終わる）。
///
/// ログオンエントリを常駐用に増やさず `update-apply` の後に起動するのは、常駐が先に立つと、導入先に他の
/// プロセスがいる扱い（busy）になって更新が適用されなくなるため。適用を依頼したときは呼ばない
/// （更新器が入れ替えの後に、[`resident_restart_args`] の引数で新しい版の常駐を起動する）。
/// 標準出力へは何も書かない（`update-apply` の出力は JSON 1 行のまま）。
pub fn start_resident_after_logon_apply() {
    #[cfg(all(feature = "ui", any(windows, target_os = "macos")))]
    if tray_autostart() == Some(true) {
        let _ = crate::ui::spawn_resident(None, false, false);
    }
}

fn record_time(state_dir: &Path, key: &str, now: u64) -> Result<(), String> {
    record_value(state_dir, key, json!(now))
}

/// 確認の結果の時刻を記録する（成功なら `last_checked_at`、失敗なら `last_failed_at`。どちらも 24 時間の間引きに数える）。
/// 記録の失敗は無視する（確認の結果を記録のために変えない）。
fn record_attempt(state_dir: &Path, succeeded: bool) {
    let key = if succeeded {
        LAST_CHECKED_KEY
    } else {
        LAST_FAILED_KEY
    };
    let _ = record_time(state_dir, key, now_unix());
}

/// 現在時刻（UNIX 秒）。時計が 1970 年より前の異常値でも 0 として扱う。
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// 前回の時刻から 24 時間以上たったか。未記録と、未来の時刻（時計の巻き戻し・手編集）は「時期」とみなす
/// （永久に確認しなくなるのを避けるため）。
fn is_due(last: Option<u64>, now: u64) -> bool {
    match last {
        None => true,
        Some(last) if last > now => true,
        Some(last) => now - last >= CHECK_INTERVAL.as_secs(),
    }
}

/// 自動で確認・取得をするべきか。ON で、成功時刻と失敗時刻の両方が 24 時間より前のときだけ真。
fn should_check(settings: &AutoUpdateSettings, now: u64) -> bool {
    settings.auto_update
        && is_due(settings.last_checked_at, now)
        && is_due(settings.last_failed_at, now)
}

// ───────────────────────── Velopack の配置情報 ─────────────────────────

/// 更新元を作る。公開先を変えるときはこの関数だけを差し替える。
///
/// `update-feed-test` 機能付きのビルドに限り、環境変数 `SCRIPTURA_UPDATE_FEED_DIR` のローカルフォルダーを
/// 更新元にできる（隔離した E2E 検証用。本番ビルドにこの分岐は残らない）。
fn update_source() -> Box<dyn UpdateSource> {
    #[cfg(feature = "update-feed-test")]
    if let Some(directory) = std::env::var_os("SCRIPTURA_UPDATE_FEED_DIR") {
        return Box::new(source::GuardedSource::folder(PathBuf::from(directory)));
    }
    Box::new(source::GuardedSource::http(
        FEED_URL,
        source::FEED_TIMEOUT,
        source::DOWNLOAD_TIMEOUT,
    ))
}

/// 表示用の更新元（feed-test の差し替えも反映する）。
fn feed_description() -> String {
    #[cfg(feature = "update-feed-test")]
    if let Some(directory) = std::env::var_os("SCRIPTURA_UPDATE_FEED_DIR") {
        return PathBuf::from(directory).display().to_string();
    }
    FEED_URL.to_string()
}

/// Velopack 管理下（Setup で導入された `current\` 配下など）なら、その配置情報。
/// 開発ビルド・プラグイン同梱・従来の単独 `install` 版では None（その場合、このモジュールは何もしない）。
fn locate() -> Option<VelopackLocator> {
    locator::auto_locate_app_manifest(LocationContext::FromCurrentExe).ok()
}

/// Setup（Velopack）で導入されたビルドか。
pub fn is_managed() -> bool {
    locate().is_some()
}

fn manager() -> Result<UpdateManager, String> {
    UpdateManager::new_boxed(update_source(), None, None)
        .map_err(|error| format!("Velopack update manager is unavailable: {error}"))
}

/// 診断ログへ 1 行足す。失敗は無視し（ログのために本処理を失敗させない）、肥大化したら作り直す。
/// 呼び出しは Velopack 管理下と分かった後だけにする（管理外のビルドで状態フォルダーを作らないため）。
fn log_line(state_dir: &Path, message: &str) {
    let path = state_dir.join(LOG_FILE);
    let _ = fs::create_dir_all(state_dir);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_LIMIT) {
        let _ = fs::remove_file(&path);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{} {message}", now_unix());
    }
}

/// 状態フォルダーの指定のロックファイルを try-lock する。保持はファイルを閉じるまで（プロセスの終了を含む）。
/// 他のプロセスが保持していれば None。
fn try_lock_named(state_dir: &Path, name: &str) -> Option<fs::File> {
    fs::create_dir_all(state_dir).ok()?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state_dir.join(name))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn try_lock(state_dir: &Path) -> Option<fs::File> {
    try_lock_named(state_dir, LOCK_FILE)
}

/// 適用中の印の中身。
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyingMarker {
    /// 印を書いたプロセス。
    pid: u32,
    /// 導入先（Velopack の root。Linux は AppImage 本体）。
    root: String,
    /// 適用を始めたときの版。
    from: String,
    /// 適用する版。
    to: String,
    /// 書いた時刻（UNIX 秒）。
    created_at: u64,
}

/// 印を読む。無い・大きすぎる・壊れている・未知のキーがあるときは None。
fn read_marker(state_dir: &Path) -> Option<ApplyingMarker> {
    let path = state_dir.join(APPLYING_FILE);
    if fs::metadata(&path).ok()?.len() > APPLYING_MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// 導入先の識別に使うパス文字列（区切りを `/` に揃え、Windows は大小を無視する）。
fn normalize_root(root: &str) -> String {
    let unified = root.replace('\\', "/");
    if cfg!(windows) {
        unified.to_lowercase()
    } else {
        unified
    }
}

fn install_root(locator: &VelopackLocator) -> PathBuf {
    #[cfg(not(target_os = "linux"))]
    let root = locator.get_root_dir();
    #[cfg(target_os = "linux")]
    let root = locator.get_appimage_path();
    root
}

/// 有効な適用中の印が、この導入先について保守を止めるべきものか。読むだけで、偽でも印を消さない
/// （消すと、別プロセスが書いたばかりの新しい印を消す競合になる）。
fn applying_blocks(state_dir: &Path, root: &Path, now: u64, version: &str) -> bool {
    let Some(marker) = read_marker(state_dir) else {
        return false;
    };
    normalize_root(&marker.root) == normalize_root(&root.to_string_lossy())
        && marker.created_at <= now
        && now - marker.created_at < APPLYING_TTL_SECS
        && marker.to != version
}

fn applying_now(state_dir: &Path) -> bool {
    if !state_dir.join(APPLYING_FILE).is_file() {
        return false;
    }
    let Some(locator) = locate() else {
        return false;
    };
    applying_blocks(
        state_dir,
        &install_root(&locator),
        now_unix(),
        crate::app::VERSION,
    )
}

/// 更新の適用中か（適用の依頼から、新しい版の after-update まで）。hook の入口・run-now・自動の確認で見る。
/// 状態フォルダーを作らず、管理外のビルドでは常に false。
pub fn update_applying() -> bool {
    applying_now(&paths::state_dir())
}

/// 適用中の印を書く。`app-update.lock` を持つ呼び出し元だけが使う。
fn write_marker(state_dir: &Path, root: &Path, to: &str) -> std::io::Result<()> {
    fs::create_dir_all(state_dir)?;
    let marker = ApplyingMarker {
        pid: std::process::id(),
        root: root.to_string_lossy().into_owned(),
        from: crate::app::VERSION.to_string(),
        to: to.to_string(),
        created_at: now_unix(),
    };
    let bytes = serde_json::to_vec(&marker).map_err(std::io::Error::other)?;
    crate::config::write_atomic(&state_dir.join(APPLYING_FILE), &bytes)
}

/// 自分が書いた印（pid と適用先の版が一致）だけを消す。
fn remove_own_marker(state_dir: &Path, to: &str) {
    if read_marker(state_dir).is_some_and(|m| m.pid == std::process::id() && m.to == to) {
        let _ = fs::remove_file(state_dir.join(APPLYING_FILE));
    }
}

/// 書いた印の後始末。Drop で自分の印を消す（途中の失敗・早期 return・panic の巻き戻しでも残さない）。
/// 適用の依頼に成功したときだけ `keep` を立て、印を更新器の入れ替えまで残す。
struct OwnMarker<'a> {
    state_dir: &'a Path,
    to: &'a str,
    keep: bool,
}

impl Drop for OwnMarker<'_> {
    fn drop(&mut self) {
        if !self.keep {
            remove_own_marker(self.state_dir, self.to);
        }
    }
}

/// 適用先の版に到達した（after-update）後に印を消す。ロックを取れたときだけ。
#[cfg_attr(not(windows), allow(dead_code))]
fn clear_reached_marker(state_dir: &Path) {
    if !state_dir.join(APPLYING_FILE).is_file() {
        return;
    }
    let Some(_lock) = try_lock(state_dir) else {
        return;
    };
    if read_marker(state_dir).is_some_and(|m| m.to == crate::app::VERSION) {
        let _ = fs::remove_file(state_dir.join(APPLYING_FILE));
    }
}

/// 登録が使う導入情報（登録する実行ファイル・packId・版）。
pub struct SetupContext {
    /// settings.json とログオン時の適用に登録する実行ファイル。Windows は `…\<packId>\current\scriptura.exe`、
    /// macOS は `Scriptura.app/Contents/MacOS/scriptura`、Linux は AppImage 本体（引数はそのまま主実行ファイルへ渡る）。
    pub executable: PathBuf,
    /// manifest の packId（本番は `ScripturaApp`、E2E ではテスト用の id）。
    pub app_id: String,
    /// manifest の版。
    pub version: String,
}

impl SetupContext {
    fn from_locator(locator: &VelopackLocator) -> Self {
        // Linux の主実行ファイルは AppImage のマウント先（/tmp/.mount_XXXXXX/usr/bin/scriptura）にあり、
        // プロセスの終了とともに消える。登録には AppImage 本体のパスを使う。
        #[cfg(target_os = "linux")]
        let executable = locator.get_appimage_path();
        #[cfg(not(target_os = "linux"))]
        let executable = locator.get_main_exe_path();
        Self {
            executable,
            app_id: locator.get_manifest_id(),
            version: locator.get_manifest_version_full_string(),
        }
    }

    /// 管理下なら導入情報。管理外なら None。
    pub fn detect() -> Option<Self> {
        locate().map(|locator| Self::from_locator(&locator))
    }
}

/// Setup 版なら、settings.json に登録する実行ファイル（`connect claude-code --apply` の既定と、
/// hook の完全パス一致の判定に使う）。管理外なら None。
pub fn setup_executable() -> Option<PathBuf> {
    SetupContext::detect().map(|context| context.executable)
}

// ───────────────────────── 起動時の Velopack 処理 ─────────────────────────

/// 起動直後の結果。
pub struct Startup {
    /// Setup 直後の初回起動か（Velopack の firstrun）。
    pub first_run: bool,
}

/// フックなどの処理を実行し、成否にかかわらず戻る（panic も飲み込む）。Velopack はフックの処理の後に
/// 必ず終了コード 0 でプロセスを終えるため、ここで失敗を外へ出さない。
fn guarded(state_dir: Option<&Path>, label: &str, work: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err()
        && let Some(dir) = state_dir
    {
        log_line(dir, &format!("{label}: unexpected failure"));
    }
}

/// インストール・更新の直後の登録（Windows のフック）。`fresh`（インストール）のときは前回の状態を忘れ、
/// ログオン時の適用と settings.json への登録を全て張り直す。更新では [`registration::plan`] のとおり、
/// ログオン時の適用を張り直し、settings.json はパスが同じなら確認だけにする。
#[cfg_attr(not(windows), allow(dead_code))]
fn register_everything(label: &str, fresh: bool) {
    let Some(context) = SetupContext::detect() else {
        return;
    };
    let state_dir = paths::state_dir();
    if fresh && let Err(error) = registration::forget(&state_dir) {
        log_line(
            &state_dir,
            &format!("{label}: previous registration state not reset: {error}"),
        );
    }
    registration::ensure(&state_dir, &connect::settings_path(), &context, label);
}

/// アンインストール前の解除（Windows のフック）。
#[cfg_attr(not(windows), allow(dead_code))]
fn unregister_everything() {
    let Some(context) = SetupContext::detect() else {
        return;
    };
    let state_dir = paths::state_dir();
    for line in unregister_context(&state_dir, &context) {
        log_line(&state_dir, &format!("uninstall: {line}"));
    }
}

/// 解除の本体。自分を指す（完全パス一致の）hook とログオンエントリと `setup-registration.json` だけを外す。
/// 結果を人が読める行で返す（フックは診断ログへ、`uninstall-setup` は標準出力へ出す）。
fn unregister_context(state_dir: &Path, context: &SetupContext) -> Vec<String> {
    let mut lines = vec![
        match logon::unregister(&context.app_id, &context.executable) {
            Ok(removed) => format!("logon apply removed={removed}"),
            Err(error) => format!("logon apply failed: {error}"),
        },
        connect::unregister_for_setup(&connect::settings_path(), &context.executable),
    ];
    // 次に導入したときに登録し直すよう、登録の状態を忘れる。
    if let Err(error) = registration::forget(state_dir) {
        lines.push(format!("registration state not removed: {error}"));
    }
    lines
}

/// `main()` の最初（引数の解析より前）に、全サブコマンド共通で呼ぶ。
///
/// - 起動時の自動適用を切る（多プロセス型のため。適用は `update-apply` だけが行う）。
/// - Velopack のフック引数（`--veloapp-*`）は、ここで処理して終了コード 0 で終える（panic も飲み込む）。
/// - 管理外のビルドでは、Velopack 側が何もせずに戻る。
pub fn startup() -> Startup {
    let first_run = AtomicBool::new(false);
    let mut app = VelopackApp::build().set_auto_apply_on_startup(false);
    // 高速フックは Windows だけが呼ぶ（velopack crate 1.2.161 でも登録関数自体が Windows 限定）。
    // macOS・Linux の登録は引数なしの起動とログオン時の `update-apply` が行う。
    #[cfg(windows)]
    {
        app = app
            .on_after_install_fast_callback(|_| {
                guarded(Some(&paths::state_dir()), "install", || {
                    register_everything("install", true)
                })
            })
            .on_after_update_fast_callback(|_| {
                guarded(Some(&paths::state_dir()), "updated", || {
                    clear_reached_marker(&paths::state_dir());
                    register_everything("updated", false)
                })
            })
            .on_before_uninstall_fast_callback(|_| {
                guarded(
                    Some(&paths::state_dir()),
                    "uninstall",
                    unregister_everything,
                )
            });
    }
    app = app.on_first_run(|_| first_run.store(true, Ordering::SeqCst));
    // Velopack 自身の想定外の panic でも、利用者のコマンド（特に hook）を止めない。
    guarded(None, "startup", || app.run());
    Startup {
        first_run: first_run.load(Ordering::SeqCst),
    }
}

/// Setup 版で、登録が今の自分を指していなければ（またはプラグイン有効・失敗で保留していれば再確認して）登録する
/// （[`registration`]）。引数なしの起動とログオン時の `update-apply` から呼ぶ。普段は状態ファイルと
/// settings.json を読むだけで終わる。管理外のビルドでは何もしない。panic しても呼び出し元を止めない。
pub fn ensure_registered() {
    if let Some(context) = SetupContext::detect() {
        let state_dir = paths::state_dir();
        guarded(Some(&state_dir), "register", || {
            registration::ensure(&state_dir, &connect::settings_path(), &context, "register")
        });
    }
}

/// Setup 版の解除（`scriptura uninstall-setup [--apply]`）。macOS・Linux には Velopack のアンインストーラーが
/// 無いため、利用者が .app をゴミ箱へ入れる（AppImage を消す）前にこれを実行する。Windows でも、
/// アンインストーラーと同じ解除を手動で行える。`--apply` が無ければ、何を外すかを示すだけで何も変えない。
pub fn uninstall_setup(apply: bool) -> Value {
    let Some(context) = SetupContext::detect() else {
        return json!({
            "ok": true,
            "status": "unmanaged",
            "reason": crate::t!("setup.not_setup")
        });
    };
    let mut result = json!({
        "ok": true,
        "executable": context.executable,
        "packId": context.app_id,
        "logonEntry": logon::describe(&context.app_id),
        "settings": connect::settings_path(),
        "applied": apply,
    });
    if !apply {
        result["status"] = json!("planned");
        result["next"] = json!(crate::t!("setup.uninstall_next_planned"));
        return result;
    }
    let state_dir = paths::state_dir();
    let lines = unregister_context(&state_dir, &context);
    log_line(
        &state_dir,
        &format!("uninstall-setup: {}", lines.join("; ")),
    );
    result["status"] = json!("removed");
    result["results"] = json!(lines);
    result["next"] = json!(crate::t!("setup.uninstall_next_done"));
    result
}

// ───────────────────────── 確認・取得 ─────────────────────────

/// 確認・取得の結果（`update --check` の出力に使う安定した語）。
#[derive(Debug, PartialEq, Eq)]
enum CheckOutcome {
    /// 新しい版を取得した（適用は次回ログオン）。
    Downloaded(String),
    /// 最新版を使っている。
    UpToDate,
    /// 更新元に版が 1 つも無い。
    RemoteIsEmpty,
}

/// 確認・取得の失敗。
#[derive(Debug, PartialEq, Eq)]
enum FetchError {
    /// 通信・更新元・置き場の不具合。
    Failed(String),
    /// 取得したパッケージが署名などの検証に通らなかった（確定させていない）。
    Untrusted(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(reason) => f.write_str(reason),
            Self::Untrusted(reason) => write!(f, "untrusted: {reason}"),
        }
    }
}

/// 確定済みの取得ファイルがフィードと一致しなければ消す。Velopack は同名のファイルがあるだけで取得済みと
/// みなすため、確定後に壊れたファイルは、消さないと取り直されない。呼び出し側が `app-update.lock` を持つ。
fn discard_mismatched(packages: &Path, asset: &velopack::VelopackAsset) -> std::io::Result<()> {
    if !source::simple_file_name(&asset.FileName) {
        return Ok(());
    }
    let file = packages.join(&asset.FileName);
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file())
        && !source::matches_feed(&file, asset)
    {
        fs::remove_file(&file)?;
    }
    Ok(())
}

/// 確認・取得を 1 回行う。新版があれば取得だけして、適用はしない。`packages` は取得先のフォルダー。
fn check_and_download(
    manager: &UpdateManager,
    packages: &Path,
) -> Result<CheckOutcome, FetchError> {
    let check = manager
        .check_for_updates()
        .map_err(|error| FetchError::Failed(format!("update check failed: {error}")))?;
    Ok(match check {
        UpdateCheck::UpdateAvailable(info) => {
            discard_mismatched(packages, &info.TargetFullRelease).map_err(|error| {
                FetchError::Failed(format!("broken update package not removed: {error}"))
            })?;
            // 取得済みなら即座に戻る。Velopack が .partial から原子的に確定し、フィードのハッシュと照合する。
            manager.download_updates(&info, None).map_err(
                |error| match source::untrusted_reason(&error) {
                    Some(reason) => FetchError::Untrusted(reason.to_string()),
                    None => FetchError::Failed(format!("update download failed: {error}")),
                },
            )?;
            CheckOutcome::Downloaded(info.TargetFullRelease.Version.clone())
        }
        UpdateCheck::NoUpdateAvailable => CheckOutcome::UpToDate,
        UpdateCheck::RemoteIsEmpty => CheckOutcome::RemoteIsEmpty,
    })
}

/// 導入先の更新元と取得先で、確認・取得を 1 回行う。
fn fetch(manager: &UpdateManager) -> Result<CheckOutcome, FetchError> {
    let locator =
        locate().ok_or_else(|| FetchError::Failed("not a managed installation".to_string()))?;
    check_and_download(manager, &locator.get_packages_dir())
}

/// ロックを持った状態で確認・取得し、結果の時刻を記録する（成功・失敗のどちらも 24 時間の間引きに数える）。
fn checked_cycle(state_dir: &Path, label: &str) -> Result<CheckOutcome, FetchError> {
    let result = manager()
        .map_err(FetchError::Failed)
        .and_then(|manager| fetch(&manager));
    // 失敗した時刻も記録し、24 時間は再試行しない。現行版で動き続ける。
    record_attempt(state_dir, result.is_ok());
    match &result {
        Ok(outcome) => log_line(state_dir, &format!("{label}: {outcome:?}")),
        Err(error) => log_line(state_dir, &format!("{label} failed: {error}")),
    }
    result
}

/// 時期なら、ロックを取って確認・取得する（自動の確認。`after_hook` とログオン時の `update-apply` が使う）。
/// 戻り値は、今回の取得が検証で拒否された場合の理由。
fn background_cycle(state_dir: &Path, label: &str) -> Option<String> {
    if !should_check(&load_settings(state_dir), now_unix()) {
        return None;
    }
    // 他のプロセス（別セッションの hook など）が確認・取得中なら何もしない（二重取得しない）。
    let _lock = try_lock(state_dir)?;
    // ロックを取る間に、別のプロセスが確認を終えていることがある。読み直して判定し直す。
    if !should_check(&load_settings(state_dir), now_unix()) {
        return None;
    }
    // 更新の適用中は、確認・取得も始めない（更新器が導入先のプロセスを終了するため）。
    if applying_now(state_dir) {
        return None;
    }
    match checked_cycle(state_dir, label) {
        Err(FetchError::Untrusted(reason)) => Some(reason),
        _ => None,
    }
}

/// `hook` の本処理（`maintenance::run()`）が終わった後に、同期で 1 回だけ呼ぶ。
///
/// 条件: Velopack 管理下、`SCRIPTURA_WORKER` が `1` でない（worker の中の hook では動かない）、`auto_update` が ON、
/// 成功・失敗の時刻とも 24 時間経過、`app-update.lock` の try-lock を取れた。標準出力へは何も書かない
/// （hook の返答は stdout の JSON なので、診断は状態フォルダーの `app-update.log` だけに残す）。
/// panic しても hook の終了コードを変えない。
pub fn after_hook() {
    if std::env::var(crate::maintenance::WORKER_ENV).as_deref() == Ok("1") {
        return;
    }
    if locate().is_none() {
        return;
    }
    let state_dir = paths::state_dir();
    guarded(Some(&state_dir), "auto-update", || {
        background_cycle(&state_dir, "auto-update");
    });
}

// ───────────────────────── ログオン時の適用 ─────────────────────────

/// `update-apply` の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Velopack 管理外（開発ビルド・プラグイン同梱・従来の install 版）。
    Unmanaged,
    /// 設定で自動更新が切られている。
    Disabled,
    /// 保留中の更新が無い。
    NothingPending,
    /// 導入先から他のプロセスが動いているため、適用しなかった（次のログオンに回す）。
    Busy(Vec<u32>),
    /// 署名者などの検証に通らず、適用しなかった。
    Untrusted(String),
    /// 適用を更新器に依頼した（このプロセスの終了を待って入れ替わる。再起動しない。ログオン時の常駐が ON の
    /// ときだけ、入れ替えの後に常駐を起動する）。
    Applied(String),
}

impl ApplyOutcome {
    /// 標準出力へ 1 行で出す JSON。`status` の語は E2E と利用者の確認に使う安定した契約。
    pub fn to_json(&self) -> Value {
        match self {
            Self::Unmanaged => json!({"status":"unmanaged"}),
            Self::Disabled => json!({"status":"disabled"}),
            Self::NothingPending => json!({"status":"nothingPending"}),
            Self::Busy(pids) => json!({"status":"busy","processes":pids.len()}),
            Self::Untrusted(reason) => json!({"status":"untrusted","reason":reason}),
            Self::Applied(version) => json!({"status":"applied","version":version}),
        }
    }

    /// プロセスの終了コード。署名の検証に通らなかったときだけ 2（ほかは正常な判断として 0）。
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Untrusted(_) => 2,
            _ => 0,
        }
    }
}

/// 保留中の更新を、安全な場合だけ適用する。強制終了も再起動もしない。
///
/// 順序: 登録の確認 → `auto_update` の判定 → 時期なら確認・取得（失敗しても取得済みの分の適用は続ける）→
/// `app-update.lock` を取る → 保留の有無 → 適用中の印の確認 → 印を書く → 導入先の他プロセス（busy）→
/// 署名者の検証（untrusted）→ 適用の依頼。
pub fn update_apply() -> Result<ApplyOutcome, String> {
    let Some(locator) = locate() else {
        return Ok(ApplyOutcome::Unmanaged);
    };
    // ログオンのたびに、登録が残っているか（プラグイン有効で保留した登録・失敗した登録が今は行えるか）を確かめる。
    // 自動更新の設定とは関係なく行う。
    ensure_registered();
    let state_dir = paths::state_dir();
    if !load_settings(&state_dir).auto_update {
        return Ok(ApplyOutcome::Disabled);
    }
    // hook がしばらく動いていない利用者のために、ここでも同じ条件で確認・取得する（ネットワークが無くても続ける）。
    let mut refused = None;
    guarded(Some(&state_dir), "logon-check", || {
        refused = background_cycle(&state_dir, "logon-check");
    });
    // 確認・取得の後、適用の依頼まで `app-update.lock` を持つ（パネルのインストールなど他の適用と直列にする）。
    let Some(_lock) = try_lock(&state_dir) else {
        log_line(
            &state_dir,
            "update-apply: skipped, another update is in progress",
        );
        return Ok(ApplyOutcome::Busy(Vec::new()));
    };
    let manager = manager()?;
    let Some(pending) = manager.get_update_pending_restart() else {
        // 取得時に検証で拒否したときは、何も無かったことにせず untrusted（終了コード 2）で知らせる。
        return Ok(refused.map_or(ApplyOutcome::NothingPending, ApplyOutcome::Untrusted));
    };
    // このプロセスの終了を待って適用する。更新器は別プロセスとして続行する。再起動はしない。ただし、
    // ログオン時の常駐が ON のときだけ、入れ替えの後に更新器が新しい版の常駐を起動する。
    apply_pending(
        &locator,
        &manager,
        &pending,
        resident_restart_args(),
        &state_dir,
        "update-apply",
        None,
    )
}

/// 適用の依頼の前後に呼び出し元が行う処理（管理画面の引き継ぎ鍵の発行と撤回）。値は持たない。
pub struct ApplyHooks<'a> {
    /// 取得・検証・他プロセスの確認が済み、適用を依頼する直前に 1 回呼ぶ。
    pub before: &'a dyn Fn(),
    /// 適用の依頼が失敗したときに呼ぶ（`before` を呼んだ後だけ）。
    pub failed: &'a dyn Fn(),
}

/// 取得済みの更新を、安全な場合だけ適用する共通の処理（ログオン時の `update-apply` と管理画面の
/// 「更新をインストール」が使う）。呼び出し側が `app-update.lock` を持った状態で、適用中の印の確認 → 印を書く →
/// 導入先の他プロセス（busy）→ 署名者の検証（untrusted）→ 適用の依頼。
/// 適用は `WaitPid(自分)`: 更新器はこのプロセスの終了を待って入れ替える（呼び出し元が速やかに終了すること）。
/// `restart_args` が Some のときだけ、入れ替えの後に更新器がその引数で再起動する。
fn apply_pending(
    locator: &VelopackLocator,
    manager: &UpdateManager,
    pending: &velopack::VelopackAsset,
    restart_args: Option<Vec<String>>,
    state_dir: &Path,
    label: &str,
    hooks: Option<&ApplyHooks>,
) -> Result<ApplyOutcome, String> {
    // 導入先から動いている自分以外のプロセスが 1 つでもあれば、適用しない。Windows の適用はそれらを強制終了する。
    let root = install_root(locator);
    // 他のプロセスが適用中の印を持っているあいだは、重ねて適用しない。
    if applying_blocks(state_dir, &root, now_unix(), crate::app::VERSION)
        && read_marker(state_dir).is_some_and(|m| m.pid != std::process::id())
    {
        log_line(
            state_dir,
            &format!("{label}: skipped, another update is being applied"),
        );
        return Ok(ApplyOutcome::Busy(Vec::new()));
    }
    if let Err(error) = write_marker(state_dir, &root, &pending.Version) {
        log_line(
            state_dir,
            &format!("{label}: could not write marker: {error}"),
        );
        return Err("could not record the update in progress".into());
    }
    let mut marker = OwnMarker {
        state_dir,
        to: &pending.Version,
        keep: false,
    };
    let others = processes::others_in(&root, std::process::id()).map_err(|e| e.to_string())?;
    if !others.is_empty() {
        log_line(
            state_dir,
            &format!(
                "{label}: skipped, {} other process(es) are running from the install folder",
                others.len()
            ),
        );
        return Ok(ApplyOutcome::Busy(others));
    }
    let package = locator.get_packages_dir().join(&pending.FileName);
    if !package.is_file() {
        return Err("The pending update package is missing.".into());
    }
    if let Err(error) = trust::verify_package(&package, &locator.get_manifest_id()) {
        log_line(state_dir, &format!("{label}: refused: {error}"));
        return Ok(ApplyOutcome::Untrusted(error.to_string()));
    }
    // 検証まで済み、適用を依頼する直前。ここで呼び出し元の用意（引き継ぎ鍵の発行など）を行う。
    if let Some(hooks) = hooks {
        (hooks.before)();
    }
    if let Err(error) = manager.unsafe_apply_updates(
        pending,
        true,
        ApplyWaitMode::WaitPid(std::process::id()),
        restart_args.is_some(),
        restart_args.unwrap_or_default(),
    ) {
        // 印を消してから呼び出し元の後始末（引き継ぎ鍵の撤回）へ進む順序を保つ。
        drop(marker);
        if let Some(hooks) = hooks {
            (hooks.failed)();
        }
        return Err(format!("update apply failed: {error}"));
    }
    marker.keep = true;
    log_line(state_dir, &format!("{label}: applying {}", pending.Version));
    Ok(ApplyOutcome::Applied(pending.Version.clone()))
}

// ───────────────────────── 管理画面の「アプリの更新」パネル ─────────────────────────

/// 管理画面の「更新を確認」の結果。外部通信の失敗は種別（[`PanelCheck::Failed`]）だけを返し、URL・応答の中身は出さない
/// （詳細は診断ログへ）。
#[derive(Debug, PartialEq, Eq)]
pub enum PanelCheck {
    /// Velopack 管理外（Setup 版ではない）。何もしない。
    Unmanaged,
    /// 他の確認・取得・適用が実行中（`app-update.lock`）。
    Busy,
    /// 確認に失敗した（通信・更新元の不具合）。
    Failed,
    /// 最新版を使っている（更新元が空の場合を含む）。
    UpToDate,
    /// 新しい版がある（取得はまだ。インストールで取得する）。
    Available(String),
}

/// 間引きを無視して、更新の有無だけを確認する（取得しない）。管理画面の POST から `spawn_blocking` で呼ぶ。
/// 他の確認・取得・適用とは `app-update.lock` で直列化する。管理外のビルドでは状態フォルダーに触れずに戻る。
pub fn panel_check() -> PanelCheck {
    if locate().is_none() {
        return PanelCheck::Unmanaged;
    }
    let state_dir = paths::state_dir();
    let Some(_lock) = try_lock(&state_dir) else {
        return PanelCheck::Busy;
    };
    let checked = manager().and_then(|manager| {
        manager
            .check_for_updates()
            .map_err(|error| format!("update check failed: {error}"))
    });
    finish_panel_check(&state_dir, checked)
}

/// 画面の確認の結果を記録して返す。新しい版があるときは成功時刻を記録しない（確認は取得しないので、
/// 記録すると自動の取得が最大 24 時間止まる）。
fn finish_panel_check(state_dir: &Path, checked: Result<UpdateCheck, String>) -> PanelCheck {
    match checked {
        Ok(UpdateCheck::UpdateAvailable(info)) => {
            let version = info.TargetFullRelease.Version.clone();
            log_line(state_dir, &format!("panel-check: update {version}"));
            PanelCheck::Available(version)
        }
        Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => {
            record_attempt(state_dir, true);
            log_line(state_dir, "panel-check: up to date");
            PanelCheck::UpToDate
        }
        Err(error) => {
            record_attempt(state_dir, false);
            log_line(state_dir, &format!("panel-check failed: {error}"));
            PanelCheck::Failed
        }
    }
}

/// 画面のインストールで、取得の後に保留中の版が無いときの結果。取得できたはずの版が保留に現れないのは
/// 失敗であり、「最新」とは扱わない。
fn install_without_pending(fetched: &Result<CheckOutcome, FetchError>) -> PanelInstall {
    match fetched {
        Ok(CheckOutcome::UpToDate | CheckOutcome::RemoteIsEmpty) => PanelInstall::UpToDate,
        Ok(CheckOutcome::Downloaded(_)) | Err(FetchError::Failed(_)) => PanelInstall::Failed,
        Err(FetchError::Untrusted(_)) => PanelInstall::Untrusted,
    }
}

/// 管理画面の「更新をインストール」の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum PanelInstall {
    Unmanaged,
    /// 他の確認・取得・適用が実行中。
    Busy,
    /// 確認・取得・適用の依頼に失敗した。
    Failed,
    /// 適用する更新が無い。
    UpToDate,
    /// 導入先から他の Scriptura のプロセスが動いているため、適用しなかった（強制終了しない）。
    OthersRunning,
    /// 署名者などの検証に通らず、適用しなかった。
    Untrusted,
    /// 適用を依頼した（更新器はこのプロセスの終了を待って入れ替える。呼び出し元は速やかに終了すること）。
    Applying(String),
}

/// 確認 → 取得 → 署名者検証 → 他プロセスの確認 → 適用の依頼、を 1 回行う。取得済みの更新があれば、確認に失敗しても
/// それを適用する。`restart_args` が Some のときだけ、入れ替えの後に更新器がその引数で再起動する（常駐の再起動）。
/// ロックは依頼が済むまで持つ。呼び出し元（管理画面）は、`Applying` を返した後に自分のサーバーを終了させる。
pub fn panel_install(
    restart_args: Option<Vec<String>>,
    hooks: Option<&ApplyHooks>,
) -> PanelInstall {
    let Some(locator) = locate() else {
        return PanelInstall::Unmanaged;
    };
    let state_dir = paths::state_dir();
    let Some(_lock) = try_lock(&state_dir) else {
        return PanelInstall::Busy;
    };
    let manager = match manager() {
        Ok(manager) => manager,
        Err(error) => {
            log_line(&state_dir, &format!("panel-install failed: {error}"));
            return PanelInstall::Failed;
        }
    };
    // 確認・取得に失敗しても、取得済みの更新があれば続けて適用する（結果は時刻の記録と、更新が無いときの失敗の判定に使う）。
    let fetched = check_and_download(&manager, &locator.get_packages_dir());
    record_attempt(&state_dir, fetched.is_ok());
    if let Err(error) = &fetched {
        log_line(&state_dir, &format!("panel-install failed: {error}"));
    }
    let Some(pending) = manager.get_update_pending_restart() else {
        return install_without_pending(&fetched);
    };
    match apply_pending(
        &locator,
        &manager,
        &pending,
        restart_args,
        &state_dir,
        "panel-install",
        hooks,
    ) {
        Ok(ApplyOutcome::Applied(version)) => PanelInstall::Applying(version),
        Ok(ApplyOutcome::Busy(pids)) if pids.is_empty() => PanelInstall::Busy,
        Ok(ApplyOutcome::Busy(_)) => PanelInstall::OthersRunning,
        Ok(ApplyOutcome::Untrusted(_)) => PanelInstall::Untrusted,
        Ok(_) => PanelInstall::UpToDate,
        Err(error) => {
            log_line(&state_dir, &format!("panel-install failed: {error}"));
            PanelInstall::Failed
        }
    }
}

// ───────────────────────── `scriptura update` ─────────────────────────

/// `update` の操作。
#[derive(Debug, PartialEq, Eq)]
pub enum UpdateAction {
    /// 現在の設定・時刻・保留中の版を表示する。
    Show,
    /// 間引きを無視して確認・取得する（適用はしない）。
    Check,
    /// 自動更新の ON / OFF を設定する。
    SetAuto(bool),
}

/// 管理下なら保留中（取得済み・未適用）の版。
fn pending_version() -> Option<String> {
    locate()?;
    manager()
        .ok()?
        .get_update_pending_restart()
        .map(|pending| pending.Version.clone())
}

/// `scriptura update [--check] [--auto on|off] [--json]` の本体。結果の JSON は cli が表示する。
pub fn update_command(action: UpdateAction) -> Result<Value, String> {
    let context = SetupContext::detect();
    match action {
        UpdateAction::SetAuto(on) => {
            // 設定は状態フォルダーにあり、管理外のビルドでも書ける（Setup 版を後から入れる人が先に切れるように）。
            let state_dir = paths::state_dir();
            let Some(_lock) = try_lock(&state_dir) else {
                return Err(crate::t!("setup.busy").into());
            };
            let before = load_settings(&state_dir).auto_update;
            record_value(&state_dir, AUTO_UPDATE_KEY, json!(on))?;
            Ok(json!({
                "ok": true,
                "action": "auto",
                "autoUpdate": on,
                "changed": before != on,
                "managed": context.is_some(),
            }))
        }
        UpdateAction::Check => {
            let Some(context) = context else {
                return Ok(json!({
                    "ok": true,
                    "action": "check",
                    "status": "unmanaged",
                    "managed": false,
                    "message": crate::t!("setup.check_unmanaged"),
                }));
            };
            let state_dir = paths::state_dir();
            let Some(_lock) = try_lock(&state_dir) else {
                return Ok(json!({
                    "ok": true,
                    "action": "check",
                    "status": "busy",
                    "managed": true,
                    "message": crate::t!("setup.busy"),
                }));
            };
            let auto = load_settings(&state_dir).auto_update;
            let applied_at = if auto {
                crate::t!("setup.applied_at_logon")
            } else {
                crate::t!("setup.not_applied_auto_off")
            };
            Ok(match checked_cycle(&state_dir, "update --check") {
                Ok(CheckOutcome::Downloaded(version)) => json!({
                    "ok": true, "action": "check", "status": "downloaded", "managed": true,
                    "currentVersion": context.version, "version": version,
                    "message": crate::t!("setup.downloaded", version = version, applied = applied_at),
                }),
                Ok(CheckOutcome::UpToDate) => json!({
                    "ok": true, "action": "check", "status": "upToDate", "managed": true,
                    "currentVersion": context.version,
                    "message": crate::t!("setup.up_to_date"),
                }),
                Ok(CheckOutcome::RemoteIsEmpty) => json!({
                    "ok": true, "action": "check", "status": "remoteEmpty", "managed": true,
                    "currentVersion": context.version,
                    "message": crate::t!("setup.remote_empty"),
                }),
                Err(error) => json!({
                    "ok": false, "action": "check", "status": "failed", "managed": true,
                    "currentVersion": context.version,
                    "error": error.to_string(),
                    "message": crate::t!("setup.check_failed"),
                }),
            })
        }
        UpdateAction::Show => {
            let mut value = setup_status();
            value["ok"] = json!(true);
            value["action"] = json!("show");
            value["feed"] = json!(feed_description());
            Ok(value)
        }
    }
}

// ───────────────────────── status / doctor / 案内 ─────────────────────────

/// 旧単独導入（`install` の固定パス）の実行ファイル。残っていればそのパス（消さない。知らせるだけ）。
fn legacy_install() -> Option<PathBuf> {
    let exe = paths::app_executable(&paths::app_dir());
    exe.is_file().then_some(exe)
}

/// `status` の `setup` オブジェクト。管理外でも形を変えない（null と false で返す）。
/// 管理外では状態フォルダーを読むだけで、作らない・書かない。
pub fn setup_status() -> Value {
    let state_dir = paths::state_dir();
    let settings = load_settings(&state_dir);
    let context = SetupContext::detect();
    let registration = context
        .as_ref()
        .map(|_| registration::load(&state_dir).to_json());
    json!({
        "managed": context.is_some(),
        "packId": context.as_ref().map(|c| c.app_id.clone()),
        "version": context.as_ref().map(|c| c.version.clone()),
        "executable": context.as_ref().map(|c| c.executable.clone()),
        "autoUpdate": settings.auto_update,
        // 常駐に対応するのは Setup 版の Windows・macOS だけ（それ以外では常に false。既定は ON）。
        "trayAutostart": context.is_some()
            && cfg!(any(windows, target_os = "macos"))
            && settings.tray_autostart,
        "lastCheckedAt": settings.last_checked_at,
        "lastFailedAt": settings.last_failed_at,
        "pendingVersion": context.as_ref().and_then(|_| pending_version()),
        "registration": registration,
        "legacyInstall": context.as_ref().and_then(|_| legacy_install()),
    })
}

fn doctor_item(id: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"id": id, "status": status, "detail": detail.into()})
}

/// `doctor` の Setup 関連の項目。管理外では「Setup 版ではない」の 1 項目だけを返す。
/// `plugin_enabled` / `own_hook` は doctor が settings.json から読んだ値。
pub fn doctor_items(plugin_enabled: bool, own_hook: bool) -> Vec<Value> {
    let Some(context) = SetupContext::detect() else {
        return vec![doctor_item(
            "setup",
            "info",
            crate::t!("setup.doctor_unmanaged"),
        )];
    };
    let state_dir = paths::state_dir();
    let mut items = vec![doctor_item(
        "setup",
        "ok",
        crate::t!(
            "setup.doctor_managed",
            version = context.version,
            pack = context.app_id,
            executable = context.executable.display()
        ),
    )];
    let state = registration::load(&state_dir);
    if plugin_enabled {
        items.push(doctor_item(
            "setupPlugin",
            "warn",
            if own_hook {
                crate::t!("setup.doctor_plugin_duplicate")
            } else {
                crate::t!("setup.doctor_plugin_skipped")
            },
        ));
    } else if !own_hook {
        items.push(doctor_item(
            "setupHook",
            "warn",
            match state.claude.as_deref() {
                Some(registration::FAILED) => crate::t!("setup.doctor_hook_failed"),
                _ => crate::t!("setup.doctor_hook_missing"),
            },
        ));
    } else {
        items.push(doctor_item(
            "setupHook",
            "ok",
            crate::t!("setup.doctor_hook_ok"),
        ));
    }
    if let Some(exe) = legacy_install() {
        items.push(doctor_item(
            "legacyInstall",
            "info",
            crate::t!("setup.doctor_legacy_install", path = exe.display()),
        ));
    }
    let settings = load_settings(&state_dir);
    items.push(if settings.auto_update {
        doctor_item(
            "autoUpdate",
            "ok",
            match (settings.last_checked_at, settings.last_failed_at) {
                (_, Some(failed))
                    if settings
                        .last_checked_at
                        .is_none_or(|checked| failed > checked) =>
                {
                    crate::t!("setup.doctor_auto_failed", time = failed)
                }
                (Some(checked), _) => crate::t!("setup.doctor_auto_checked", time = checked),
                _ => crate::t!("setup.doctor_auto_never").to_string(),
            },
        )
    } else {
        doctor_item("autoUpdate", "info", crate::t!("setup.doctor_auto_off"))
    });
    items
}

/// 引数なしで起動されたとき（Setup 直後の初回起動・スタートメニュー・AppImage の直接起動）の案内。
/// 管理下でなければ false を返し、呼び出し元は従来の使い方を表示する。
/// 登録は同期で確かめてから、導入状態・自動更新・案内（プラグイン重複・旧単独導入の残存）を表示する。
pub fn welcome(first_run: bool) -> bool {
    use std::io::{BufRead, IsTerminal};
    let Some(context) = SetupContext::detect() else {
        return false;
    };
    ensure_registered();
    let state_dir = paths::state_dir();
    let state = registration::load(&state_dir);
    let settings_path = connect::settings_path();
    let scan = connect::read_settings_scan(&settings_path, Some(&context.executable));
    println!(
        "{}",
        crate::t!(
            "setup.welcome_installed",
            version = context.version,
            executable = context.executable.display()
        )
    );
    match state.claude.as_deref() {
        Some(registration::REGISTERED) if scan.own_hook => println!(
            "{}",
            crate::t!("setup.welcome_registered", path = settings_path.display())
        ),
        Some(registration::PLUGIN) => println!("{}", crate::t!("setup.welcome_plugin")),
        Some(registration::FAILED) => println!("{}", crate::t!("setup.welcome_failed")),
        _ => println!("{}", crate::t!("setup.welcome_missing")),
    }
    if scan.plugin_enabled && scan.own_hook {
        println!("{}", crate::t!("setup.welcome_duplicate"));
    }
    if let Some(exe) = legacy_install() {
        println!(
            "{}",
            crate::t!("setup.welcome_legacy_install", path = exe.display())
        );
    }
    if load_settings(&state_dir).auto_update {
        println!("{}", crate::t!("setup.welcome_auto_on"));
    } else {
        println!("{}", crate::t!("setup.welcome_auto_off"));
    }
    println!("{}", crate::t!("setup.welcome_next"));
    // 端末から（スタートメニュー・Setup 直後の専用のコンソールを含む）対話で起動されたときは、管理画面を
    // 常駐させてブラウザーで開く。標準入出力が端末でない起動（スクリプト・検証）では、常駐を残さない。
    #[cfg(all(feature = "ui", any(windows, target_os = "macos")))]
    if std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && crate::ui::spawn_resident(None, true, false)
    {
        println!("{}", crate::t!("setup.welcome_tray"));
    }
    if first_run && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        // Setup 直後の初回起動のコンソールは、閉じると結果が読めなくなる。確認してから閉じる。
        print!("{}", crate::t!("setup.press_enter"));
        let _ = std::io::stdout().flush();
        let mut ignored = String::new();
        let _ = std::io::stdin().lock().read_line(&mut ignored);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("scriptura-app-update-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn marker_body(root: &str, to: &str, created_at: u64) -> String {
        json!({"pid": 1, "root": root, "from": "1.0.0", "to": to, "created_at": created_at})
            .to_string()
    }

    #[test]
    fn applying_marker_blocks_only_while_fresh_for_this_install() {
        let dir = scratch();
        let file = dir.join(APPLYING_FILE);
        let root = Path::new("C:/Apps/ScripturaApp");
        let now = 10_000;
        let blocks = || applying_blocks(&dir, root, now, "1.0.1");
        assert!(!blocks(), "no file");
        let write = |body: &str| fs::write(&file, body).unwrap();
        write("{");
        assert!(!blocks(), "broken json");
        let mut padded = marker_body("C:/Apps/ScripturaApp", "1.0.2", now - 1);
        padded.push_str(&" ".repeat(4097));
        write(&padded);
        assert!(!blocks(), "too large");
        write(
            &json!({"pid":1,"root":"C:/Apps/ScripturaApp","from":"1","to":"2","created_at":now,"x":1})
                .to_string(),
        );
        assert!(!blocks(), "unknown key");
        write(&marker_body("C:/Other", "1.0.2", now - 1));
        assert!(!blocks(), "other root");
        write(&marker_body("C:/Apps/ScripturaApp", "1.0.2", now + 1));
        assert!(!blocks(), "future");
        write(&marker_body("C:/Apps/ScripturaApp", "1.0.2", now - 600));
        assert!(!blocks(), "expired");
        write(&marker_body("C:/Apps/ScripturaApp", "1.0.1", now - 1));
        assert!(!blocks(), "target version reached");
        write(&marker_body("C:/Apps/ScripturaApp", "1.0.2", now - 599));
        assert!(blocks(), "fresh");
        assert!(file.is_file(), "reading never removes the marker");
        if cfg!(windows) {
            write(&marker_body(r"c:\apps\scripturaapp", "1.0.2", now - 1));
            assert!(blocks(), "case and separators are ignored on Windows");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn own_marker_is_removed_only_by_its_writer() {
        let dir = scratch();
        let file = dir.join(APPLYING_FILE);
        // pid 1 は別プロセスの印（この試験プロセスの pid ではない）。
        fs::write(&file, marker_body("C:/Apps/ScripturaApp", "1.0.2", 1)).unwrap();
        remove_own_marker(&dir, "1.0.2");
        assert!(file.is_file());
        write_marker(&dir, Path::new("C:/Apps/ScripturaApp"), "1.0.2").unwrap();
        remove_own_marker(&dir, "9.9.9");
        assert!(file.is_file(), "different target version");
        remove_own_marker(&dir, "1.0.2");
        assert!(!file.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn marker_guard_removes_only_its_own_marker_unless_kept() {
        let dir = scratch();
        let file = dir.join(APPLYING_FILE);
        let root = Path::new("C:/Apps/ScripturaApp");
        write_marker(&dir, root, "1.0.2").unwrap();
        drop(OwnMarker {
            state_dir: &dir,
            to: "1.0.2",
            keep: false,
        });
        assert!(!file.exists(), "dropped without keep removes the marker");
        write_marker(&dir, root, "1.0.2").unwrap();
        drop(OwnMarker {
            state_dir: &dir,
            to: "1.0.2",
            keep: true,
        });
        assert!(file.is_file(), "a kept marker stays for the updater");
        // 別の版の印は、keep でなくても消さない。
        drop(OwnMarker {
            state_dir: &dir,
            to: "9.9.9",
            keep: false,
        });
        assert!(file.is_file());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn recording_an_attempt_uses_the_success_or_failure_key() {
        let dir = scratch();
        record_attempt(&dir, true);
        let settings = load_settings(&dir);
        assert!(settings.last_checked_at.is_some());
        assert_eq!(settings.last_failed_at, None);
        record_attempt(&dir, false);
        assert!(load_settings(&dir).last_failed_at.is_some());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tray_autostart_is_on_unless_explicitly_false() {
        let dir = scratch();
        // 無い・壊れた JSON・型違い・キー無しは true（既定 ON）。
        let tray = |dir: &Path| load_settings(dir).tray_autostart;
        assert!(tray(&dir));
        for body in [
            "{",
            "{}",
            r#"{"auto_update":false}"#,
            r#"{"tray_autostart":"no"}"#,
            r#"{"tray_autostart":0}"#,
        ] {
            fs::write(dir.join(SETTINGS_FILE), body).unwrap();
            assert!(tray(&dir), "{body}");
        }
        // 明示的な false だけが OFF（既存の利用者の選択を保つ）。記録は他のキーを保つ。
        fs::write(dir.join(SETTINGS_FILE), r#"{"auto_update":false}"#).unwrap();
        record_value(&dir, TRAY_AUTOSTART_KEY, json!(false)).unwrap();
        assert!(!tray(&dir));
        assert!(!load_settings(&dir).auto_update);
        record_value(&dir, TRAY_AUTOSTART_KEY, json!(true)).unwrap();
        assert!(tray(&dir));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn defaults_are_on_and_unchecked() {
        let settings = AutoUpdateSettings::default();
        assert!(settings.auto_update);
        assert_eq!(settings.last_checked_at, None);
        assert_eq!(settings.last_failed_at, None);
        let dir = scratch();
        assert_eq!(load_settings(&dir), settings);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_or_mistyped_json_falls_back_per_field() {
        let default = AutoUpdateSettings::default();
        for broken in [&b""[..], b"{", b"not json", b"[1,2]", b"null", b"\xff\xfe"] {
            assert_eq!(parse_settings(broken), default);
        }
        let parsed =
            parse_settings(br#"{"auto_update":"no","last_checked_at":123,"last_failed_at":"x"}"#);
        assert!(parsed.auto_update);
        assert_eq!(parsed.last_checked_at, Some(123));
        assert_eq!(parsed.last_failed_at, None);
        assert!(!parse_settings(br#"{"auto_update":false}"#).auto_update);
        // 負の値・小数は時刻として扱わない。
        assert_eq!(
            parse_settings(br#"{"last_checked_at":-1}"#).last_checked_at,
            None
        );
        assert_eq!(
            parse_settings(br#"{"last_failed_at":1.5}"#).last_failed_at,
            None
        );
    }

    #[test]
    fn recording_keeps_other_keys_and_each_value_separately() {
        let dir = scratch();
        fs::write(
            dir.join(SETTINGS_FILE),
            br#"{"auto_update":false,"note":"mine"}"#,
        )
        .unwrap();
        record_time(&dir, "last_checked_at", 1_000).unwrap();
        record_time(&dir, "last_failed_at", 2_000).unwrap();
        let settings = load_settings(&dir);
        assert!(!settings.auto_update);
        assert_eq!(settings.last_checked_at, Some(1_000));
        assert_eq!(settings.last_failed_at, Some(2_000));
        let value: Value =
            serde_json::from_slice(&fs::read(dir.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(value["note"], "mine");
        record_value(&dir, "auto_update", json!(true)).unwrap();
        assert!(load_settings(&dir).auto_update);
        // 一時ファイルを残さない。
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        // 壊れたファイルは作り直す。
        fs::write(dir.join(SETTINGS_FILE), b"{ broken").unwrap();
        record_time(&dir, "last_checked_at", 5).unwrap();
        assert_eq!(load_settings(&dir).last_checked_at, Some(5));
        // 通常ファイルでない（フォルダー）なら書かない。
        let other = scratch();
        fs::create_dir_all(other.join(SETTINGS_FILE)).unwrap();
        assert!(record_time(&other, "last_checked_at", 1).is_err());
        assert_eq!(load_settings(&other), AutoUpdateSettings::default());
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(other);
    }

    #[test]
    fn throttle_counts_both_success_and_failure_times() {
        let day = CHECK_INTERVAL.as_secs();
        assert!(is_due(None, 10));
        assert!(!is_due(Some(1_000), 1_000 + day - 1));
        assert!(is_due(Some(1_000), 1_000 + day));
        // 時計の巻き戻しで時刻が未来になっても、永久に確認しない状態にならない。
        assert!(is_due(Some(5_000), 1_000));
        let now = 1_000_000;
        let due = AutoUpdateSettings {
            auto_update: true,
            tray_autostart: true,
            last_checked_at: Some(now - day),
            last_failed_at: Some(now - day),
        };
        assert!(should_check(&due, now));
        assert!(should_check(&AutoUpdateSettings::default(), now));
        // 失敗が新しければ、成功が古くても確認しない。逆も同じ。
        assert!(!should_check(
            &AutoUpdateSettings {
                last_failed_at: Some(now - 60),
                ..due
            },
            now
        ));
        assert!(!should_check(
            &AutoUpdateSettings {
                last_checked_at: Some(now - 60),
                ..due
            },
            now
        ));
        assert!(!should_check(
            &AutoUpdateSettings {
                auto_update: false,
                ..due
            },
            now
        ));
    }

    #[test]
    fn lock_is_exclusive_between_holders() {
        let dir = scratch();
        let first = try_lock(&dir).expect("first holder");
        assert!(try_lock(&dir).is_none(), "second holder must not run");
        drop(first);
        assert!(try_lock(&dir).is_some());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unmanaged_builds_do_nothing() {
        // テストの実行ファイルは Velopack の導入先ではない（開発ビルド・プラグイン同梱と同じ扱い）。
        assert!(locate().is_none());
        assert!(!is_managed());
        assert!(setup_executable().is_none());
        assert_eq!(update_apply().unwrap(), ApplyOutcome::Unmanaged);
        assert_eq!(
            update_command(UpdateAction::Check).unwrap()["status"],
            "unmanaged"
        );
        assert_eq!(uninstall_setup(true)["status"], "unmanaged");
        assert!(!welcome(false));
        // 管理外のビルドでは、適用後に常駐を起動しない（従来どおり再起動なし）。
        assert_eq!(resident_restart_args(), None);
        // どれも状態フォルダーへ触れずに戻る（ここでは戻ることだけを確かめる。状態フォルダーが作られないことは
        // tests/cli.rs の子プロセスのテストが隔離した環境で確かめる）。
        after_hook();
        ensure_registered();
        let items = doctor_items(true, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "setup");
    }

    /// 正規の形（nuspec・主実行ファイル・Squirrel.exe）で未署名のダミー nupkg。
    fn dummy_package(version: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let nuspec = format!(
            "<?xml version=\"1.0\"?><package><metadata><id>ScripturaTest</id><version>{version}</version><mainExe>scriptura.exe</mainExe><channel>win</channel></metadata></package>"
        );
        for (name, body) in [
            ("ScripturaTest.nuspec", nuspec.as_str()),
            ("lib/app/scriptura.exe", "unsigned main"),
            ("lib/app/Squirrel.exe", "unsigned updater"),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// フィードの 1 項目（ハッシュとサイズは `bytes` のもの）。
    fn asset(dir: &Path, file_name: &str, kind: &str, bytes: &[u8]) -> velopack::VelopackAsset {
        let file = dir.join("hash-input");
        fs::write(&file, bytes).unwrap();
        let (sha1, sha256) = velopack::misc::calculate_sha1_sha256(&file).unwrap();
        velopack::VelopackAsset {
            PackageId: "ScripturaTest".into(),
            Version: "1.0.1".into(),
            Type: kind.into(),
            FileName: file_name.into(),
            SHA1: sha1,
            SHA256: sha256,
            Size: bytes.len() as u64,
            ..Default::default()
        }
    }

    struct MockSource {
        assets: Vec<velopack::VelopackAsset>,
        body: Vec<u8>,
    }

    impl UpdateSource for MockSource {
        fn get_release_feed(
            &self,
            _: &str,
            _: &velopack::bundle::Manifest,
            _: &str,
        ) -> Result<velopack::VelopackAssetFeed, velopack::Error> {
            Ok(velopack::VelopackAssetFeed {
                Assets: self.assets.clone(),
            })
        }

        fn download_release_entry(
            &self,
            _: &velopack::VelopackAsset,
            local_file: &Path,
            _: Option<std::sync::mpsc::Sender<i16>>,
        ) -> Result<(), velopack::Error> {
            fs::write(local_file, &self.body)?;
            Ok(())
        }
    }

    /// `dir` を導入先に見立てた UpdateManager（版 1.0.0。Update.exe は印の内容）。
    fn test_manager(dir: &Path, source: MockSource) -> UpdateManager {
        fs::write(dir.join("Update.exe"), "original updater").unwrap();
        fs::write(
            dir.join("sq.version"),
            "<?xml version=\"1.0\"?><package><metadata><id>ScripturaTest</id><version>1.0.0</version><mainExe>scriptura.exe</mainExe><channel>win</channel></metadata></package>",
        )
        .unwrap();
        fs::create_dir_all(dir.join("packages")).unwrap();
        UpdateManager::new_boxed(wrap(source), None, Some(test_config(dir))).unwrap()
    }

    fn test_config(dir: &Path) -> velopack::locator::VelopackLocatorConfig {
        velopack::locator::VelopackLocatorConfig {
            RootAppDir: dir.to_path_buf(),
            UpdateExePath: dir.join("Update.exe"),
            PackagesDir: dir.join("packages"),
            ManifestPath: dir.join("sq.version"),
            CurrentBinaryDir: dir.to_path_buf(),
            IsPortable: true,
        }
    }

    fn wrap(mock: MockSource) -> Box<dyn UpdateSource> {
        let copy = MockSource {
            assets: mock.assets.clone(),
            body: mock.body.clone(),
        };
        Box::new(source::GuardedSource::new(
            Box::new(mock),
            Box::new(copy),
            source::verify_download,
        ))
    }

    /// 署名の検証を通したことにする（未署名のダミーで、取得の他の経路を確かめる）。
    fn accept(_: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn fetch_in(manager: &UpdateManager, dir: &Path) -> Result<CheckOutcome, FetchError> {
        check_and_download(manager, &dir.join("packages"))
    }

    const NAME: &str = "ScripturaTest-1.0.1-full.nupkg";

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn an_unsigned_download_is_never_kept_nor_allowed_to_replace_the_updater() {
        let dir = scratch();
        let body = dummy_package("1.0.1");
        let assets = vec![asset(&dir, NAME, "Full", &body)];
        let manager = test_manager(&dir, MockSource { assets, body });
        let result = fetch_in(&manager, &dir);
        assert!(
            matches!(result, Err(FetchError::Untrusted(_))),
            "{result:?}"
        );
        assert_eq!(install_without_pending(&result), PanelInstall::Untrusted);
        // 確定した nupkg も、取得途中のファイルも残さない。
        assert!(!dir.join("packages").join(NAME).exists());
        assert!(
            !dir.join("packages")
                .join(NAME)
                .with_extension("partial")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(dir.join("Update.exe")).unwrap(),
            "original updater"
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// 署名の検査の読み手と Velopack の読み手で名前が食い違う nupkg は、署名を見る前に拒否し、
    /// `Update.exe` を置き換えさせない。
    #[test]
    fn a_package_whose_entry_names_differ_between_readers_never_replaces_the_updater() {
        let dir = scratch();
        let nuspec = "<?xml version=\"1.0\"?><package><metadata><id>ScripturaTest</id><version>1.0.1</version><mainExe>scriptura.exe</mainExe><channel>win</channel></metadata></package>";
        let body = trust::test_zip::build(&[
            ("ScripturaTest.nuspec", nuspec, &[]),
            ("lib/app/scriptura.exe", "main", &[]),
            (
                "lib/app/notes.txt",
                "payload",
                &["lib/app/notes.dat", "lib/app/Squirrel.exe"],
            ),
        ]);
        let assets = vec![asset(&dir, NAME, "Full", &body)];
        let source = || MockSource {
            assets: assets.clone(),
            body: body.clone(),
        };
        test_manager(&dir, source());
        let guarded = source::GuardedSource::new(Box::new(source()), Box::new(source()), |path| {
            trust::open_package(path).map(|_| ())
        });
        let manager =
            UpdateManager::new_boxed(Box::new(guarded), None, Some(test_config(&dir))).unwrap();
        let result = fetch_in(&manager, &dir);
        assert!(
            matches!(result, Err(FetchError::Untrusted(_))),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(dir.join("Update.exe")).unwrap(),
            "original updater"
        );
        assert!(!dir.join("packages").join(NAME).exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_feed_with_delta_or_path_like_entries_is_refused() {
        let body = dummy_package("1.0.1");
        for (name, kind) in [
            ("../ScripturaTest-1.0.1-full.nupkg", "Full"),
            (r"..\ScripturaTest-1.0.1-full.nupkg", "Full"),
            ("sub/ScripturaTest-1.0.1-full.nupkg", "Full"),
            ("C:ScripturaTest-1.0.1-full.nupkg", "Full"),
            ("..", "Full"),
            ("", "Full"),
            ("ScripturaTest-1.0.1-delta.nupkg", "Delta"),
        ] {
            let dir = scratch();
            let mut assets = vec![asset(&dir, NAME, "Full", &body)];
            assets.push(asset(&dir, name, kind, &body));
            let manager = test_manager(
                &dir,
                MockSource {
                    assets,
                    body: body.clone(),
                },
            );
            let result = fetch_in(&manager, &dir);
            assert!(
                matches!(result, Err(FetchError::Failed(_))),
                "{name} {kind}: {result:?}"
            );
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_silent_server_does_not_block_the_update_source() {
        // 接続は受け付けるが応答しないサーバー。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (done, wait) = std::sync::mpsc::channel();
        let dir = scratch();
        let target = dir.join("download.partial");
        std::thread::spawn(move || {
            let limit = Duration::from_millis(500);
            let source = source::GuardedSource::http(&url, limit, limit);
            let feed = source.get_release_feed("win", &Default::default(), "id");
            let package = source.download_release_entry(
                &velopack::VelopackAsset {
                    FileName: NAME.into(),
                    ..Default::default()
                },
                &target,
                None,
            );
            let _ = done.send((feed.is_err(), package.is_err()));
        });
        let outcome = wait.recv_timeout(Duration::from_secs(30));
        drop(listener);
        assert_eq!(outcome, Ok((true, true)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn finding_a_new_version_on_the_panel_does_not_delay_the_automatic_download() {
        let dir = scratch();
        let found = UpdateCheck::UpdateAvailable(Box::default());
        assert!(matches!(
            finish_panel_check(&dir, Ok(found)),
            PanelCheck::Available(_)
        ));
        assert!(should_check(&load_settings(&dir), now_unix()));
        assert_eq!(
            finish_panel_check(&dir, Ok(UpdateCheck::NoUpdateAvailable)),
            PanelCheck::UpToDate
        );
        assert!(load_settings(&dir).last_checked_at.is_some());
        assert_eq!(
            finish_panel_check(&dir, Err("offline".into())),
            PanelCheck::Failed
        );
        assert!(load_settings(&dir).last_failed_at.is_some());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_download_that_leaves_nothing_pending_is_not_reported_as_up_to_date() {
        assert_eq!(
            install_without_pending(&Ok(CheckOutcome::Downloaded("1.0.1".into()))),
            PanelInstall::Failed
        );
        assert_eq!(
            install_without_pending(&Ok(CheckOutcome::UpToDate)),
            PanelInstall::UpToDate
        );
    }

    #[test]
    fn a_broken_downloaded_package_is_fetched_again() {
        let dir = scratch();
        let body = dummy_package("1.0.1");
        let assets = vec![asset(&dir, NAME, "Full", &body)];
        // 署名の検証は別のテストで確かめるので、ここでは通す。
        let source = source::GuardedSource::new(
            Box::new(MockSource {
                assets: assets.clone(),
                body: body.clone(),
            }),
            Box::new(MockSource {
                assets: assets.clone(),
                body: body.clone(),
            }),
            accept,
        );
        drop(test_manager(
            &dir,
            MockSource {
                assets,
                body: body.clone(),
            },
        ));
        let config = test_config(&dir);
        let manager = UpdateManager::new_boxed(Box::new(source), None, Some(config)).unwrap();
        let file = dir.join("packages").join(NAME);
        // 途中で切れた確定済みのファイルと、大きさは同じで中身が違うファイル。
        let mut flipped = body.clone();
        flipped[body.len() / 2] ^= 1;
        for broken in [body[..body.len() / 2].to_vec(), flipped] {
            fs::write(&file, broken).unwrap();
            fetch_in(&manager, &dir).unwrap();
            assert_eq!(fs::read(&file).unwrap(), body);
            assert!(manager.get_update_pending_restart().is_some());
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn outcomes_report_stable_status_codes() {
        assert_eq!(
            ApplyOutcome::NothingPending.to_json()["status"],
            "nothingPending"
        );
        assert_eq!(ApplyOutcome::Busy(vec![1, 2]).to_json()["processes"], 2);
        assert_eq!(
            ApplyOutcome::Applied("9.0.1".into()).to_json()["version"],
            "9.0.1"
        );
        assert_eq!(ApplyOutcome::Untrusted("x".into()).exit_code(), 2);
        assert_eq!(ApplyOutcome::Disabled.exit_code(), 0);
        assert_eq!(
            ApplyOutcome::Unmanaged.to_json(),
            json!({"status":"unmanaged"})
        );
    }
}
