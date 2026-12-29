// askama のテンプレート構造体と、表示用の小さな補助。
//
// テンプレートは crate 直下の `templates/ui/`（askama の既定の置き場）。HTML は askama の自動エスケープを
// 通すので、利用者の文面・パッチ本文・エラー文に `<script>` が入っていてもそのまま文字として表示される。
// `|safe` は使わない。CSP（default-src 'self'）に合わせ、style 属性・on* 属性・インライン script も書かない。
//
// 値はなるべく表示用の文字列に整えてから渡す（テンプレート側の分岐を減らし、型の取り違えを避ける）。
use std::sync::LazyLock;

use askama::Template;
use regex::Regex;

/// 直前の操作の結果の通知。
pub struct Flash {
    pub text: &'static str,
    /// 状態クラス（`status-ok` / `status-warn`）。何も変わらなかった通知は空（中立）。
    pub class: &'static str,
}

/// 全画面共通の枠の値。
pub struct Layout {
    pub title: String,
    /// 現在の画面（ナビゲーションの強調に使う）。
    pub nav: &'static str,
    /// 全フォームに埋め込む CSRF トークン。
    pub csrf: String,
    /// 直前の操作の結果（固定文言だけ。URL の値をそのまま出さない）。
    pub flash: Option<Flash>,
    /// 設定ファイルが壊れているときの注意（先頭行だけ）。
    pub broken: Option<String>,
    /// 常駐（`--tray`）か。フッターの文言を切り替える。
    pub resident: bool,
}

impl Layout {
    /// 見出しの直後に出す「ここでできること」の 1 行（上の帯の行き先と同じ名前の画面だけ。エラー・確認・完了は無し）。
    pub fn lead(&self) -> Option<&'static str> {
        Some(match self.nav {
            "overview" => crate::t!("ui.lead.overview"),
            "repos" => crate::t!("ui.lead.repos"),
            "history" => crate::t!("ui.lead.history"),
            "watch" => crate::t!("ui.lead.watch"),
            "documents" => crate::t!("ui.lead.documents"),
            "worker" => crate::t!("ui.lead.worker"),
            "app" => crate::t!("ui.lead.app"),
            "doctor" => crate::t!("ui.lead.doctor"),
            "settings_history" => crate::t!("ui.lead.settings_history"),
            _ => return None,
        })
    }
}

/// ホームの「次にやること」の 1 件。
#[derive(Clone, Debug)]
pub struct NextAction {
    pub label: String,
    pub href: String,
}

/// 資格情報らしい部分を伏せる。エンジン・git 由来の自由文（処理済み位置のエラー・publication・
/// run-now の結果・診断）に、`https://user:token@host/...` のような URL が混ざっても画面に出さない。
pub fn redact(text: &str) -> String {
    static USERINFO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b([a-z][a-z0-9+.\-]*://)[^/@\s]+@").unwrap());
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|sk-ant-[A-Za-z0-9_\-]{8,})")
            .unwrap()
    });
    let text = USERINFO.replace_all(text, "${1}***@");
    TOKENS.replace_all(&text, "***").into_owned()
}

/// 入力例のパス。書式は OS に合わせる（`name` が空なら開発フォルダー自体）。
pub fn example_path(name: &str) -> String {
    let (base, separator) = if cfg!(windows) {
        (r"D:\Dev", '\\')
    } else if cfg!(target_os = "macos") {
        ("/Users/you/Dev", '/')
    } else {
        ("/home/you/Dev", '/')
    };
    if name.is_empty() {
        base.to_string()
    } else {
        format!("{base}{separator}{name}")
    }
}

/// パスの末尾（フォルダー名）。一覧では短い名前で見分け、フルパスは title と小字で添える。区切りは `/` と `\` の両方。
pub fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// コミットの短縮表示（先頭 12 文字。DB の値は文字単位で切り、非 ASCII でもパニックさせない）。
pub fn short_sha(sha: &str) -> String {
    sha.chars().take(12).collect()
}

/// 表示用の時刻（サーバー機のローカルタイムゾーン。`YYYY-MM-DD HH:MM`）。RFC 3339 として読めない文字列は
/// そのまま返す（表示だけの整形で、保存形式・CLI の JSON は変えない）。管理画面は 127.0.0.1 なので、
/// ブラウザーと同じ時計になる。
pub fn local_time(raw: &str) -> String {
    format_time_in(raw, &jiff::tz::TimeZone::system(), false)
}

/// `local_time` の秒つき（`YYYY-MM-DD HH:MM:SS`）。履歴・進行状況のように秒まで要る箇所向け。
pub fn local_time_secs(raw: &str) -> String {
    format_time_in(raw, &jiff::tz::TimeZone::system(), true)
}

/// 時刻の整形の本体（タイムゾーンを引数に取り、テストで固定できる）。
pub(crate) fn format_time_in(raw: &str, tz: &jiff::tz::TimeZone, seconds: bool) -> String {
    let Some((time, leap)) = crate::config::parse_rfc3339(raw.trim()) else {
        return raw.to_string();
    };
    let at = tz.to_datetime(time);
    let mut out = at.strftime("%Y-%m-%d %H:%M").to_string();
    if seconds {
        out.push_str(&format!(":{:02}", at.second() + i8::from(leap)));
    }
    out
}

/// 直前の操作の結果の文言（`?msg=` のコード → 固定文言）。未知のコードは表示しない。
pub fn flash(code: Option<&str>) -> Option<Flash> {
    let code = code?;
    let text = match code {
        "saved" => crate::t!("ui.flash.saved"),
        "unchanged" => crate::t!("ui.flash.unchanged"),
        "restored" => crate::t!("ui.flash.restored"),
        "deleted" => crate::t!("ui.flash.deleted"),
        "created" => crate::t!("ui.flash.created"),
        "template" => crate::t!("ui.flash.template"),
        "update_settings" => crate::t!("ui.flash.update_settings"),
        "models_updated" => crate::t!("ui.flash.models_updated"),
        "models_failed" => crate::t!("ui.flash.models_failed"),
        "models_nokey" => crate::t!("ui.flash.models_nokey"),
        "models_busy" => crate::t!("ui.flash.models_busy"),
        _ => return None,
    };
    let class = match code {
        "unchanged" => "",
        "models_failed" | "models_nokey" | "models_busy" => "status-warn",
        _ => "status-ok",
    };
    Some(Flash { text, class })
}

/// 画面下部（フッター）の言語の選択欄の選択肢（先頭は「自動」。言語名はその言語自身の表記で、訳さない）。
pub fn language_choices() -> Vec<Choice> {
    let current = super::locale::current();
    let mut out = vec![Choice::new(
        "auto",
        crate::t!("ui.lang.auto"),
        current.preference.is_none(),
    )];
    out.extend(
        crate::locale::Language::ALL
            .into_iter()
            .map(|l| Choice::new(l.tag(), l.native_name(), current.preference == Some(l))),
    );
    out
}

/// テーマの明示選択（`<html data-theme>` に使う。None は属性を出さずブラウザーの設定に従う）。
pub fn theme() -> Option<&'static str> {
    super::locale::current_theme().map(super::locale::Theme::tag)
}

/// 下の帯のテーマ切り替えボタン（値・名前・選択中か）。
pub fn theme_choices() -> Vec<Choice> {
    let current = theme().unwrap_or("auto");
    [
        ("auto", crate::t!("ui.theme.auto")),
        ("light", crate::t!("ui.theme.light")),
        ("dark", crate::t!("ui.theme.dark")),
    ]
    .into_iter()
    .map(|(value, label)| Choice::new(value, label, value == current))
    .collect()
}

/// 現在の表示言語のタグ（`<html lang>` に使う）。
pub fn lang() -> &'static str {
    crate::locale::current().tag()
}

/// 選択肢 1 つ（select の option・チェックボックス）。
#[derive(Clone, Debug)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

impl Choice {
    pub fn new(value: impl Into<String>, label: impl Into<String>, selected: bool) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            selected,
        }
    }
}

/// hidden で引き継ぐ値。
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub value: String,
}

/// 差分 1 行（`class` は CSS のクラス名: add / del / same）。
#[derive(Clone, Debug)]
pub struct DiffLine {
    pub class: &'static str,
    pub text: String,
}

/// Cookie を持たない要求への拒否（401・403 など）の簡素なページ。ナビゲーションもフォームも持たない。
#[derive(Template)]
#[template(path = "ui/bare.html")]
pub struct BarePage<'a> {
    pub title: &'a str,
    pub message: &'a str,
}

/// 文言の `` `…` `` をコード片として分ける（`(コードか, 文字列)` の並び。閉じていない `` ` `` はそのまま文字にする）。
pub fn code_spans(message: &str) -> Vec<(bool, String)> {
    let parts: Vec<&str> = message.split('`').collect();
    if parts.len().is_multiple_of(2) {
        return vec![(false, message.to_string())];
    }
    parts
        .into_iter()
        .enumerate()
        .filter(|(_, p)| !p.is_empty())
        .map(|(i, p)| (i % 2 == 1, p.to_string()))
        .collect()
}

/// 拒否ページの HTML（描画に失敗したら固定の短い文字列）。
pub fn bare_page(title: &str, message: &str) -> axum::response::Html<String> {
    axum::response::Html(
        BarePage { title, message }
            .render()
            .unwrap_or_else(|_| "Scriptura".into()),
    )
}

#[derive(Template)]
#[template(path = "ui/error.html")]
pub struct ErrorPage {
    pub layout: Layout,
    pub status: u16,
    pub message: String,
    pub back: String,
}

#[derive(Template)]
#[template(path = "ui/confirm.html")]
pub struct ConfirmPage {
    pub layout: Layout,
    pub action: String,
    pub dangers: Vec<DangerLine>,
    pub fields: Vec<Field>,
    pub nonce: String,
    pub back: String,
}

/// 確認画面の危険 1 行。括弧の補足より前（操作と対象のパス）を強調し、補足は通常の太さにする。
/// 文言は変えず、先頭側を `\` と `/` の後で折り返せる断片に分けるだけ（長いパスが語の途中で折れないように）。
pub struct DangerLine {
    pub lead: Vec<String>,
    pub note: String,
}

impl DangerLine {
    pub fn new(text: &str) -> Self {
        let (lead, note) = text.split_at(note_start(text));
        let mut parts = Vec::new();
        let mut cur = String::new();
        for c in lead.chars() {
            cur.push(c);
            if c == '\\' || c == '/' {
                parts.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
        Self {
            lead: parts,
            note: note.to_string(),
        }
    }
}

/// 補足の開始位置。閉じ括弧で終わる文は、対応する開き括弧を深さを数えて後ろから探す（パスに括弧があっても
/// 途中で切らない）。それ以外と、対応が取れない文は、最初の開き括弧。
fn note_start(text: &str) -> usize {
    if text.ends_with([')', '）']) {
        let mut depth = 0usize;
        for (i, c) in text.char_indices().rev() {
            match c {
                ')' | '）' => depth += 1,
                '(' | '（' => {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
                _ => {}
            }
        }
    }
    text.find(['（', '(']).unwrap_or(text.len())
}

#[derive(Template)]
#[template(path = "ui/done.html")]
pub struct DonePage {
    pub layout: Layout,
}

/// 状態 DB にあり、監視範囲内にあるリポジトリ 1 件の要約。
#[derive(Clone, Debug)]
pub struct RepoRow {
    /// 状態 DB のキー（正規化済みの実パス）。
    pub root: String,
    /// フォルダー名（root の末尾）。
    pub name: String,
    /// 詳細（`/repos/view?root=…`）へのリンク。
    pub href: String,
    /// 除外されているか（一時停止の代わり）。
    pub excluded: bool,
    /// 状態のバッジ（稼働中・除外中）の文言と見た目の class。
    pub status_label: String,
    pub status_class: &'static str,
    /// 最近の保守（無ければ None）。
    pub last: Option<RunView>,
}

/// 監視フォルダー 1 件。
#[derive(Clone, Debug)]
pub struct WatchFolder {
    pub path: String,
    /// フォルダーが実在しないか（走査はしないので、見つからなくても設定には残る）。
    pub missing: bool,
}

/// ホーム: 警告 → 最近の保守（新しい順 5 件）+ リポジトリ一覧。
#[derive(Template)]
#[template(path = "ui/overview.html")]
pub struct OverviewPage {
    pub layout: Layout,
    pub repos: Vec<RepoRow>,
    /// 監視フォルダーが 1 つも無い（何もしない状態。追加を案内する）。
    pub watch_empty: bool,
    pub warnings: Vec<String>,
    /// 監視フォルダーがあるときの注意（自動で commit・push する。無ければ空）。
    pub active_note: String,
    /// 最近の保守（保守履歴の新しい順 5 件）。
    pub recent_runs: Vec<RunView>,
    /// 「実行中」パネル（ページを開いた時点の状態）。
    pub activity: ActivityView,
    /// 「次にやること」（既存のデータだけから作る。無ければ空）。
    pub next: Vec<NextAction>,
}

/// 「実行中」の保守 1 件の表示用の行（コマンド行・ヘッド・リモートなどは持たない）。
#[derive(Clone, Debug)]
pub struct ActivityItem {
    pub repo_name: String,
    /// title に出す絶対パス。
    pub repo_root: String,
    /// 既知で監視範囲内なら、そのリポジトリの詳細へのリンク。
    pub repo_href: Option<String>,
    pub origin: String,
    pub phase: String,
    pub started_at: u64,
    pub deadline_at: Option<u64>,
    /// 取得時点の経過（`H:MM:SS` / `M:SS`）。JS が 1 秒ごとに進める。
    pub elapsed: String,
    /// worker の期限までの残り（期限があるときだけ意味を持つ）。
    pub remaining: String,
    pub pid: u32,
    pub worker_pid: Option<u32>,
}

/// Scriptura のプロセス 1 件。
#[derive(Clone, Debug)]
pub struct ProcItem {
    pub pid: u32,
    /// 開始時刻（RFC 3339。`time_secs.html` が整形する）。
    pub started: String,
    pub kind: String,
}

/// 保守待ちの列の 1 行（読み取り専用の表示。パス以外の登録内容は出さない）。
#[derive(Clone, Debug)]
pub struct QueueItem {
    pub repo_name: String,
    pub repo_root: String,
    pub repo_href: Option<String>,
    /// 登録時刻（RFC 3339。`time_secs.html` が整形する）。
    pub enqueued: String,
    /// 待っている hook が生きているか。
    pub waiter_alive: bool,
    pub attempts: u32,
    pub last_message: Option<String>,
}

/// 「実行中」パネルの内容。`/` と `/activity` が同じ include で描く。
#[derive(Clone, Debug, Default)]
pub struct ActivityView {
    /// 保守待ちの列（古い順）。
    pub queue: Vec<QueueItem>,
    /// サーバーの現在時刻（UNIX 秒。JS が経過・残りの補正に使う）。
    pub now: u64,
    pub items: Vec<ActivityItem>,
    pub processes: Vec<ProcItem>,
    /// プロセスの列挙に失敗したか。
    pub process_error: bool,
    /// 最新の保守履歴の識別値（変われば履歴が増えた・更新された。無ければ空）。JS が「最近の保守」の取り直しに使う。
    pub runs_latest: String,
}

/// 経過・残りの表示（1 時間以上は `H:MM:SS`、それ未満は `M:SS`）。assets/ui/app.js の `clock` と同じ形。
pub fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `GET /activity` の断片（`runs` があるときは「最近の保守」も載せる）。
#[derive(Template)]
#[template(path = "ui/activity.html")]
pub struct ActivityFragment {
    pub activity: ActivityView,
    pub show_runs: bool,
    pub recent_runs: Vec<RunView>,
}

/// 設定 › アプリ: アプリの更新・版と導入の形・設定ファイルの場所と状態。
#[derive(Template)]
#[template(path = "ui/app.html")]
pub struct AppPage {
    pub layout: Layout,
    pub version: String,
    /// 導入の形の表示（Setup 版・単独導入済み・プラグイン／開発ビルド）。
    pub install_label: &'static str,
    /// 単独 `install` の案内を控えめに添えるか（どの導入の形でもないときだけ）。
    pub install_hint: bool,
    pub config_path: String,
    pub config_state: String,
    /// 「アプリの更新」パネル。
    pub updates: UpdatePanel,
}

/// 「アプリ」画面の「アプリの更新」パネルの表示内容（読み取りだけで作る）。
#[derive(Clone, Debug)]
pub struct UpdatePanel {
    /// Setup 版か（そうでなければ、注意の文だけを出す）。
    pub managed: bool,
    /// 自動更新（`auto_update`）。
    pub auto_update: bool,
    /// ログオン時の常駐に対応する OS か（Windows・macOS）。対応外ではチェックボックスを出さない。
    pub tray_supported: bool,
    /// ログオン時の常駐（`tray_autostart`。既定 ON）。
    pub tray_autostart: bool,
}

/// 更新の操作（確認・インストール）の結果の画面（JavaScript が無い環境でフォームを送ったとき）。
#[derive(Template)]
#[template(path = "ui/update_result.html")]
pub struct UpdateResultPage {
    pub layout: Layout,
    pub message: String,
}

/// 監視の範囲: 監視フォルダー・除外・対象ブランチ・Web サイトの指定。
#[derive(Template)]
#[template(path = "ui/watch.html")]
pub struct WatchPage {
    pub layout: Layout,
    pub revision: String,
    /// 監視フォルダー・除外（絶対パス）。
    pub folders: Vec<WatchFolder>,
    pub exclude: Vec<String>,
    /// 対象ブランチの入力欄の値（設定ファイル上の値。空は既定）と、実効の対象ブランチ。
    pub branches: String,
    pub effective_branches: String,
    /// Web サイトとして指定したリポジトリのルート（`sites`）。
    pub sites: Vec<String>,
}

/// リポジトリ: 状態 DB にある既知のリポジトリの一覧だけ（範囲の編集は「監視の範囲」）。
#[derive(Template)]
#[template(path = "ui/repos.html")]
pub struct ReposPage {
    pub layout: Layout,
    /// 状態 DB にあり、監視範囲内のリポジトリ。
    pub repos: Vec<RepoRow>,
}

/// 種類 1 件のリポジトリでの状態（docs list と同じ情報）。
#[derive(Clone, Debug)]
pub struct KindStatus {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// CHANGELOG だけ: Web サイトの指定で作らず、追跡済みなら削除する。
    pub site: bool,
    pub files: Vec<String>,
    pub template: String,
    pub last_done: String,
}

#[derive(Clone, Debug)]
pub struct CursorRow {
    pub upstream: String,
    pub updated_at: String,
    pub pushed_commit: String,
    pub error: String,
}

#[derive(Clone, Debug)]
pub struct EventRow {
    pub at: String,
    pub phase: String,
    /// 段階の表示名（知らない値は空）。
    pub phase_label: String,
    pub error: String,
    pub warning: String,
}

#[derive(Template)]
#[template(path = "ui/repo.html")]
pub struct RepoPage {
    pub layout: Layout,
    pub revision: String,
    pub repo: RepoRow,
    /// 実効の対象ブランチ（監視範囲の設定）。
    pub effective_branches: String,
    /// 親フォルダーの除外で対象外のとき、その除外のパス（再開では外せない。無ければ空）。
    pub excluded_by: String,
    /// Web サイトの指定の一覧にある。
    pub site_listed: bool,
    pub kinds: Vec<KindStatus>,
    pub kinds_error: String,
    pub cursors: Vec<CursorRow>,
    pub publication: Option<EventRow>,
    pub events: Vec<EventRow>,
    /// 内部情報（処理済み位置・publication）にエラー・警告があるか（あれば折りたたみを開く）。
    pub internal_open: bool,
    /// 最近の保守（保守履歴の新しい順 5 件）。
    pub recent_runs: Vec<RunView>,
    /// このリポジトリの保守履歴への絞り込みリンク。
    pub runs_href: String,
}

/// 保守履歴 1 行の表示用の値（文言は表示言語で作る。自由文は伏せ済み）。
#[derive(Clone, Debug)]
pub struct RunView {
    pub time: String,
    pub attempts: i64,
    pub repo_label: String,
    /// リポジトリのフォルダー名（`repo_label` はフルパス）。
    pub repo_name: String,
    /// 既知で監視範囲内なら、そのリポジトリの詳細へのリンク。
    pub repo_href: Option<String>,
    pub origin: String,
    pub kinds: String,
    pub outcome: String,
    pub outcome_class: &'static str,
    pub documents: Vec<String>,
    pub range: String,
    pub result_short: String,
    pub message: String,
}

#[derive(Template)]
#[template(path = "ui/runs.html")]
pub struct RunsPage {
    pub layout: Layout,
    pub rows: Vec<RunView>,
    /// 絞り込みの選択肢（先頭は「すべて」）。
    pub repos: Vec<Choice>,
    /// 「要対応だけ」に絞っているか。
    pub attention: bool,
    /// 古い方へのリンク（無ければ最後のページ）。
    pub next_href: Option<String>,
}

#[derive(Template)]
#[template(path = "ui/job.html")]
pub struct JobPage {
    pub layout: Layout,
    pub id: u64,
    pub root: String,
    /// 戻り先（リポジトリの詳細）。
    pub back: String,
    pub started: String,
    pub status: JobStatus,
}

/// 実行状況の段階の 1 つ（横並びのタイムラインの 1 項目）。
#[derive(Clone, Debug)]
pub struct JobStep {
    pub label: String,
    /// `done` / `current` / `pending` / `failed`。
    pub state: &'static str,
    /// 状態の読み上げ用の文言。
    pub state_label: String,
    /// push まで進んだ（完了時だけ短く強調する）。
    pub pushed: bool,
}

/// 実行状況の更新される部分（ページに埋め込み、`GET /jobs/{id}/status` の断片でも返す）。
#[derive(Clone, Debug)]
pub struct JobStatus {
    pub running: bool,
    pub ok: bool,
    pub message: String,
    /// サーバーの現在時刻（UNIX 秒。JS が経過の補正に使う）。
    pub now: u64,
    pub started_at: u64,
    /// 現在の段階に入った時刻（実行中で記録が見つかったときだけ）。
    pub stage_at: Option<u64>,
    /// 実行中は取得時点の経過、完了後は所要時間（`H:MM:SS` / `M:SS`）。
    pub elapsed: String,
    pub stage_elapsed: String,
    /// 段階が変わったかを JS が見分ける印（`worker` など。完了は `done` / `failed`）。
    pub stage_key: String,
    /// 段階の変化として読み上げる文言。
    pub announce: String,
    pub steps: Vec<JobStep>,
}

#[derive(Template)]
#[template(path = "ui/job_body.html")]
pub struct JobFragment {
    pub status: JobStatus,
}

#[derive(Clone, Debug)]
pub struct KindRow {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    /// 表の末尾の「新しい種類」の行（id の欄があり、初期値を入れてある）。
    pub is_new: bool,
    /// 「詳細設定」を開いて描く（`?open=<id>`）。
    pub open: bool,
    pub limits: String,
    /// 全体の言語（`[defaults].language`）が設定されている（種類ごとの言語より優先する）。
    pub global_language: bool,
    pub template: String,
    pub customized: bool,
    /// 実効値の要約（組み込みの既定に設定を重ねた結果。読み取り専用）。
    pub resolved: Vec<Field>,
    /// テンプレートの中身の編集欄（テンプレートが `templates/` のファイルを指す種類だけ）。
    pub editor: Option<TemplateEditor>,
    /// 一覧で編集する全項目（設定ファイル上の値）。
    pub form: KindForm,
}

/// 「設定 › 文書」タブ。上段は「すべての文書に共通の設定」（既定の対象・言語・共通の指示・除外。
/// 1 フォーム・版つきの 1 回の保存）、下段は種類の一覧。
#[derive(Template)]
#[template(path = "ui/documents.html")]
pub struct DocumentsPage {
    pub layout: Layout,
    pub revision: String,
    pub documents: Vec<Choice>,
    pub languages: Vec<Choice>,
    pub ph_no_limit: String,
    pub instructions: String,
    pub instructions_max: usize,
    pub guidance_max: usize,
    pub exclude: String,
    pub kinds: Vec<KindRow>,
    pub template_max: u64,
    /// 「文書の種類」タブを選んでいる（false は「すべての文書に共通の設定」）。
    pub kinds_tab: bool,
    pub common_url: &'static str,
    pub kinds_url: &'static str,
}

/// 種類の編集フォームの値（設定ファイル上の値。空欄は「既定に従う」）。
#[derive(Clone, Debug, Default)]
pub struct KindForm {
    pub is_changelog: bool,
    pub guidance: String,
    pub paths: String,
    pub create_if_missing: Vec<Choice>,
    pub template_file: String,
    pub instructions: String,
    pub required_headings: String,
    pub split_dir: String,
    /// 文書を書く言語（先頭は「既存の文書に従う」で値が空）。
    pub language: Vec<Choice>,
    /// 文字数・バイト数の上限（空欄は上限なし）。
    pub max_chars: String,
    pub max_bytes: String,
    /// 分割を許すか（設定の値、無ければ種類の既定）。
    pub allow_split: bool,
    /// 早めの分割を提案し始める上限の割合（先頭の「既定」は値が空）。
    pub split_hint_percent: Vec<Choice>,
    pub timing_when: Vec<Choice>,
    pub timing_paths: String,
    pub timing_min_interval: String,
    pub cl_format: Vec<Choice>,
    pub cl_release_tag: String,
    pub cl_on_release: Vec<Choice>,
    pub cl_backfill: Vec<Choice>,
    pub cl_backfill_max_releases: String,
    pub cl_backfill_max_commits: String,
    pub cl_skip_sites: Vec<Choice>,
    /// 空欄（既定に従う）の入力欄に出す既定値の説明（値は入れない）。
    pub ph_none: String,
    pub ph_split_dir: String,
    pub ph_min_interval: String,
    pub ph_template_file: String,
    pub ph_release_tag: String,
    pub ph_backfill_releases: String,
    pub ph_backfill_commits: String,
}

/// テンプレートファイルの編集欄。
#[derive(Clone, Debug)]
pub struct TemplateEditor {
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub content: String,
    pub problem: String,
}

#[derive(Template)]
#[template(path = "ui/worker.html")]
pub struct WorkerPage {
    pub layout: Layout,
    pub revision: String,
    /// モデル名の選択肢（固定の一覧 + 取得済みの一覧 + 一覧に無い現在値）。
    pub models: Vec<Choice>,
    pub efforts: Vec<Choice>,
    /// 一覧の更新ボタンを押せるか（環境変数のキーがあるときだけ）。
    pub can_refresh: bool,
    pub models_note: String,
    pub timeout_secs: String,
    pub timeout_min: u64,
    pub timeout_max: u64,
    pub permission: Vec<Choice>,
    pub claude_path: String,
    pub claude_state: String,
    /// 指定した claude が見つからないとき（「詳細」を開いて知らせる）。
    pub claude_problem: bool,
}

#[derive(Clone, Debug)]
pub struct DoctorRow {
    pub id: String,
    /// `ok` / `warn` / `fail`（見た目の class 用）。
    pub status: String,
    /// 表示言語の状態の文言。
    pub status_label: String,
    pub detail: String,
}

impl DoctorRow {
    /// 状態クラス。`status-ok` / `status-warn` / `status-fail` だけで、情報（中立）には付けない。
    pub fn badge_class(&self) -> &'static str {
        match self.status.as_str() {
            "ok" => "status-ok",
            "warn" => "status-warn",
            "fail" => "status-fail",
            _ => "",
        }
    }
}

#[derive(Template)]
#[template(path = "ui/doctor.html")]
pub struct DoctorPage {
    pub layout: Layout,
    pub ok: bool,
    /// 見出しの状態クラス（status-ok / status-warn / status-fail）。
    pub overall: &'static str,
    /// 失敗 → 警告の順の項目。
    pub problems: Vec<DoctorRow>,
    /// 正常な項目（折りたたむ）。
    pub passed: Vec<DoctorRow>,
}

#[derive(Clone, Debug)]
pub struct HistoryRow {
    pub id: String,
    pub saved_at: String,
    pub revision: String,
    pub size: u64,
}

#[derive(Template)]
#[template(path = "ui/history.html")]
pub struct HistoryPage {
    pub layout: Layout,
    pub rows: Vec<HistoryRow>,
    pub error: String,
}

#[derive(Template)]
#[template(path = "ui/history_entry.html")]
pub struct HistoryEntryPage {
    pub layout: Layout,
    pub revision: String,
    pub id: String,
    pub state: String,
    pub restorable: bool,
    pub content: String,
    pub diff: Vec<DiffLine>,
}

impl RepoRow {
    /// 最近の保守が注意の要る結果（保留・棄却・失敗・結果不明）か。ホームの一覧はこれと除外中だけを出す。
    pub fn attention(&self) -> bool {
        self.last
            .as_ref()
            .is_some_and(|l| matches!(l.outcome_class, "status-warn" | "status-fail"))
    }
}

impl OverviewPage {
    /// ホームの一覧に出すリポジトリ（除外中か、要対応）の件数。
    pub fn attention_repos(&self) -> usize {
        self.repos
            .iter()
            .filter(|r| r.excluded || r.attention())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danger_note_is_the_trailing_parenthesis_group() {
        for (lead, note) in [
            ("Add D:/a (x86)/b to the folders ", "(a (nested) note)"),
            ("监视 D:/软件（旧）/库 ", "（说明）"),
            ("D:/a (x)/b を追加します", "（補足（入れ子）です）"),
            ("設定（bypass）にします", "（補足）"),
            // 閉じ括弧で終わらない文は、最初の括弧から後ろが補足。
            ("Run without checks ", "(bypass): it will no longer ask"),
            ("no parenthesis", ""),
            ("unbalanced", ")"),
        ] {
            let text = format!("{lead}{note}");
            let line = DangerLine::new(&text);
            // 「)」だけで開き括弧が無い文は、分けない。
            let want = if note == ")" {
                (text.clone(), String::new())
            } else {
                (lead.to_string(), note.to_string())
            };
            assert_eq!((line.lead.concat(), line.note), want);
        }
    }

    fn app_page(updates: UpdatePanel) -> String {
        AppPage {
            layout: Layout {
                title: "t".into(),
                nav: "app",
                csrf: "csrf-token".into(),
                flash: None,
                broken: None,
                resident: false,
            },
            version: "1.2.3".into(),
            install_label: "",
            install_hint: false,
            config_path: "c".into(),
            config_state: "s".into(),
            updates,
        }
        .render()
        .unwrap()
    }

    #[test]
    fn update_panel_shows_controls_only_for_the_setup_edition() {
        let managed = app_page(UpdatePanel {
            managed: true,
            auto_update: true,
            tray_supported: true,
            tray_autostart: false,
        });
        for expected in [
            "id=\"updates\"",
            "data-update-status",
            "role=\"status\"",
            "aria-live=\"polite\"",
            "data-update-check",
            "data-update-install",
            "action=\"/updates/check\"",
            "action=\"/updates/install\"",
            "action=\"/updates/settings\"",
            "name=\"has_tray\"",
        ] {
            assert!(managed.contains(expected), "{expected}");
        }
        // 操作（確認・インストール）を上に、自動更新などの設定を下に置く。
        assert!(managed.find("data-update-check") < managed.find("data-update-settings"));
        // パネルの全フォームに CSRF を埋め込む（check・install・settings の 3 つ）。
        let panel = &managed[managed.find("id=\"updates\"").unwrap()..];
        // フッター（言語の選択欄）は含めない。
        let panel = &panel[..panel.find("</main>").unwrap()];
        assert_eq!(panel.matches("value=\"csrf-token\"").count(), 3);
        // 自動更新は ON（checked）、常駐は OFF（checked なし）で、どちらも変更で送信する。
        assert!(
            Regex::new(r#"name="auto_update"[^>]* checked"#)
                .unwrap()
                .is_match(&managed)
        );
        assert!(
            !Regex::new(r#"name="tray_autostart"[^>]* checked"#)
                .unwrap()
                .is_match(&managed)
        );
        assert_eq!(panel.matches("data-autosubmit>").count(), 2);
        // インライン script・style・イベント属性は持たない（CSP が禁じる）。
        for forbidden in ["<script", "style=", " onclick=", " onchange=", " onsubmit="] {
            assert!(!panel.contains(forbidden), "{forbidden}");
        }
        // 常駐に対応しない OS では、常駐のチェックボックスを出さない。
        let linux = app_page(UpdatePanel {
            managed: true,
            auto_update: false,
            tray_supported: false,
            tray_autostart: false,
        });
        assert!(!linux.contains("tray_autostart") && !linux.contains("has_tray"));
        assert!(
            !Regex::new(r#"name="auto_update"[^>]* checked"#)
                .unwrap()
                .is_match(&linux)
        );
        // Setup 版でなければ、操作は出さない。
        let plain = app_page(UpdatePanel {
            managed: false,
            auto_update: true,
            tray_supported: true,
            tray_autostart: true,
        });
        assert!(plain.contains("id=\"updates\""));
        for absent in [
            "data-update-check",
            "data-update-install",
            "action=\"/updates/",
        ] {
            assert!(!plain.contains(absent), "{absent}");
        }
    }

    #[test]
    fn redact_hides_userinfo_and_tokens() {
        let t = redact(
            "push failed: https://user:s3cret@github.com/a/b.git ghp_ABCDEFGHIJKLMNOPQRSTUV",
        );
        assert!(!t.contains("s3cret"));
        assert!(!t.contains("ghp_ABCDEFGHIJ"));
        assert!(t.contains("https://***@github.com/a/b.git"));
    }
}
