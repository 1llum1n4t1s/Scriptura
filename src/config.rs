// 利用者設定（config.toml）の正本。
//
// 設計上の最重要点:
// - 設定は「利用者側の場所」（paths::config_file が返す、利用者のホーム配下または
//   SCRIPTURA_CONFIG が指す 1 ファイル）だけから読む。
// - リポジトリ内のファイル（.scriptura.toml や AGENTS.md 内の記述など）からの有効化は
//   一切読まない。他人のリポジトリを clone しただけで、そのリポジトリ自身が
//   「自動で push / 文書更新してよい」と宣言できてしまうと、機密流出や意図しない
//   push の経路になるため。有効化の権限は常に利用者本人の設定にだけ置く。
// - 安全側への倒し方: 壊れている・未知キー・新しい schema・範囲外の値のどれでも
//   「何もしない」に倒す。読み込みは panic せず `Loaded` で Missing / Invalid / Ok を区別する。
// - 対象は `[watch]`（監視するフォルダー・除外・対象ブランチ）で指定する。リポジトリ別の登録は持たない。
// - 旧形式（schema 1〜3）は読み込み時に schema 4 へ変換する。リポジトリの登録・自動登録の方針は
//   引き継がず（`watch.folders` は空）、defaults・kinds・worker など登録と無関係な部分は保つ。
// - 判定（`resolve`）は I/O を持たない純粋関数。ブランチと、正規化（canonicalize）済みの
//   `watch` は呼び出し側が用意して渡す（`Config::with_canonical_watch`）。
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::kinds::{self, ResolvedKind};
use crate::paths;

/// 現行の schema 版。保存は常にこの版で書く。これより新しい schema は解釈せず Invalid にする。
/// 1〜3・省略は旧形式（リポジトリの登録を持つ）で、読み込み時にこの版へ変換する（登録は引き継がない）。
pub const CURRENT_SCHEMA: u32 = 4;
/// 読み込める最小の schema 版（旧形式。キー省略時もこの版として読む）。
pub const MIN_SCHEMA: u32 = 1;
/// `watch.folders` と `watch.exclude` それぞれの最大件数。
pub const MAX_WATCH_PATHS: usize = 64;
/// `watch.branches` を省略（空）したときの対象ブランチ。
pub const DEFAULT_BRANCHES: [&str; 2] = ["main", "master"];
/// worker timeout の許容範囲（秒）。上限は hook の timeout（`maintenance::HOOK_TIMEOUT_SECS`、1800 秒）から
/// 公開の余裕（`maintenance::PUBLISH_RESERVE_SECS`、300 秒）を引いた値以下にする。hook がロックを待った時間は
/// worker の期限から差し引く（`maintenance::worker_budget`）。
pub const TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 60..=1500;

/// 既定で必ず除外する機密パターン。利用者の exclude はこれに「加算」される（置換はできない）。
pub const DEFAULT_SENSITIVE_PATTERNS: &[&str] = &[
    ".env*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_ed25519*",
    "**/secrets/**",
    // 実機検証で、Read(./**) だけだと .git/config を読めると分かったため追加。
    // remote の URL にトークンが埋め込まれている場合に漏れるのを防ぐ。
    ".git/config",
];

/// 保守対象の文書の種類。組み込み 4 種（AGENTS / DESIGN / README / CHANGELOG）と、
/// 利用者が `[kinds.<id>]` で定義するカスタム種類。
///
/// 設定ファイル上は文字列で表す。組み込みは文書名（"AGENTS.md" など。id の "agents" も読める）、
/// カスタムは id（`^[a-z][a-z0-9-]{0,31}$`）。書き出しは組み込み=文書名、カスタム=id なので、
/// schema 1 の設定の文面はそのまま往復する。
/// カスタム id が `[kinds.<id>]` で定義されているかは `Config::validate` が検査する。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Document {
    Agents,
    Design,
    Readme,
    Changelog,
    Custom(String),
}

impl Document {
    /// 旧既定の 3 種。意味を変えない（既定の対象・旧利用者の移行設定はこの 3 種のまま）。
    /// CHANGELOG はオプトインなので含めない。
    pub const ALL: [Document; 3] = [Document::Agents, Document::Design, Document::Readme];
    /// 組み込みの 4 種（CHANGELOG を含む）。
    pub const BUILTIN: [Document; 4] = [
        Document::Agents,
        Document::Design,
        Document::Readme,
        Document::Changelog,
    ];

    /// 種類の id（`[kinds.<id>]` のキー）。組み込みは小文字の固定名、カスタムは定義した id。
    pub fn id(&self) -> &str {
        match self {
            Document::Agents => "agents",
            Document::Design => "design",
            Document::Readme => "readme",
            Document::Changelog => "changelog",
            Document::Custom(id) => id,
        }
    }

    /// 表示・設定ファイル上の名前。組み込みは文書名（"AGENTS.md" など）、カスタムは id。
    pub fn name(&self) -> &str {
        match self {
            Document::Agents => "AGENTS.md",
            Document::Design => "DESIGN.md",
            Document::Readme => "README.md",
            Document::Changelog => "CHANGELOG.md",
            Document::Custom(id) => id,
        }
    }

    /// 従来の呼び名（`name` と同じ）。
    pub fn file_name(&self) -> &str {
        self.name()
    }

    pub fn is_builtin(&self) -> bool {
        !matches!(self, Document::Custom(_))
    }

    /// 組み込みの文書名または id（大文字小文字は区別しない）から組み込みの種類を引く。
    /// CLI の `--documents` が使う。カスタムは対象外。
    pub fn builtin_from_text(text: &str) -> Option<Document> {
        Document::BUILTIN
            .into_iter()
            .find(|d| d.name().eq_ignore_ascii_case(text) || d.id().eq_ignore_ascii_case(text))
    }
}

/// 種類の id として使えない予約語。管理画面の経路（`/kinds/new` は新規作成画面）と衝突するため、
/// その id の種類を作れても詳細画面・保存が新規作成の経路に吸われて開けなくなる。
/// 設定検証・CLI・画面がすべて `is_valid_kind_id` を通るので、ここで拒否すれば全経路に効く。
pub const RESERVED_KIND_IDS: &[&str] = &["new"];

/// カスタム id の形式（組み込み id と同じ字種・先頭は英小文字・32 文字まで・予約語以外）。
pub fn is_valid_kind_id(id: &str) -> bool {
    let mut chars = id.chars();
    !RESERVED_KIND_IDS.contains(&id)
        && id.len() <= 32
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl TryFrom<String> for Document {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        // 設定ファイルでは組み込みの文書名と id だけを読む（大文字小文字も厳密）。
        match text.as_str() {
            "AGENTS.md" | "agents" => Ok(Document::Agents),
            "DESIGN.md" | "design" => Ok(Document::Design),
            "README.md" | "readme" => Ok(Document::Readme),
            "CHANGELOG.md" | "changelog" => Ok(Document::Changelog),
            _ if is_valid_kind_id(&text) => Ok(Document::Custom(text)),
            _ => Err(crate::t!("config.document_invalid", text = text)),
        }
    }
}

impl From<Document> for String {
    fn from(d: Document) -> String {
        d.name().to_string()
    }
}

/// 種類のタイミング（`when`）。push=push のたび、release=リリース（タグ）が出たとき、
/// manual=run-now のときだけ。評価は `timing::due_kinds` が行う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Push,
    Release,
    Manual,
}

/// `[kinds.<id>.timing]`。全項目省略可。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Timing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// 今回の push 範囲の変更パスのどれかに一致したときだけ対象（glob）。省略時は条件なし。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// 前回完了からの最小間隔（時間、0..=720）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_interval_hours: Option<u32>,
}

/// CHANGELOG の形式。existing=既存の形式を踏襲、keep-a-changelog=新規作成時に標準形式を使う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangelogFormat {
    Existing,
    KeepAChangelog,
}

/// リリース時の扱い。promote=Unreleased の内容を版の節へ移す、ignore=何もしない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnRelease {
    Promote,
    Ignore,
}

/// 新規作成時に過去へ遡るか。`Tags`=タグ単位で遡る、`Off`（設定値 "none"）=遡らない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backfill {
    #[serde(rename = "tags")]
    Tags,
    #[serde(rename = "none")]
    Off,
}

/// `[kinds.changelog.changelog]`（changelog 専用）。全項目省略可。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ChangelogSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<ChangelogFormat>,
    /// リリースとみなすタグの glob（既定 "v*"）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_release: Option<OnRelease>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill: Option<Backfill>,
    /// 1..=50（既定 20）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill_max_releases: Option<u32>,
    /// 1..=1000（既定 300）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill_max_commits: Option<u32>,
    /// `sites` のリポジトリでは CHANGELOG を持たない（作らず、あれば消す）。キー無しは ON。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_sites: Option<bool>,
    /// Web サイトのリポジトリのルート（絶対パス）。自動判定はせず、この一覧との完全一致だけを見る。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
}

/// `[kinds.<id>]`。文書の種類ごとの設定。全項目省略可（組み込みは `kinds.rs` の既定で補う）。
/// 規則（組み込みに paths/guidance は書けない・カスタムは必須など）は `Config::validate` が検査する。
/// 設定は利用者の config.toml だけから読む（リポジトリ内ファイルは読まない）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KindSettings {
    /// カスタム種類の対象パス（1〜10 件）。組み込みには書けない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// 何を書く文書か（カスタムは必須・1000 字以内）。組み込みには書けない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
    /// 対象が無いとき新規作成してよいか（組み込み true／カスタム false）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_if_missing: Option<bool>,
    /// "builtin" / "none" / "templates/<名前>.md"（設定フォルダー配下）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// 追加の編集指示（2000 字以内）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// 文書の言語（"ja" など）。省略時は既存文書に従う。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 保守後に存在を検査する見出し（20 件以内）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_headings: Vec<String>,
    /// 上限を超える詳細を移してよい分割先ディレクトリ（既定は `docs/<id>`。上限を設定した種類だけで有効）。
    /// 1.0.5 以前はこの項目を読めない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_dir: Option<String>,
    /// 分割を許すか（省略時は README・CHANGELOG 以外で true。CHANGELOG には書けない）。
    /// false の種類は、既存の分割ファイル（明示の `split_dir`、無ければ `docs/<id>`）を親文書へ統合する。
    /// 1.0.21 以前はこの項目を読めない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_split: Option<bool>,
    /// 早めの分割の提案を始める、上限に対する割合（%）。0（提案しない）・50・60・70・80・90 のどれか。
    /// 省略時は 80。CHANGELOG には効かない。1.0.22 以前はこの項目を読めない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_hint_percent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
    /// changelog 専用の表。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changelog: Option<ChangelogSettings>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Restricted,
    Bypass,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Defaults {
    pub documents: Vec<Document>,
    pub exclude: Vec<String>,
    /// 全種類共通の追加編集指示（2000 字以内）。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    /// Scriptura が文書を書く言語（`ja` / `en` など）。全種類に共通で、未設定なら既存の文書の言語に従う
    /// （新規作成は日本語）。種類ごとの `language` より優先する。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 廃止した全体の上限。既存の設定を壊れ扱いにしないよう読み込むだけで使わず、
    /// `update_in` の保存で消す（上限は種類ごとの `max_chars` / `max_bytes` だけで決まる）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            documents: Document::ALL.to_vec(),
            exclude: Vec::new(),
            instructions: String::new(),
            language: None,
            max_chars: None,
            max_bytes: None,
        }
    }
}

/// `claude --effort` が受け付ける値（管理画面の選択肢。1 文字違いで worker が動かなくなるため固定表にする）。
/// 設定の検証（`validate`）は従来どおり「空でない・空白なし」だけで、保存済みの未知の値は壊れた設定にしない。
pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `claude --model` の別名（CLI が最新版に解決する）。管理画面のモデル選択の固定の一覧（取得できないときの
/// フォールバック）の前半。
pub const MODEL_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

/// 完全名の既定の版（固定の一覧の後半）。
pub const MODEL_DEFAULTS: [&str; 4] = [
    "claude-opus-5-6",
    "claude-sonnet-5-6",
    "claude-haiku-5-5",
    "claude-fable-5-2",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Worker {
    pub model: String,
    pub effort: String,
    pub timeout_secs: u64,
    pub permission: Permission,
    /// 空なら PATH から探す。指定する場合は絶対パス。
    pub claude_path: String,
}

impl Default for Worker {
    fn default() -> Self {
        Self {
            // 保守は小さな修正が中心でバックグラウンド実行のため、
            // 精度と使用量の釣り合いから Sonnet の medium を既定にする。
            model: "claude-sonnet-5-6".into(),
            effort: "medium".into(),
            timeout_secs: 1200,
            permission: Permission::Restricted,
            claude_path: String::new(),
        }
    }
}

/// 監視の範囲（`[watch]`）。hook が受け取ったリポジトリのルートが `folders` のいずれかの配下（一致を含む）で、
/// `exclude` の配下でなく、現在のブランチが `branches` に含まれるときだけ保守する。走査はしない。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Watch {
    /// 監視するフォルダー（絶対パス）。空なら何もしない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// 対象外にするフォルダー（絶対パス。配下を含む）。一時停止の代わり。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// 対象ブランチ。空なら `DEFAULT_BRANCHES`（main・master）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
}

impl Watch {
    /// 実効の対象ブランチ（空なら既定の main・master）。
    pub fn effective_branches(&self) -> Vec<String> {
        if self.branches.is_empty() {
            DEFAULT_BRANCHES.iter().map(|b| b.to_string()).collect()
        } else {
            self.branches.clone()
        }
    }

    /// `folders` と `exclude` を実在のパスへ正規化したもの（I/O あり。呼び出し側が `resolve` の前に行う）。
    /// 正規化できない監視フォルダー（存在しない・読めない）は落とす（一致なし）。除外は、正規化できなくても
    /// 入力の値のまま残す（落とすと除外が黙って外れ、保守する側に倒れるため）。
    pub fn canonicalized(&self) -> Self {
        let canonical =
            |p: &String| fs::canonicalize(p).map(|p| crate::maintenance::path_string(&p));
        Self {
            folders: self
                .folders
                .iter()
                .filter_map(|p| canonical(p).ok())
                .collect(),
            exclude: self
                .exclude
                .iter()
                .map(|p| canonical(p).unwrap_or_else(|_| p.clone()))
                .collect(),
            branches: self.branches.clone(),
        }
    }

    /// この範囲でリポジトリのルートとブランチを保守しない理由（保守するなら None）。I/O を持たない。
    /// `root` と各項目は、呼び出し側が正規化済みにしておく。
    pub fn skip_reason(&self, root: &Path, branch: &str, windows: bool) -> Option<SkipReason> {
        let root_key = normalize_root(&root.to_string_lossy(), windows);
        let within = |list: &[String]| {
            list.iter()
                .any(|base| is_within(&root_key, &normalize_root(base, windows)))
        };
        if !within(&self.folders) {
            Some(SkipReason::NotWatched)
        } else if within(&self.exclude) {
            Some(SkipReason::Excluded)
        } else if !self.effective_branches().iter().any(|b| b == branch) {
            Some(SkipReason::BranchNotAllowed)
        } else {
            None
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default)]
    pub worker: Worker,
    /// 監視の範囲。
    #[serde(default, skip_serializing_if = "Watch::is_default")]
    pub watch: Watch,
    /// 文書の種類ごとの設定（`[kinds.<id>]`）。キーは組み込み id かカスタム id。使うと schema 2。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, KindSettings>,
}

/// schema キーを省略したときの版。旧形式（schema 1）として読む。読み込みは変換の後に schema 4 を
/// 入れてから型へ変えるので、この既定値が最終的な値になることはない。
fn default_schema() -> u32 {
    MIN_SCHEMA
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: CURRENT_SCHEMA,
            defaults: Defaults::default(),
            worker: Worker::default(),
            watch: Watch::default(),
            kinds: BTreeMap::new(),
        }
    }
}

/// 新しく書く設定（`[kinds.agents]`・`[kinds.design]`）とカスタム種類の入力欄に入れる文字数の上限。
/// 読み込みの既定ではなく、書き込み時にだけ入る（キーが無い設定は上限なし）。
pub const NEW_KIND_MAX_CHARS: u64 = 3000;

impl Config {
    /// 設定ファイルが無いところへ新しく書くときの設定。AGENTS・DESIGN に 3000 文字の上限を書く。
    /// 読み込み（ファイルが無いときの解決）には使わない（そちらは上限なし）。
    pub fn initial() -> Self {
        let limited = || KindSettings {
            max_chars: Some(NEW_KIND_MAX_CHARS),
            ..KindSettings::default()
        };
        let mut config = Self::default();
        config.kinds.insert("agents".into(), limited());
        config.kinds.insert("design".into(), limited());
        config
    }

    /// `watch` の `folders` / `exclude` と CHANGELOG の `sites` を実在のパスへ正規化した設定
    /// （I/O あり）。`resolve` へ渡す前に呼ぶ。正規化できない `sites` は落とす（消さない側）。
    pub fn with_canonical_watch(&self) -> Self {
        let mut config = Self {
            watch: self.watch.canonicalized(),
            ..self.clone()
        };
        if let Some(c) = config
            .kinds
            .get_mut(Document::Changelog.id())
            .and_then(|k| k.changelog.as_mut())
        {
            c.sites = c
                .sites
                .iter()
                .filter_map(|p| fs::canonicalize(p).ok())
                .map(|p| crate::maintenance::path_string(&p))
                .collect();
        }
        config
    }

    /// CHANGELOG の詳細設定（`[kinds.changelog.changelog]`）。
    fn changelog_settings(&self) -> Option<&ChangelogSettings> {
        self.kinds
            .get(Document::Changelog.id())
            .and_then(|k| k.changelog.as_ref())
    }

    /// 値の範囲検証。読み込み時と保存前の両方で使う。
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_SCHEMA..=CURRENT_SCHEMA).contains(&self.schema) {
            return Err(crate::t!("config.schema_unsupported", schema = self.schema));
        }
        if self.defaults.documents.is_empty() {
            return Err(crate::t!("config.empty", field = "defaults.documents"));
        }
        check_globs("defaults.exclude", &self.defaults.exclude)?;
        kinds::validate_instructions("defaults.instructions", &self.defaults.instructions)?;
        if let Some(l) = &self.defaults.language
            && !kinds::valid_language(l)
        {
            return Err(crate::t!(
                "kinds.language_invalid",
                field = "defaults.language",
                value = l
            ));
        }
        kinds::validate_kinds(self)?;
        let w = &self.worker;
        if w.model.trim().is_empty() {
            return Err(crate::t!("config.empty", field = "worker.model"));
        }
        if w.effort.trim().is_empty() || w.effort.contains(char::is_whitespace) {
            return Err(crate::t!("config.invalid_value", field = "worker.effort"));
        }
        if !TIMEOUT_RANGE.contains(&w.timeout_secs) {
            return Err(crate::t!(
                "config.timeout_range",
                min = TIMEOUT_RANGE.start(),
                max = TIMEOUT_RANGE.end(),
                value = w.timeout_secs
            ));
        }
        if !w.claude_path.is_empty() && !Path::new(&w.claude_path).is_absolute() {
            return Err(crate::t!("config.claude_path_absolute").into());
        }
        validate_watch_paths("watch.folders", &self.watch.folders)?;
        validate_watch_paths("watch.exclude", &self.watch.exclude)?;
        if let Some(c) = self.changelog_settings() {
            validate_sites(&c.sites, &self.watch.folders)?;
        }
        if self.watch.branches.iter().any(|b| b.trim().is_empty()) {
            return Err(crate::t!(
                "config.branch_empty_name",
                field = "watch.branches"
            ));
        }
        // 対象に挙げたカスタム種類は `[kinds.<id>]` の定義が必須（定義が無いと何を書く文書か不明）。
        for doc in &self.defaults.documents {
            if let Document::Custom(id) = doc
                && !self.kinds.contains_key(id)
            {
                return Err(crate::t!(
                    "config.custom_undefined",
                    field = "defaults.documents",
                    id = id
                ));
            }
        }
        Ok(())
    }
}

/// `watch.folders` / `watch.exclude` の検証。絶対パス・空でない・正規化後に重複しない・最大 `MAX_WATCH_PATHS` 件。
fn validate_watch_paths(field: &str, list: &[String]) -> Result<(), String> {
    if list.len() > MAX_WATCH_PATHS {
        return Err(crate::t!(
            "config.watch_too_many",
            field = field,
            max = MAX_WATCH_PATHS
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (i, path) in list.iter().enumerate() {
        if path.trim().is_empty() {
            return Err(crate::t!("config.empty", field = format!("{field}[{i}]")));
        }
        if !Path::new(path).is_absolute() {
            return Err(crate::t!(
                "config.watch_not_absolute",
                field = field,
                value = path
            ));
        }
        if !seen.insert(normalize_root(path, cfg!(windows))) {
            return Err(crate::t!(
                "config.watch_duplicate",
                field = field,
                value = path
            ));
        }
    }
    Ok(())
}

/// CHANGELOG の `sites` の検証。監視フォルダーの規則に加え、監視フォルダーの祖先は拒否する
/// （監視フォルダー自体は、リポジトリを直接監視する利用者が指定するので許す）。
fn validate_sites(sites: &[String], folders: &[String]) -> Result<(), String> {
    const FIELD: &str = "kinds.changelog.changelog.sites";
    validate_watch_paths(FIELD, sites)?;
    for site in sites {
        let base = normalize_root(site, cfg!(windows));
        if folders.iter().any(|f| {
            let folder = normalize_root(f, cfg!(windows));
            folder != base && is_within(&folder, &base)
        }) {
            return Err(crate::t!(
                "config.site_covers_watch",
                field = FIELD,
                value = site
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_globs(field: &str, globs: &[String]) -> Result<(), String> {
    for g in globs {
        if g.trim().is_empty() {
            return Err(crate::t!("config.glob_empty", field = field));
        }
        // exclude は Claude Code の許可規則 `Read(<pattern>)` / `Edit(<pattern>)` へそのまま埋め込まれる。
        // `)` は規則を途中で閉じ、空白・制御文字は規則の区切り（`--disallowedTools` の空白区切りや
        // 改行）を壊すため、規則の意味を変えられるパターンは設定の時点で拒否する。
        if g.chars()
            .any(|c| c == ')' || c.is_whitespace() || c.is_control())
        {
            return Err(crate::t!("config.glob_chars", field = field));
        }
    }
    Ok(())
}

/// 読み込み結果。Invalid は「壊れている」ことを呼び出し側が表示できるよう理由を持つ。
/// どちらの異常系も呼び出し側は off として扱うこと。
// `Ok(Config)` を `Box` にすると、全呼び出し元（管理画面・テストを含む）のパターンが変わる。値は読み込みの
// たびに 1 つ作って短時間だけ持つので、サイズ差は許す。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Loaded {
    Missing,
    Invalid(String),
    Ok(Config),
}

/// 旧形式（schema 1〜3・省略）を schema 4 へ変換した内容の要約。ファイルを保存し直すまでは
/// 画面・status・doctor が「旧形式のまま」だと伝えるために使い、hook は保存できたときだけ通知する。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyNotice {
    /// 変換前の schema 版（キーが無かった設定は 1）。
    pub from_schema: u32,
    /// 引き継がずに捨てたリポジトリ登録の数。
    pub stopped: usize,
    /// 自動登録の方針（all / remote-owner）を捨てたか。
    pub policy_reset: bool,
}

impl LegacyNotice {
    /// 利用者へ知らせる変化（捨てた登録・方針）があるか。無ければ schema の書き換えだけ。
    pub fn changed_behavior(&self) -> bool {
        self.stopped > 0 || self.policy_reset
    }
}

/// 文字列から読む（I/O なし）。未知キー・新しい schema・範囲外は Invalid。旧形式は変換して返す。
pub fn parse(text: &str) -> Loaded {
    parse_with_notice(text).0
}

/// `parse` と、旧形式から変換したときの要約。
pub fn parse_with_notice(text: &str) -> (Loaded, Option<LegacyNotice>) {
    let invalid = |reason: String| (Loaded::Invalid(reason), None);
    let mut table: toml::Table = match toml::from_str(text) {
        Ok(t) => t,
        Err(e) => return invalid(crate::t!("config.toml_invalid", error = e)),
    };
    // 新しい版は未知キーを含むはずなので、厳密な型検証より先に schema だけ見て分かりやすく断る。
    let from_schema = match table.get("schema") {
        None => MIN_SCHEMA,
        Some(toml::Value::Integer(n))
            if (i64::from(MIN_SCHEMA)..=i64::from(CURRENT_SCHEMA)).contains(n) =>
        {
            *n as u32
        }
        Some(toml::Value::Integer(n)) if *n > i64::from(CURRENT_SCHEMA) => {
            return invalid(crate::t!("config.schema_newer", schema = n));
        }
        Some(other) => return invalid(crate::t!("config.schema_invalid", value = other)),
    };
    let mut notice = None;
    if from_schema < CURRENT_SCHEMA {
        match migrate_legacy(&mut table, from_schema) {
            Ok(n) => notice = Some(n),
            Err(reason) => return invalid(reason),
        }
    }
    let config: Config = match table.try_into() {
        Ok(c) => c,
        Err(e) => return invalid(crate::t!("config.content_invalid", error = e)),
    };
    match config.validate() {
        Ok(()) => (Loaded::Ok(config), notice),
        Err(reason) => invalid(reason),
    }
}

/// 旧形式（schema 1〜3）の表を schema 4 の表へ書き換える（純粋関数）。
///
/// - `[[repository]]`（登録）と `[enrollment]`（自動登録の方針）は引き継がず取り除く（`watch.folders` は空になる）。
///   件数と、自動登録の方針（all / remote-owner）があったかを `LegacyNotice` に残す。
/// - schema 1・2 の `[consent]` と `mode` も取り除く。
/// - defaults・worker・kinds など登録と無関係な部分は保つ。
fn migrate_legacy(table: &mut toml::Table, from_schema: u32) -> Result<LegacyNotice, String> {
    // 旧形式（schema 1・2）の同意と mode は、登録とともに捨てる（schema 3 以降では未知のキーとして拒否する）。
    if from_schema < 3 {
        table.remove("consent");
        if let Some(toml::Value::Table(defaults)) = table.get_mut("defaults") {
            defaults.remove("mode");
        }
    }
    let stopped = match table.remove("repository") {
        Some(toml::Value::Array(repositories)) => repositories.len(),
        _ => 0,
    };
    let policy_reset = match table.remove("enrollment") {
        Some(toml::Value::Table(enrollment)) => matches!(
            enrollment.get("policy").and_then(toml::Value::as_str),
            Some("all" | "remote-owner")
        ),
        _ => false,
    };
    table.insert(
        "schema".into(),
        toml::Value::Integer(i64::from(CURRENT_SCHEMA)),
    );
    Ok(LegacyNotice {
        from_schema,
        stopped,
        policy_reset,
    })
}

/// 指定ファイルから読む。存在しなければ Missing、読めない・壊れていれば Invalid。
pub fn load_from(path: &Path) -> Loaded {
    match read_raw(path) {
        Ok(bytes) => interpret(bytes.as_deref()).0,
        Err(reason) => Loaded::Invalid(reason),
    }
}

/// エラー理由の先頭行だけを返す。TOML パーサーなどの説明には設定ファイルの該当行の抜粋が続くため、
/// 利用者へ出す文言には先頭行だけを使い、ファイルの内容を出力へ写さない。
pub fn first_line(reason: &str) -> &str {
    reason.lines().next().unwrap_or("").trim()
}

/// 利用者の設定ファイル（paths::config_file）から読む。
pub fn load() -> Loaded {
    load_from(&paths::config_file())
}

/// アトミックに保存する（同じフォルダーの一時ファイルへ書いて rename）。
/// 検証に通らない設定は書かない。失敗時は既存ファイルを変更しない。
pub fn save_to(path: &Path, config: &Config) -> io::Result<()> {
    write_config(path, config).map(|_| ())
}

/// `save_to` の本体。書いたバイト列を返す（`update_in` が保存後の版を、ファイルを読み直さずに
/// 求めるため）。読み直すと、ロックを取らない書き手（旧利用者の自動移行）と競ったときに
/// 「自分が書いた内容」と違う版を返しうる。
fn write_config(path: &Path, config: &Config) -> io::Result<Vec<u8>> {
    // schema は常に現行の版で書く（メモリ上の値には依存しない）。
    let mut config = config.clone();
    config.schema = CURRENT_SCHEMA;
    config
        .validate()
        .map_err(|reason| io::Error::new(io::ErrorKind::InvalidInput, reason))?;
    let text = toml::to_string_pretty(&config)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    write_atomic(path, text.as_bytes())?;
    Ok(text.into_bytes())
}

/// 同じフォルダーの一時ファイルへ書いて rename する。設定本体と変更履歴の退避の両方で使う。
/// 失敗時は一時ファイルだけを片付け、既存のファイルには触れない。
/// 親フォルダーが空・ファイル名が無いパスは拒否する（呼び出し元はいずれも「フォルダー.join(固定名)」）。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, crate::t!("config.no_parent"))
        })?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::t!("config.no_file_name"),
            )
        })?
        .to_string_lossy();
    // 同一フォルダーに置くことで rename が同一ボリューム内のアトミック操作になる。
    let tmp = parent.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        // 一時ファイルだけを片付ける（既存の設定ファイルには触れない）。
        let _ = fs::remove_file(&tmp);
    }
    written
}

// ---------------------------------------------------------------------------
// 設定の版・楽観的排他つきの更新・変更履歴（CLI・管理画面・自動移行で共通の書き込み経路）
//
// 設計:
// ① 状態フォルダーの `config-lock.sqlite3` で `BEGIN IMMEDIATE`（書き手同士の排他）
// ② ロック内でファイルを読み直し、期待する版（Revision）と照合（画面は必須、CLI は省略可）
// ③ 変更を適用して `validate`
// ④ 直前の版を `<状態フォルダー>/config-history/<UTC 時刻>-<版の先頭 12 桁>.toml` へ退避（50 件保持）
// ⑤ `save_to` と同じアトミック書き込みで保存
//
// 注意点:
// - 変更履歴は設定フォルダーではなく状態フォルダーに置く（設定フォルダーには config.toml だけを残す契約）。
// - 壊れた設定（Invalid）は、版が一致していても書き換えない（AGENTS.md の契約）。
// - 変更が無ければ（保存内容が同じなら）退避も保存もしない。pause の繰り返しなどで履歴を増やさない。
// - 退避するのはディスク上の生のバイト列そのもの（再シリアライズしない）。復元は「履歴を読む→検証→
//   update（期待する版=現在の版）」で行うので、復元前の内容も履歴に残る。
// - `save_to` は従来どおりロックを取らない（`update_in` の中から呼ぶため。ロックを取ると
//   別接続の BEGIN IMMEDIATE で自分自身を待ってしまう）。
// ---------------------------------------------------------------------------

/// 変更履歴の保持件数。これを超えた古い退避は、命名規則に合うものだけを古い順に消す。
pub const HISTORY_LIMIT: usize = 50;
/// 設定ロックの待ち時間。CLI の pause などが画面の保存と重なっても少し待てば通る長さで、
/// 固まったプロセスがあっても無限には待たない。
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// 設定ファイルの版。ファイルのバイト列の SHA-256（小文字 16 進 64 桁）、ファイルが無ければ `missing`。
/// 画面は表示時の版をフォームに埋め込み、保存時に照合して「他で変更された」ことを検出する（楽観的排他）。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Revision(String);

impl Revision {
    /// ファイルが無いときの版の表記。
    pub const MISSING: &'static str = "missing";

    pub fn missing() -> Self {
        Self(Self::MISSING.into())
    }

    /// バイト列（無ければ None）から版を求める。
    pub fn of(bytes: Option<&[u8]>) -> Self {
        match bytes {
            Some(b) => Self(crate::maintenance::hash(b)),
            None => Self::missing(),
        }
    }

    /// 外部（フォームの値など）から受け取った文字列を版として解釈する。形式が違えば None。
    pub fn parse(text: &str) -> Option<Self> {
        let ok = text == Self::MISSING
            || (text.len() == 64
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        ok.then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_missing(&self) -> bool {
        self.0 == Self::MISSING
    }

    /// 表示・履歴のファイル名に使う先頭 12 桁（missing はそのまま）。
    pub fn short(&self) -> &str {
        &self.0[..self.0.len().min(12)]
    }
}

impl std::fmt::Display for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Revision {
    type Error = String;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or_else(|| crate::t!("config.revision_invalid", text = text))
    }
}

impl From<Revision> for String {
    fn from(r: Revision) -> String {
        r.0
    }
}

/// 設定ファイルと、ロック・変更履歴を置く状態フォルダーの組。
/// 本体は引数で場所を受け取る（テストが環境変数を触らずに済むよう）。CLI と画面は `Store::current()`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub config_file: PathBuf,
    pub state_dir: PathBuf,
}

impl Store {
    pub fn new(config_file: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            config_file: config_file.into(),
            state_dir: state_dir.into(),
        }
    }

    /// 実行環境の場所。設定は `paths::config_file`、状態フォルダーは状態 DB（`SCRIPTURA_DB` →
    /// `paths::state_dir()`）の親フォルダー。publications と同じ基点にすることで、
    /// テストの隔離（`SCRIPTURA_DB`）がロックと履歴にもそのまま効く。
    pub fn current() -> Self {
        let state_dir = crate::maintenance::state_db_path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Self::new(paths::config_file(), state_dir)
    }

    /// 設定ロックのファイル。
    pub fn lock_path(&self) -> PathBuf {
        self.state_dir.join("config-lock.sqlite3")
    }

    /// 変更履歴のフォルダー。
    pub fn history_dir(&self) -> PathBuf {
        self.state_dir.join("config-history")
    }
}

/// ある時点の設定（版と読み込み結果）。同じバイト列から両方を求めるので、版と内容が食い違わない。
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub revision: Revision,
    pub loaded: Loaded,
    /// 旧形式（schema 1・2・省略）から変換して読んだときの要約。ファイルは保存し直すまで旧形式のまま。
    pub legacy: Option<LegacyNotice>,
}

/// 設定ファイルの生のバイト列（無ければ None）。読めない場合はその理由。
fn read_raw(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(crate::t!("config.read_failed", error = e)),
    }
}

/// バイト列を解釈する。旧形式は変換した結果と、その要約を返す（`load_from` も同じ規則を使う）。
fn interpret(bytes: Option<&[u8]>) -> (Loaded, Option<LegacyNotice>) {
    match bytes {
        None => (Loaded::Missing, None),
        Some(b) => match std::str::from_utf8(b) {
            Ok(text) => parse_with_notice(text),
            Err(_) => (Loaded::Invalid(crate::t!("config.not_utf8").into()), None),
        },
    }
}

/// 指定ファイルの現在の版と内容。ロックは取らない（表示用）。
pub fn read_at(path: &Path) -> Snapshot {
    match read_raw(path) {
        Ok(bytes) => {
            let (loaded, legacy) = interpret(bytes.as_deref());
            Snapshot {
                revision: Revision::of(bytes.as_deref()),
                loaded,
                legacy,
            }
        }
        // 読めないファイルは版を求められない。ファイルが在ることは確かなので missing とは区別し、
        // 空のバイト列の版を返す（どの期待値とも照合が合わず、書き込みは Broken で止まる）。
        Err(reason) => Snapshot {
            revision: Revision::of(Some(&[])),
            loaded: Loaded::Invalid(reason),
            legacy: None,
        },
    }
}

/// 利用者の設定ファイルの現在の版と内容。
pub fn read() -> Snapshot {
    read_at(&paths::config_file())
}

/// `update_in` などの設定操作の失敗。画面は種類ごとに応答を変える（Conflict は 409 など）。
/// `Display` は CLI がそのまま出すエラー文（従来の文言を保つ）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// 期待した版と現在の版が違う（他で変更された）。何も書いていない。
    Conflict {
        expected: Revision,
        actual: Revision,
    },
    /// ディスク上の設定が壊れている（Invalid）。壊れた設定は書き換えない。
    Broken { path: PathBuf, reason: String },
    /// 操作が受け付けられない（未登録・Git でないなど）。文言をそのまま出す。
    Rejected(String),
    /// 変更後の設定が検証に通らない。理由をそのまま出す。
    Invalid(String),
    /// 設定ロックを待ち時間内に取れなかった。
    Busy,
    /// 入出力の失敗（保存・退避・起点の記録など）。文言は作った側が決める。
    Io(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Conflict { .. } => f.write_str(crate::t!("config.conflict")),
            // TOML パーサーの説明には設定ファイルの該当行の抜粋が続くため、先頭行だけを使い、
            // 設定ファイルの内容を出力へ写さない（`first_line`）。
            UpdateError::Broken { path, reason } => write!(
                f,
                "{}",
                crate::t!(
                    "config.broken",
                    path = path.display(),
                    reason = first_line(reason)
                )
            ),
            UpdateError::Rejected(m) | UpdateError::Invalid(m) | UpdateError::Io(m) => {
                f.write_str(m)
            }
            UpdateError::Busy => f.write_str(crate::t!("config.busy")),
        }
    }
}

impl std::error::Error for UpdateError {}

/// `update_in` の結果。
#[derive(Clone, Debug, PartialEq)]
pub struct Updated<T> {
    /// 変更関数の戻り値。
    pub value: T,
    /// 適用後の設定（保存しなかった場合は現在の設定）。
    pub config: Config,
    /// 設定ファイルが無い状態から作ったか。
    pub created: bool,
    /// 実際に保存したか（内容が同じなら保存も退避もしない）。
    pub saved: bool,
    /// 変更前の版。
    pub previous: Revision,
    /// 変更後（保存しなかった場合は現在）の版。
    pub revision: Revision,
    /// 変更前の内容を退避した履歴ファイル（新規作成・保存なしのときは None）。
    pub backup: Option<PathBuf>,
    /// 保存した内容が旧形式（schema 1〜3）から変換したものだったときの要約（そうでなければ None）。
    pub legacy: Option<LegacyNotice>,
}

/// 設定ロックを取る。戻り値の接続を drop するとロックが外れる（トランザクションは書き込まずに破棄）。
/// 状態フォルダーが無ければ作る。
fn acquire_config_lock(store: &Store) -> Result<rusqlite::Connection, UpdateError> {
    let io =
        |e: &dyn std::fmt::Display| UpdateError::Io(crate::t!("config.lock_failed", error = e));
    fs::create_dir_all(&store.state_dir).map_err(|e| io(&e))?;
    let conn = rusqlite::Connection::open(store.lock_path()).map_err(|e| io(&e))?;
    conn.busy_timeout(LOCK_WAIT).map_err(|e| io(&e))?;
    match conn.execute_batch("BEGIN IMMEDIATE") {
        Ok(()) => Ok(conn),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Err(UpdateError::Busy)
        }
        Err(e) => Err(io(&e)),
    }
}

/// 設定を楽観的排他つきで変更する（場所を指定する本体）。
///
/// - `expected` が Some なら、ロック内で読んだ現在の版と一致しないと `Conflict`（何も書かない）。
/// - `f` には現在の設定（ファイルが無ければ `Config::initial()`）と「ファイルが在ったか」を渡す。
///   `f` は純粋・短時間にすること（Git・poll ロック・ネットワークを使わない）。設定ロックを持ったまま
///   呼ぶので、時間がかかると他の書き手を待たせる。`f` の Err は `Rejected` になり何も書かない。
/// - 変更後は `validate` し、通らなければ `Invalid`。内容が同じ（ファイルが在り schema を正規化して等しい）
///   なら保存も退避もせず `saved=false`。
pub fn update_in<T>(
    store: &Store,
    expected: Option<&Revision>,
    f: impl FnOnce(&mut Config, bool) -> Result<T, String>,
) -> Result<Updated<T>, UpdateError> {
    let lock = acquire_config_lock(store)?;
    let broken = |reason: String| UpdateError::Broken {
        path: store.config_file.clone(),
        reason,
    };
    // ② ロック内で読み直す。版と内容は同じバイト列から求める。
    let bytes = read_raw(&store.config_file).map_err(broken)?;
    let previous = Revision::of(bytes.as_deref());
    if let Some(expected) = expected
        && *expected != previous
    {
        return Err(UpdateError::Conflict {
            expected: expected.clone(),
            actual: previous,
        });
    }
    let (loaded, legacy) = interpret(bytes.as_deref());
    let (original, existed) = match loaded {
        Loaded::Ok(c) => (c, true),
        Loaded::Missing => (Config::initial(), false),
        Loaded::Invalid(reason) => return Err(broken(reason)),
    };
    // ③ 変更と検証。
    let mut config = original.clone();
    let value = f(&mut config, existed).map_err(UpdateError::Rejected)?;
    // 廃止した全体の上限は、どの保存でも消す（使わない値を設定ファイルに残さない）。
    config.defaults.max_chars = None;
    config.defaults.max_bytes = None;
    config.validate().map_err(UpdateError::Invalid)?;
    // 旧形式のファイルは、内容が同じでも必ず schema 4 で保存し直す（変換結果を確定させる）。
    if existed && legacy.is_none() && config == original {
        drop(lock);
        return Ok(Updated {
            value,
            config: original,
            created: false,
            saved: false,
            revision: previous.clone(),
            previous,
            backup: None,
            legacy: None,
        });
    }
    // ④ 直前の版の退避。退避に失敗したら保存しない（復元できない変更を作らない）。
    let backup = match &bytes {
        Some(b) => Some(
            backup_history(store, &previous, b)
                .map_err(|e| UpdateError::Io(crate::t!("config.history_save_failed", error = e)))?,
        ),
        None => None,
    };
    // ⑤ アトミック保存。
    let written = write_config(&store.config_file, &config)
        .map_err(|e| UpdateError::Io(crate::t!("config.save_failed", error = e)))?;
    drop(lock);
    // 保存した内容の schema は現行の版なので、返す設定も合わせる。
    config.schema = CURRENT_SCHEMA;
    Ok(Updated {
        value,
        config,
        created: !existed,
        saved: true,
        previous,
        revision: Revision::of(Some(&written)),
        backup,
        legacy,
    })
}

/// 変更履歴 1 件。`id` はファイル名（`<UTC 時刻>-<版の先頭 12 桁>.toml`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: String,
    /// 退避した時刻（RFC 3339、UTC）。
    pub saved_at: String,
    /// 退避した内容の版の先頭 12 桁。
    pub revision_prefix: String,
    pub path: PathBuf,
    pub size: u64,
}

/// 履歴のファイル名に使う時刻部分の長さ（例 `20261115T123456.123456Z`。固定幅・`:` を含まない・名前順＝時系列）。
const HISTORY_TIME_LEN: usize = 23;

/// ASCII 数字だけの並びを数にする（符号・空白は通さない）。
fn number(digits: &[u8]) -> Option<i32> {
    digits.iter().try_fold(0, |n, d| {
        d.is_ascii_digit().then(|| n * 10 + i32::from(d - b'0'))
    })
}

/// 年・月・日・時・分・秒の数字列を日時にする。うるう秒（:60）は :59 とし、第 2 要素を true にする。
fn civil_time(fields: [&[u8]; 6], nanos: i32) -> Option<(jiff::civil::DateTime, bool)> {
    let [year, month, day, hour, minute, second] = fields;
    let second = number(second)?;
    let leap = second == 60;
    let at = jiff::civil::DateTime::new(
        number(year)?.try_into().ok()?,
        number(month)?.try_into().ok()?,
        number(day)?.try_into().ok()?,
        number(hour)?.try_into().ok()?,
        number(minute)?.try_into().ok()?,
        if leap { 59 } else { second.try_into().ok()? },
        nanos,
    )
    .ok()?;
    Some((at, leap))
}

/// RFC 3339 の日時を、秒までの時点（小数部は使わないので捨てる）とうるう秒の印にする。
/// 受け付けるのは秒まで必須・区切りは `T` `t` 空白・オフセットは `Z` `z` か `±hh:mm`（23:59 まで）だけ。
/// jiff の解析は秒の省略や注記なども通すので、形はここで確かめる。
#[cfg(feature = "ui")]
pub(crate) fn parse_rfc3339(raw: &str) -> Option<(jiff::Timestamp, bool)> {
    let b = raw.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (at, leap) = civil_time(
        [
            &b[..4],
            &b[5..7],
            &b[8..10],
            &b[11..13],
            &b[14..16],
            &b[17..19],
        ],
        0,
    )?;
    // 先頭 19 バイトの区切りと数字を確かめたので、ここは文字の境界。
    let mut rest = &raw[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == fraction.len() {
            return None;
        }
    }
    let offset = if rest == "Z" || rest == "z" {
        0
    } else {
        let (sign, hm) = match rest.strip_prefix('+') {
            Some(hm) => (1, hm),
            None => (-1, rest.strip_prefix(['-', '\u{2212}'])?),
        };
        let hm = hm.as_bytes();
        if hm.len() != 5 || hm[2] != b':' {
            return None;
        }
        let (hours, minutes) = (number(&hm[..2])?, number(&hm[3..])?);
        if hours > 23 || minutes > 59 {
            return None;
        }
        sign * (hours * 3600 + minutes * 60)
    };
    let time = jiff::tz::Offset::from_seconds(offset)
        .ok()?
        .to_timestamp(at)
        .ok()?;
    Some((time, leap))
}

/// 履歴の時刻部分（`parse_history_id` が長さと区切りを確かめた 23 バイト）を日時にする。
fn history_civil(time: &str) -> Option<(jiff::civil::DateTime, bool)> {
    let b = time.as_bytes();
    let micros = number(&b[16..22])?;
    civil_time(
        [
            &b[..4],
            &b[4..6],
            &b[6..8],
            &b[9..11],
            &b[11..13],
            &b[13..15],
        ],
        micros * 1000,
    )
}

fn history_time(at: jiff::civil::DateTime) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:06}Z",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute(),
        at.second(),
        at.subsec_nanosecond() / 1000
    )
}

/// `last` の 1 マイクロ秒後の時刻部分。年 9999 の末尾より後は表せないので None。
fn next_history_time(last: &str) -> Option<String> {
    let (at, leap) = history_civil(last)?;
    let micros = at.subsec_nanosecond() / 1000;
    if leap && micros < 999_999 {
        return Some(format!("{}{:06}Z", &last[..16], micros + 1));
    }
    let next = at.checked_add(jiff::Span::new().microseconds(1)).ok()?;
    Some(history_time(next))
}

/// 変更履歴の id（ファイル名）として正しいか。形式に厳密一致したものだけを受け付ける。
/// 画面は URL から id を受け取るので、区切り文字や `..` を含むものは必ずここで弾く（パストラバーサル対策）。
pub fn is_history_id(id: &str) -> bool {
    parse_history_id(id).is_some()
}

/// id を（時刻部分, 版の先頭 12 桁）に分ける。形式外は None。
fn parse_history_id(id: &str) -> Option<(&str, &str)> {
    let stem = id.strip_suffix(".toml")?;
    if !stem.is_ascii() || stem.len() != HISTORY_TIME_LEN + 1 + 12 {
        return None;
    }
    let (time, rest) = stem.split_at(HISTORY_TIME_LEN);
    let rev = rest.strip_prefix('-')?;
    // 書式の固定位置（T・.・Z）以外が数字だけであることは `history_civil` が確かめる。
    let tb = time.as_bytes();
    if tb[8] != b'T' || tb[15] != b'.' || tb[22] != b'Z' {
        return None;
    }
    if !rev
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    history_civil(time)?;
    Some((time, rev))
}

/// 履歴フォルダー内の、命名規則に合うファイル名（古い順）。フォルダーが無ければ空。
fn history_names(dir: &Path) -> io::Result<Vec<String>> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_history_id(n))
        .collect();
    names.sort();
    Ok(names)
}

/// 直前の版を退避し、保持件数を超えた古い退避を消す。退避先のパスを返す。
fn backup_history(store: &Store, revision: &Revision, bytes: &[u8]) -> io::Result<PathBuf> {
    let dir = store.history_dir();
    fs::create_dir_all(&dir)?;
    let existing = history_names(&dir)?;
    // 名前順＝時系列を保つため、時計が戻った・同じマイクロ秒に重なった場合は最後の退避の直後の時刻にする。
    let mut at = history_time(jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::now()));
    if let Some((last, _)) = existing.last().and_then(|n| parse_history_id(n))
        && at.as_str() <= last
        // 年 9999 の末尾より後は表せないので、そのときは現在時刻のまま退避する（上書きしない）。
        && let Some(next) = next_history_time(last)
    {
        at = next;
    }
    let id = format!("{}-{}.toml", at, revision.short());
    debug_assert!(is_history_id(&id), "{id}");
    let path = dir.join(&id);
    write_atomic(&path, bytes)?;
    // 刈り込みは命名規則に合うファイルだけ（利用者が置いた別のファイルには触れない）。
    let mut names = existing;
    names.push(id);
    if names.len() > HISTORY_LIMIT {
        for old in &names[..names.len() - HISTORY_LIMIT] {
            // 消せなくても退避と保存は成功しているので、次回の刈り込みに任せる。
            let _ = fs::remove_file(dir.join(old));
        }
    }
    Ok(path)
}

/// 変更履歴の一覧（新しい順）。
pub fn history_in(store: &Store) -> io::Result<Vec<HistoryEntry>> {
    let dir = store.history_dir();
    let mut out = Vec::new();
    for id in history_names(&dir)?.into_iter().rev() {
        let Some((at, rev)) = parse_history_id(&id) else {
            continue;
        };
        let path = dir.join(&id);
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        out.push(HistoryEntry {
            saved_at: format!(
                "{}-{}-{}T{}:{}:{}Z",
                &at[..4],
                &at[4..6],
                &at[6..8],
                &at[9..11],
                &at[11..13],
                &at[13..22]
            ),
            revision_prefix: rev.to_string(),
            id: id.clone(),
            path,
            size,
        });
    }
    Ok(out)
}

/// 変更履歴 1 件の生のバイト列と解釈結果。id が形式外・見つからないときは Err（理由）。
/// 解釈結果が Invalid でも返す（画面は内容と理由を表示できる。復元は Ok のときだけ許す）。
pub fn history_read_in(store: &Store, id: &str) -> Result<(Vec<u8>, Loaded), String> {
    if !is_history_id(id) {
        return Err(crate::t!("config.history_id_invalid", id = id));
    }
    let path = store.history_dir().join(id);
    match read_raw(&path)? {
        Some(bytes) => {
            let (loaded, _) = interpret(Some(&bytes));
            Ok((bytes, loaded))
        }
        None => Err(crate::t!("config.history_not_found", id = id)),
    }
}

/// remote URL を `host/owner/repo` に統一する。
/// https / http / ssh:// / git:// と scp 形式（git@host:owner/repo.git）を扱い、
/// 小文字化・末尾 .git 除去・資格情報とポートの除去を行う。解釈できなければ None。
pub fn normalize_remote(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (host, path) = if s.contains("://") {
        let url = url::Url::parse(s).ok()?;
        if !matches!(
            url.scheme(),
            "http" | "https" | "ssh" | "git" | "git+ssh" | "ssh+git"
        ) {
            return None;
        }
        (url.host_str()?.to_string(), url.path().to_string())
    } else if !s.contains(':') {
        // 正規化済みの `host/owner/repo` 形式（設定ファイルの remote 記述）。
        // ホスト名らしさ（ドットを含む）を要求し、`relative/path` のようなローカルパスを弾く。
        let (host, path) = s.split_once('/')?;
        if !host.contains('.') {
            return None;
        }
        (host.to_string(), path.to_string())
    } else {
        // scp 形式。`C:\repo` のようなローカルパス（ドライブ文字）は remote ではない。
        let (left, path) = s.split_once(':')?;
        if left.is_empty() || left.contains('/') || left.contains('\\') {
            return None;
        }
        if left.len() == 1 && left.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        (left.rsplit('@').next()?.to_string(), path.to_string())
    };
    let host = host.to_lowercase();
    let mut path = path.trim_matches('/');
    path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
    let path = path.to_lowercase();
    if host.is_empty()
        || host.contains(char::is_whitespace)
        || !path.contains('/')
        || path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    Some(format!("{host}/{path}"))
}

/// 正規化済み remote（host/owner/repo）から `host/owner` を取り出す。
pub fn owner_of(normalized_remote: &str) -> Option<String> {
    let mut seg = normalized_remote.split('/');
    let (host, owner) = (seg.next()?, seg.next()?);
    (!host.is_empty() && !owner.is_empty()).then(|| format!("{host}/{owner}"))
}

/// root の比較用正規化。Windows は大文字小文字とスラッシュ差・`\\?\` 接頭辞を吸収し、
/// それ以外の OS は厳密（末尾スラッシュだけ除く）。
pub fn normalize_root(root: &str, windows: bool) -> String {
    let mut s = root.trim().to_string();
    if windows {
        s = s.replace('\\', "/");
        if let Some(rest) = s.strip_prefix("//?/") {
            s = rest.to_string();
        }
        s = s.to_lowercase();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// 見送りの理由。どれも保守を行わず、状態 DB にも触れない（`maintenance::plan_for_decision` は Silent にする）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// リポジトリのルートが `watch.folders` のどの配下でもない（`folders` が空の場合を含む）。
    NotWatched,
    /// `watch.exclude` の配下（自身を含む）。
    Excluded,
    /// 許可されたブランチではない（`watch.branches`。空なら main・master）。
    BranchNotAllowed,
}

/// 判定結果。skip_reason が Some のとき、呼び出し側は何も実行しない。
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub documents: Vec<Document>,
    /// 既定の機密パターン + defaults.exclude（重複除去済み）。
    pub exclude: Vec<String>,
    pub worker: Worker,
    /// `documents` の各種類を「組み込み既定 → `[kinds.<id>]`」の順で解決した実効値（`documents` と同順）。
    pub kinds: Vec<ResolvedKind>,
    pub skip_reason: Option<SkipReason>,
    /// このリポジトリは CHANGELOG を持たないサイト（CHANGELOG 種類が有効・`skip_sites` が ON・
    /// ルートが `sites` と一致）。`kinds` には CHANGELOG が残る。`skip_reason` があれば false。
    pub changelog_site: bool,
}

/// 既定の機密パターンに利用者の exclude を加算した一覧（順序保持・重複除去）。
pub fn effective_exclude(extra: &[&[String]]) -> Vec<String> {
    let mut out: Vec<String> = DEFAULT_SENSITIVE_PATTERNS
        .iter()
        .map(|s| s.to_string())
        .collect();
    for list in extra {
        for pattern in *list {
            if !out.contains(pattern) {
                out.push(pattern.clone());
            }
        }
    }
    out
}

/// `root` が `base` と一致するか、その配下か（パスの区切り単位。`D:\Dev2` は `D:\Dev` の配下ではない）。
/// どちらも `normalize_root` 済みの値を渡す。
pub fn is_within(root: &str, base: &str) -> bool {
    if root == base {
        return true;
    }
    let prefix = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    root.starts_with(&prefix)
}

/// 現在の OS に合わせた判定。`config.watch` は呼び出し側が正規化済みにしておく（`Config::with_canonical_watch`）。
pub fn resolve(config: &Config, root: &Path, branch: &str) -> Decision {
    resolve_for_os(config, root, branch, cfg!(windows))
}

/// OS 差（パスの大文字小文字）を引数にした判定本体。テストで Windows/他 OS を切り替えられる。
/// 純粋関数で、フォルダーの実在の確認や正規化はしない。
pub fn resolve_for_os(config: &Config, root: &Path, branch: &str, windows: bool) -> Decision {
    let skip_reason = config.watch.skip_reason(root, branch, windows);
    let documents = config.defaults.documents.clone();
    let root_key = normalize_root(&root.to_string_lossy(), windows);
    let changelog_site = skip_reason.is_none()
        && documents.contains(&Document::Changelog)
        && config.changelog_settings().is_some_and(|c| {
            c.skip_sites.unwrap_or(true)
                && c.sites
                    .iter()
                    .any(|s| normalize_root(s, windows) == root_key)
        });
    Decision {
        changelog_site,
        kinds: kinds::resolve_kinds(config, &documents),
        documents,
        exclude: effective_exclude(&[&config.defaults.exclude]),
        worker: config.worker.clone(),
        skip_reason,
    }
}

/// 設定ファイルの場所（paths::config_file）を返す補助。表示用。
pub fn config_path() -> PathBuf {
    paths::config_file()
}

#[cfg(test)]
mod atomic_write_tests {
    use super::write_atomic;
    use std::fs;

    fn scratch() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("scriptura-atomic-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn failed_rename_leaves_no_temporary_file_and_keeps_the_target() {
        let dir = scratch();
        // 対象がディレクトリなので rename は失敗する。
        let target = dir.join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), b"original").unwrap();
        assert!(write_atomic(&target, b"new").is_err());
        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"original");
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["target".to_string()]);
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(all(test, feature = "ui"))]
mod rfc3339_tests {
    use super::parse_rfc3339;

    fn seconds(raw: &str) -> Option<(i64, bool)> {
        parse_rfc3339(raw).map(|(t, leap)| (t.as_second(), leap))
    }

    #[test]
    fn accepts_the_rfc3339_forms() {
        for raw in [
            "2026-01-15T12:34:56Z",
            "2026-01-15t12:34:56z",
            "2026-01-15 12:34:56+00:00",
            "2026-01-15T12:34:56.1234567890123-00:00",
            "2026-01-15T21:34:56.5+09:00",
            "2026-01-15T07:04:56\u{2212}05:30",
        ] {
            assert_eq!(seconds(raw), Some((1_768_480_496, false)), "{raw}");
        }
        assert_eq!(seconds("2026-01-15T12:34:60Z"), Some((1_768_480_499, true)));
    }

    #[test]
    fn rejects_other_forms() {
        for raw in [
            "2026-01-15T12:34Z",
            "2026-01-15T12:34:56",
            "2026-01-15T12:34:56.Z",
            "2026-01-15T12:34:56Z ",
            "2026-01-15_12:34:56Z",
            "2026-01-15T12:34:56+09",
            "2026-01-15T12:34:56+0900",
            "2026-01-15T12:34:56+24:00",
            "2026-01-15T12:34:56+09:60",
            "2026-01-15T12:34:56Z[Asia/Tokyo]",
            "20260115T123456Z",
            "2026-02-29T12:34:56Z",
            "2026-01-15T24:00:00Z",
        ] {
            assert_eq!(seconds(raw), None, "{raw}");
        }
    }
}
