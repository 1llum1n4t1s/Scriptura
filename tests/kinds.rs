// 文書の種類（組み込み既定・`[kinds.<id>]` の検証と解決）のテスト。
// すべて文字列の設定を読むだけで、実環境の設定フォルダー・状態フォルダーには触れない。
use scriptura::config::*;
use scriptura::kinds::{self, TemplateSpec};

fn ok(text: &str) -> Config {
    match parse(text) {
        Loaded::Ok(c) => c,
        other => panic!("Ok を期待: {other:?}\n{text}"),
    }
}

fn invalid(text: &str) -> String {
    match parse(text) {
        Loaded::Invalid(r) => r,
        other => panic!("Invalid を期待: {other:?}\n{text}"),
    }
}

/// 廃止した全体の上限は種類の上限に使わない（種類ごとの値だけが効く。CHANGELOG も同じ）。
#[test]
fn retired_global_limits_do_not_change_kind_limits() {
    let c = ok(
        "schema = 4\n[defaults]\nmax_chars = 10\nmax_bytes = 20\n[kinds.design]\nmax_chars = 3000\n",
    );
    let resolve =
        |id: &str| kinds::resolve_kind(&c, &Document::try_from(id.to_string()).unwrap()).unwrap();
    assert_eq!(
        (resolve("design").max_chars, resolve("design").max_bytes),
        (Some(3000), None)
    );
    assert_eq!(
        (resolve("readme").max_chars, resolve("readme").max_bytes),
        (None, None)
    );
    assert_eq!(resolve("changelog").max_chars, None);
}

/// カスタム種類 `architecture` を 1 つ定義し、`path` を対象パスにした設定。
fn custom(path: &str) -> String {
    format!(
        "schema = 2\n[defaults]\ndocuments = [\"architecture\"]\n[kinds.architecture]\nguidance = \"構成を書く\"\npaths = [\"{path}\"]\n"
    )
}

#[test]
fn custom_path_rules() {
    ok(&custom("docs/ARCHITECTURE.md"));
    for good in [
        "docs/design-notes.markdown",
        "docs/a_b.mdx",
        "NOTES.txt",
        "docs/x.rst",
        "docs/x.adoc",
        "docs/Sub/readme.md",
    ] {
        ok(&custom(good));
    }
    for bad in [
        // 文字種（空白・カンマ・グロブ・括弧・バックスラッシュ・非 ASCII）
        "docs/a b.md",
        "docs/a,b.md",
        "docs/*.md",
        "docs/a(1).md",
        "docs\\\\a.md",
        "docs/設計.md",
        "!docs/a.md",
        "~/a.md",
        "#a.md",
        // 相対パスの規則
        "/docs/a.md",
        "docs//a.md",
        "docs/../a.md",
        "./docs/a.md",
        "docs/./a.md",
        ".git/a.md",
        "docs/.git/a.md",
        "docs/",
        // 拡張子
        "docs/a.rs",
        "docs/a",
        "docs/.md",
        // 組み込みの対象と同一・別名
        "AGENTS.md",
        "agents.md",
        "sub/AGENTS.md",
        "AGENTS.override.md",
        "DESIGN.md",
        "sub/design.md",
        "README.md",
        "CHANGELOG.md",
        "changelog.md",
        // Windows の別名・予約名
        "docs/a.md.",
        "docs/nul.md",
        "docs/COM1.txt",
        // 既定の機密パターン
        "secrets/notes.md",
        "docs/secrets/notes.md",
        ".env.md",
        "docs/.env.local.md",
        "docs/id_rsa-notes.md",
    ] {
        let reason = invalid(&custom(bad));
        assert!(reason.contains("paths"), "{bad}: {reason}");
    }
    // 長すぎる
    invalid(&custom(&format!("{}.md", "a".repeat(200))));
}

#[test]
fn custom_path_respects_user_excludes_additively() {
    // defaults.exclude が加算で効く（既定の機密パターンは外せない）。
    ok(&custom("docs/private/notes.md"));
    let text = "schema = 2\n[defaults]\ndocuments = [\"architecture\"]\nexclude = [\"docs/private/**\"]\n[kinds.architecture]\nguidance = \"g\"\npaths = [\"docs/private/notes.md\"]\n";
    assert!(invalid(text).contains("paths"));
    // リポジトリ別の exclude は廃止した。旧形式の登録は捨てるので、その exclude は効かない。
    let text = "schema = 2\n[kinds.architecture]\nguidance = \"g\"\npaths = [\"docs/private/notes.md\"]\n[[repository]]\nroot = \"/r\"\nexclude = [\"docs/private/**\"]\n";
    ok(text);
}

#[test]
fn duplicate_paths_are_rejected_within_and_across_kinds() {
    let within =
        "schema = 2\n[kinds.a]\nguidance = \"g\"\npaths = [\"docs/a.md\", \"DOCS/A.md\"]\n";
    assert!(invalid(within).contains("重複"));
    let across = "schema = 2\n[kinds.a]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n[kinds.b]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n";
    assert!(invalid(across).contains("重複"));
}

#[test]
fn custom_kind_requirements() {
    // paths 必須（1〜10 件）・guidance 必須（1000 字以内）。
    assert!(invalid("[kinds.a]\nguidance = \"g\"\n").contains("paths"));
    assert!(invalid("[kinds.a]\npaths = [\"docs/a.md\"]\n").contains("guidance"));
    assert!(
        invalid("[kinds.a]\nguidance = \"  \"\npaths = [\"docs/a.md\"]\n").contains("guidance")
    );
    let long = "あ".repeat(1001);
    assert!(
        invalid(&format!(
            "[kinds.a]\nguidance = \"{long}\"\npaths = [\"docs/a.md\"]\n"
        ))
        .contains("guidance")
    );
    let ok_len = "あ".repeat(1000);
    ok(&format!(
        "[kinds.a]\nguidance = \"{ok_len}\"\npaths = [\"docs/a.md\"]\n"
    ));
    let eleven: Vec<String> = (0..11).map(|i| format!("\"docs/{i}.md\"")).collect();
    assert!(
        invalid(&format!(
            "[kinds.a]\nguidance = \"g\"\npaths = [{}]\n",
            eleven.join(",")
        ))
        .contains("paths")
    );
    // id の形式。
    for id in ["Arch", "1a", "a_b", "a.b", &"a".repeat(33)] {
        let text = format!("[kinds.\"{id}\"]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n");
        assert!(invalid(&text).contains("id"), "{id}");
    }
    ok(&format!(
        "[kinds.{}]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n",
        "a".repeat(32)
    ));
    // 上限 20 種。
    let mut text = String::new();
    for i in 0..21 {
        text.push_str(&format!(
            "[kinds.k{i}]\nguidance = \"g\"\npaths = [\"docs/{i}.md\"]\n"
        ));
        if i == 19 {
            ok(&text);
        }
    }
    assert!(invalid(&text).contains("20"));
}

#[test]
fn builtin_kinds_cannot_override_paths_or_guidance() {
    for id in ["agents", "design", "readme", "changelog"] {
        let r = invalid(&format!("[kinds.{id}]\npaths = [\"docs/a.md\"]\n"));
        assert!(r.contains("paths"), "{id}: {r}");
        let r = invalid(&format!("[kinds.{id}]\nguidance = \"g\"\n"));
        assert!(r.contains("guidance"), "{id}: {r}");
    }
    // changelog 表は changelog にだけ書ける。
    let r = invalid("[kinds.readme.changelog]\nformat = \"existing\"\n");
    assert!(r.contains("changelog"), "{r}");
    let r = invalid(
        "[kinds.a]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n[kinds.a.changelog]\nformat = \"existing\"\n",
    );
    assert!(r.contains("changelog"), "{r}");
    ok("[kinds.changelog.changelog]\nformat = \"keep-a-changelog\"\n");
}

#[test]
fn unknown_keys_are_rejected_everywhere() {
    for text in [
        "[kinds.readme]\nunknown = 1\n",
        "[kinds.readme.timing]\nunknown = 1\n",
        "[kinds.changelog.changelog]\nunknown = 1\n",
    ] {
        assert!(matches!(parse(text), Loaded::Invalid(_)), "{text}");
    }
}

#[test]
fn template_spec_forms() {
    for good in [
        "builtin",
        "none",
        "templates/architecture.md",
        "templates/sub/a-b_c.1.md",
    ] {
        ok(&format!("[kinds.readme]\ntemplate = \"{good}\"\n"));
    }
    for bad in [
        "",
        "Builtin",
        "template.md",
        "templates/",
        "templates/.md",
        "templates/a.txt",
        "templates/../a.md",
        "templates/./a.md",
        "templates//a.md",
        "/templates/a.md",
        "../templates/a.md",
        "docs/a.md",
        "README.md",
        "C:/templates/a.md",
        "C:\\\\templates\\\\a.md",
        "templates\\\\a.md",
        "templates/a b.md",
        "templates/a.md.",
        "templates/*.md",
        "https://example.com/a.md",
    ] {
        let r = invalid(&format!("[kinds.readme]\ntemplate = \"{bad}\"\n"));
        assert!(r.contains("template"), "{bad}: {r}");
    }
}

#[test]
fn instructions_length_and_characters() {
    ok("[defaults]\ninstructions = \"日本語で書く\"\n");
    let max = "あ".repeat(2000);
    ok(&format!("[defaults]\ninstructions = \"{max}\"\n"));
    ok(&format!("[kinds.readme]\ninstructions = \"{max}\"\n"));
    let over = "あ".repeat(2001);
    assert!(invalid(&format!("[defaults]\ninstructions = \"{over}\"\n")).contains("instructions"));
    assert!(
        invalid(&format!("[kinds.readme]\ninstructions = \"{over}\"\n")).contains("instructions")
    );
    // 改行・タブ・CR は許す（CR は LF に正規化）。それ以外の制御文字と NUL は拒否。
    ok("[defaults]\ninstructions = \"a\\nb\\tc\\r\\nd\"\n");
    for bad in ["\\u0000", "\\u001b", "\\u007f", "\\u0085"] {
        let r = invalid(&format!("[defaults]\ninstructions = \"a{bad}b\"\n"));
        assert!(r.contains("instructions"), "{bad}: {r}");
        assert!(matches!(
            parse(&format!("[kinds.readme]\ninstructions = \"a{bad}b\"\n")),
            Loaded::Invalid(_)
        ));
    }
    // CRLF の 1000 組は正規化後 1000 字（2 字扱いにしない）。
    let crlf = "\\r\\n".repeat(1000);
    ok(&format!("[defaults]\ninstructions = \"{crlf}\"\n"));
    let c = ok("schema = 2\n[defaults]\ninstructions = \"a\\r\\nb\\rc\"\n");
    let k = kinds::resolve_kind(&c, &Document::Readme).unwrap();
    assert_eq!(k.common_instructions, "a\nb\nc");
}

#[test]
fn size_limits_and_agents_accept_any_max_bytes() {
    ok("[kinds.readme]\nallow_split = true\nmax_chars = 40000\nmax_bytes = 100000\n");
    assert!(invalid("[kinds.readme]\nallow_split = true\nmax_chars = 0\n").contains("max_chars"));
    assert!(invalid("[kinds.readme]\nmax_bytes = 0\n").contains("max_bytes"));
    assert!(invalid("[kinds.readme]\nmax_bytes = -1\n").contains("kinds"));
    // 上限は利用者が設定した値だけ。AGENTS も 30,000 以上を指定できる。
    ok("[kinds.agents]\nmax_bytes = 20000\n");
    let old_cap = 30 * 1000;
    ok(&format!("[kinds.agents]\nmax_bytes = {old_cap}\n"));
    ok("[kinds.agents]\nmax_bytes = 100000\n");
    ok(&format!("[kinds.design]\nmax_bytes = {old_cap}\n"));
}

#[test]
fn language_headings_and_timing_ranges() {
    for good in ["ja", "en", "en-US", "zh-Hans", "fil"] {
        ok(&format!("[kinds.readme]\nlanguage = \"{good}\"\n"));
    }
    for bad in [
        "",
        "j",
        "JA",
        "japanese",
        "en_US",
        "en-",
        "ja-x",
        "ja-toolongregion",
    ] {
        assert!(
            invalid(&format!("[kinds.readme]\nlanguage = \"{bad}\"\n")).contains("language"),
            "{bad}"
        );
    }
    let twenty: Vec<String> = (0..20).map(|i| format!("\"h{i}\"")).collect();
    ok(&format!(
        "[kinds.readme]\nrequired_headings = [{}]\n",
        twenty.join(",")
    ));
    let twenty_one: Vec<String> = (0..21).map(|i| format!("\"h{i}\"")).collect();
    assert!(
        invalid(&format!(
            "[kinds.readme]\nrequired_headings = [{}]\n",
            twenty_one.join(",")
        ))
        .contains("required_headings")
    );
    assert!(invalid("[kinds.readme]\nrequired_headings = [\"\"]\n").contains("required_headings"));
    assert!(
        invalid("[kinds.readme]\nrequired_headings = [\"a\\nb\"]\n").contains("required_headings")
    );

    // timing
    ok(
        "[kinds.changelog.timing]\nwhen = \"push\"\npaths = [\"src/**\"]\nmin_interval_hours = 720\n",
    );
    for when in ["push", "release", "manual"] {
        ok(&format!("[kinds.readme.timing]\nwhen = \"{when}\"\n"));
    }
    assert!(matches!(
        parse("[kinds.readme.timing]\nwhen = \"daily\"\n"),
        Loaded::Invalid(_)
    ));
    assert!(
        invalid("[kinds.readme.timing]\nmin_interval_hours = 721\n").contains("min_interval_hours")
    );
    // 早めの分割を始める割合は 0（提案しない）と 50・60・70・80・90 だけ。
    for percent in [0, 50, 60, 70, 80, 90] {
        ok(&format!("[kinds.readme]\nsplit_hint_percent = {percent}\n"));
    }
    for percent in [1, 49, 55, 91, 100, 4294967296u64] {
        assert!(
            invalid(&format!("[kinds.readme]\nsplit_hint_percent = {percent}\n"))
                .contains("split_hint_percent")
        );
    }
    assert!(invalid("[kinds.readme]\nsplit_hint_percent = -10\n").contains("split_hint_percent"));
    assert!(invalid("[kinds.readme.timing]\npaths = [\"src/ **\"]\n").contains("paths"));
    assert!(invalid("[kinds.readme.timing]\npaths = [\"\"]\n").contains("paths"));
    assert!(invalid("[kinds.readme.timing]\npaths = [\"src/[\"]\n").contains("paths"));

    // changelog 表の範囲。
    ok(
        "[kinds.changelog.changelog]\nrelease_tag = \"v*\"\non_release = \"ignore\"\nbackfill = \"none\"\nbackfill_max_releases = 50\nbackfill_max_commits = 1000\n",
    );
    for (key, value) in [
        ("backfill_max_releases", "0"),
        ("backfill_max_releases", "51"),
        ("backfill_max_commits", "0"),
        ("backfill_max_commits", "1001"),
        ("release_tag", "\"-v*\""),
        ("release_tag", "\"v *\""),
        ("release_tag", "\"\""),
    ] {
        let r = invalid(&format!("[kinds.changelog.changelog]\n{key} = {value}\n"));
        assert!(r.contains(key), "{key}={value}: {r}");
    }
    for (key, value) in [
        ("format", "\"markdown\""),
        ("on_release", "\"always\""),
        ("backfill", "\"all\""),
        ("skip_sites", "\"no\""),
        ("sites", "\"D:/Dev/site\""),
    ] {
        assert!(matches!(
            parse(&format!("[kinds.changelog.changelog]\n{key} = {value}\n")),
            Loaded::Invalid(_)
        ));
    }
}

#[test]
fn builtin_defaults_resolve_without_settings() {
    let all = kinds::resolve_builtin_kinds(&Document::BUILTIN);
    assert_eq!(all.len(), 4);
    for k in &all {
        assert!(k.create_if_missing, "{}", k.id());
        assert!(k.paths.is_empty() && k.guidance.is_empty());
        assert_eq!(k.max_chars, None);
        assert_eq!(k.max_bytes, None);
        assert_eq!(k.timing.when, When::Push);
        assert_eq!(k.timing.min_interval_hours, 0);
    }
    let by = |d: Document| all.iter().find(|k| k.document == d).unwrap();
    assert_eq!(by(Document::Agents).template, TemplateSpec::None);
    assert_eq!(by(Document::Readme).template, TemplateSpec::None);
    assert_eq!(by(Document::Changelog).template, TemplateSpec::Builtin);
    assert!(by(Document::Agents).changelog.is_none());
    let c = by(Document::Changelog).changelog.clone().unwrap();
    assert_eq!(c.release_tag, "v*");
    assert_eq!(c.on_release, OnRelease::Promote);
    assert_eq!(c.backfill, Backfill::Tags);
    assert_eq!((c.backfill_max_releases, c.backfill_max_commits), (20, 300));
    assert_eq!(c.format, ChangelogFormat::Existing);
    // カスタムは既定を持たない。
    assert!(kinds::builtin_kind(&Document::Custom("x".into())).is_none());
    // 既定の対象 3 種を解決すると 3 件（CHANGELOG はオプトイン）。
    assert_eq!(
        kinds::resolve_builtin_kinds(&Document::ALL)
            .iter()
            .map(|k| k.id().to_string())
            .collect::<Vec<_>>(),
        ["agents", "design", "readme"]
    );
}

#[test]
fn settings_overlay_builtin_defaults() {
    let text = r#"
schema = 2
[defaults]
documents = ["AGENTS.md", "CHANGELOG.md", "architecture"]
instructions = "共通の指示"
[kinds.agents]
max_bytes = 20000
[kinds.changelog]
template = "templates/changelog.md"
max_chars = 40000
language = "ja"
required_headings = ["Unreleased"]
instructions = "利用者に見える変更だけ"
[kinds.changelog.timing]
when = "release"
paths = ["src/**"]
min_interval_hours = 24
[kinds.changelog.changelog]
release_tag = "release-*"
backfill = "none"
backfill_max_commits = 100
[kinds.architecture]
guidance = "構成を書く"
paths = ["docs/ARCHITECTURE.md"]
create_if_missing = true
template = "builtin"
"#;
    let c = ok(text);
    let resolved = kinds::resolve_kinds(&c, &c.defaults.documents);
    assert_eq!(resolved.len(), 3);
    let agents = &resolved[0];
    assert_eq!(agents.document, Document::Agents);
    assert_eq!(agents.max_bytes, Some(20000));
    assert_eq!(agents.common_instructions, "共通の指示");
    assert!(agents.instructions.is_empty());
    let cl = &resolved[1];
    assert_eq!(
        cl.template,
        TemplateSpec::File("templates/changelog.md".into())
    );
    assert_eq!(cl.max_chars, Some(40000));
    assert_eq!(cl.language.as_deref(), Some("ja"));
    assert_eq!(cl.required_headings, ["Unreleased"]);
    assert_eq!(cl.instructions, "利用者に見える変更だけ");
    assert_eq!(cl.timing.when, When::Release);
    assert_eq!(cl.timing.paths, ["src/**"]);
    assert_eq!(cl.timing.min_interval_hours, 24);
    let ch = cl.changelog.clone().unwrap();
    assert_eq!(ch.release_tag, "release-*");
    assert_eq!(ch.backfill, Backfill::Off);
    assert_eq!(ch.backfill_max_commits, 100);
    // 指定しなかった項目は組み込み既定のまま。
    assert_eq!(ch.on_release, OnRelease::Promote);
    assert_eq!(ch.backfill_max_releases, 20);
    let arch = &resolved[2];
    assert_eq!(arch.document, Document::Custom("architecture".into()));
    assert_eq!(arch.paths, ["docs/ARCHITECTURE.md"]);
    assert_eq!(arch.guidance, "構成を書く");
    assert!(arch.create_if_missing);
    assert_eq!(arch.template, TemplateSpec::Builtin);
    // カスタムの既定は create_if_missing = false。
    let c = ok(&custom("docs/ARCHITECTURE.md"));
    assert!(
        !kinds::resolve_kind(&c, &Document::Custom("architecture".into()))
            .unwrap()
            .create_if_missing
    );

    // Decision.kinds は documents と同じ順序で解決される（defaults.documents の順）。
    let mut c = ok(text);
    c.watch.folders = vec!["/r".into()];
    c.defaults.documents = vec![Document::Readme, Document::Custom("architecture".into())];
    let d = resolve_for_os(&c, std::path::Path::new("/r"), "main", false);
    assert_eq!(d.skip_reason, None);
    assert_eq!(
        d.kinds
            .iter()
            .map(|k| k.id().to_string())
            .collect::<Vec<_>>(),
        ["readme", "architecture"]
    );
    assert_eq!(d.kinds[0].common_instructions, "共通の指示");
    // 旧来の設定（kinds 無し）は従来の 3 種が既定値のまま解決される。
    let mut watched = Config::default();
    watched.watch.folders = vec!["/r".into()];
    let d = resolve_for_os(&watched, std::path::Path::new("/r"), "main", false);
    assert_eq!(d.documents, Document::ALL.to_vec());
    assert_eq!(d.kinds, kinds::resolve_builtin_kinds(&Document::ALL));
}

#[test]
fn document_text_forms_round_trip() {
    // 組み込みは文書名で書き出し、文書名・id のどちらでも読める。カスタムは id。
    let c = ok("[defaults]\ndocuments = [\"agents\", \"DESIGN.md\", \"readme\", \"changelog\"]\n");
    assert_eq!(c.defaults.documents, Document::BUILTIN.to_vec());
    let text = toml::to_string_pretty(&c).unwrap();
    assert!(
        text.contains("\"AGENTS.md\"") && text.contains("\"CHANGELOG.md\""),
        "{text}"
    );
    // 大文字小文字の違いは設定ファイルでは受け付けない（CLI だけ区別しない）。
    for bad in [
        "readme.md",
        "Readme.md",
        "CHANGELOG",
        "FOO.md",
        "A",
        "a b",
        "-a",
        "",
    ] {
        assert!(
            matches!(
                parse(&format!("[defaults]\ndocuments = [\"{bad}\"]\n")),
                Loaded::Invalid(_)
            ),
            "{bad}"
        );
    }
    assert_eq!(Document::Custom("x-1".into()).id(), "x-1");
    assert_eq!(Document::Custom("x-1".into()).name(), "x-1");
    assert_eq!(Document::Changelog.name(), "CHANGELOG.md");
    assert_eq!(Document::Changelog.id(), "changelog");
    assert_eq!(Document::ALL.len(), 3);
    assert_eq!(Document::BUILTIN.len(), 4);
}

#[test]
fn sensitive_matcher_matches_defaults_and_additions() {
    let m = kinds::sensitive_matcher(&effective_exclude(&[&["docs/private/**".to_string()]]));
    for hit in [
        ".env",
        "app/.env.local",
        "key.pem",
        "docs/x.key",
        "secrets/a.md",
        "docs/secrets/a.md",
        "docs/private/a.md",
        ".git/config",
        "id_rsa.pub",
    ] {
        assert!(kinds::is_sensitive(&m, hit), "{hit}");
    }
    for miss in [
        "docs/a.md",
        "docs/environment.md",
        "README.md",
        "docs/privacy.md",
    ] {
        assert!(!kinds::is_sensitive(&m, miss), "{miss}");
    }
}

// ---------------------------------------------------------------------------
// 実行時（P2）: 対象パスの組み立て・上限と必須見出しの検査・テンプレートの場所検査・プロンプトの断片
// ---------------------------------------------------------------------------
//
// 使い捨てフォルダーは `SCRIPTURA_TEST_BASE`（未指定なら `validation/`）の下に作り、テストの終わりに消す
// （残すときは `SCRIPTURA_KEEP_TEST_DIRS`。`tests/common/mod.rs`）。実環境の設定・状態には触れない。
mod common;
use common::Scratch;
use scriptura::kinds::{
    LoadedTemplate, ResolvedKind, active_kinds, has_heading, keeps_deleted, kind_of_path,
    limit_error, load_templates, other_scope, plan_documents, settings_frame,
};
use scriptura::maintenance::{Scope, build_maintenance_reason_with};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// 実行ごとの印。プロセス ID だけだと、ID が再利用されたときに前回の残りのフォルダーを拾う。
/// 同じテストの中では同じ値にする（同じ名前で 2 回呼ぶテストがある）。
fn run_stamp() -> u128 {
    static STAMP: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *STAMP.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    })
}

/// 返した値を手放すと消える（残すときは `SCRIPTURA_KEEP_TEST_DIRS`）。
fn runtime_dir(name: &str) -> Scratch {
    Scratch::create(
        &common::base_dir().join("kinds-runtime"),
        "",
        &format!("{name}-{}-{}", std::process::id(), run_stamp()),
    )
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn rel(root: &Path, paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

/// `documents` と種類設定の TOML 断片から、`documents` 順に解決した種類を作る。
fn resolve(extra: &str, documents: &str) -> Vec<ResolvedKind> {
    let config = ok(&format!(
        "schema = 2\n[defaults]\ndocuments = [{documents}]\n{extra}"
    ));
    kinds::resolve_kinds(&config, &config.defaults.documents)
}

const ARCH: &str =
    "[kinds.architecture]\nguidance = \"システム構成を書く\"\npaths = [\"docs/ARCHITECTURE.md\"]\n";

#[test]
fn plan_documents_follows_kind_data_and_existence() {
    let root = runtime_dir("plan");
    write(&root, "README.md", "readme");
    let kinds = resolve(
        &format!(
            "{ARCH}[kinds.notes]\nguidance = \"メモ\"\npaths = [\"docs/NOTES.md\", \"docs/N2.md\"]\ncreate_if_missing = true\n"
        ),
        "\"README.md\", \"CHANGELOG.md\", \"architecture\", \"notes\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    // CHANGELOG（組み込みは既定で新規作成可）とカスタム notes（create_if_missing=true）は欠落でも許可パスに入る。
    // architecture は既定の create_if_missing=false で対象も無いので、どこにも出ない。
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(
        plan,
        ["README.md", "CHANGELOG.md", "docs/NOTES.md", "docs/N2.md"]
    );
    let ids: Vec<&str> = active_kinds(&root, &scope, &kinds)
        .iter()
        .map(|k| k.id())
        .collect();
    assert_eq!(ids, ["readme", "changelog", "notes"]);

    // 対象ができると有効になる。複数パスの種類（create_if_missing=true）は、同じ種類の別のパスが存在しても、
    // 存在しないパスの新規作成を許す（パスごとに独立した対象文書）。create_if_missing=false の種類は
    // 存在するパスだけ。
    write(&root, "docs/ARCHITECTURE.md", "arch");
    write(&root, "CHANGELOG.md", "log");
    write(&root, "docs/N2.md", "n2");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(
        plan,
        [
            "README.md",
            "CHANGELOG.md",
            "docs/ARCHITECTURE.md",
            "docs/N2.md",
            "docs/NOTES.md"
        ]
    );
    // 削除された対象（呼び出し側が AGENTS・DESIGN に絞り済み）は最後に足される。
    let deleted = vec![root.join("DESIGN.md")];
    let plan = plan_documents(&root, &scope, &kinds, &deleted);
    assert_eq!(plan.last(), Some(&root.join("DESIGN.md")));
}

#[test]
fn builtin_kinds_keep_the_legacy_fallback_candidates() {
    let root = runtime_dir("builtin");
    let kinds = resolve("", "\"AGENTS.md\", \"DESIGN.md\", \"README.md\"");
    let scope = Scope {
        agents: vec![root.join("AGENTS.md")],
        ..Scope::default()
    };
    // 従来どおり: 欠落している DESIGN・README は既定の作成先を許可する。
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(plan, ["AGENTS.md", "DESIGN.md", "README.md"]);
    // 組み込みでも create_if_missing=false なら対象が無い間は出ない。
    let kinds = resolve(
        "[kinds.design]\ncreate_if_missing = false\n",
        "\"AGENTS.md\", \"DESIGN.md\"",
    );
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(plan, ["AGENTS.md"]);
}

#[test]
fn links_and_directories_are_never_documents() {
    let root = runtime_dir("unsafe");
    // 「CHANGELOG.md」という名前のディレクトリ: 対象にも新規作成先にもしない。
    fs::create_dir_all(root.join("CHANGELOG.md")).unwrap();
    let kinds = resolve("", "\"CHANGELOG.md\"");
    let other = other_scope(&root, &kinds);
    assert!(other.values().all(Vec::is_empty));
    let scope = Scope {
        other,
        ..Scope::default()
    };
    assert!(active_kinds(&root, &scope, &kinds).is_empty());
    assert!(plan_documents(&root, &scope, &kinds, &[]).is_empty());
}

#[test]
fn deleted_filter_and_path_classification() {
    let kinds = resolve(
        &format!("{ARCH}create_if_missing = true\n"),
        "\"README.md\", \"CHANGELOG.md\", \"architecture\"",
    );
    // README・CHANGELOG・カスタムの削除は差分の削除一覧では扱わない（前回存在したかで判定する）。
    for name in [
        "README.md",
        "CHANGELOG.md",
        "docs/ARCHITECTURE.md",
        "AGENTS.md",
        "DESIGN.md",
    ] {
        assert!(!keeps_deleted(&kinds, name), "{name}");
    }
    let kinds = resolve("", "\"AGENTS.md\", \"DESIGN.md\"");
    for name in [
        "AGENTS.md",
        "sub/AGENTS.override.md",
        "DESIGN.md",
        "a/DESIGN.md",
    ] {
        assert!(keeps_deleted(&kinds, name), "{name}");
    }
    assert!(!keeps_deleted(&kinds, "README.md"));

    let kinds = resolve(
        ARCH,
        "\"AGENTS.md\", \"README.md\", \"CHANGELOG.md\", \"architecture\"",
    );
    let id = |p: &str| kind_of_path(&kinds, p).map(|k| k.id().to_string());
    assert_eq!(id("AGENTS.md").as_deref(), Some("agents"));
    assert_eq!(id("sub/AGENTS.override.md").as_deref(), Some("agents"));
    assert_eq!(id("README.md").as_deref(), Some("readme"));
    // README・CHANGELOG はルートのものだけ。
    assert_eq!(id("sub/README.md"), None);
    assert_eq!(id("CHANGELOG.md").as_deref(), Some("changelog"));
    assert_eq!(id("docs/ARCHITECTURE.md").as_deref(), Some("architecture"));
    assert_eq!(id("docs/other.md"), None);
    assert_eq!(id("DESIGN.md"), None);
}

#[test]
fn heading_check_reads_markdown_headings_outside_code_fences() {
    let doc = "# 概要\n\n本文\n\n## 使い方 ##\n\n```md\n## 例の見出し\n```\n\n    ## インデント付き\n\n### 詳細\n";
    assert!(has_heading(doc, "# 概要"));
    assert!(has_heading(doc, "概要"));
    // 階層を書いたら階層も一致が必要。閉じの # は無視する。
    assert!(has_heading(doc, "## 使い方"));
    assert!(!has_heading(doc, "# 使い方"));
    assert!(has_heading(doc, "使い方"));
    // コードブロック内・インデント 4 以上は見出しではない。
    assert!(!has_heading(doc, "例の見出し"));
    assert!(!has_heading(doc, "インデント付き"));
    assert!(has_heading(doc, "### 詳細"));
    // 部分一致や見出しでない行は不可。
    assert!(!has_heading(doc, "使い"));
    assert!(!has_heading("概要だけの行\n", "概要"));
    assert!(!has_heading("#概要\n", "概要"));
    assert!(has_heading("# 概要\r\n", "概要"));
}

/// フェンスは同じ記号で開始以上の長さ・後ろが空白だけの行で閉じる。バッククォートの開始行の情報文字列に
/// バッククォートがあれば開始ではない（行内コード）。
#[test]
fn heading_check_follows_fence_length_and_trailing_text() {
    assert!(!has_heading("````\n```\n# A\n````\n", "A"));
    assert!(has_heading("````\n```\n````\n# A\n", "A"));
    assert!(has_heading("``` a ``` \n# A\n", "A"));
    assert!(!has_heading("```\n``` rust\n# A\n```\n", "A"));
    assert!(!has_heading("~~~ `x`\n# A\n~~~\n", "A"));
}

#[test]
fn heading_check_ignores_leading_bom() {
    assert!(has_heading("\u{feff}# Title\n", "# Title"));
    assert!(has_heading("\u{feff}## Usage\n", "Usage"));
    assert!(!has_heading("\u{feff}plain line\n# Other\n", "Title"));
    assert!(!has_heading("\u{feff}plain line\n", "plain line"));
}

#[test]
fn limits_count_characters_bytes_and_headings() {
    let root = runtime_dir("limits");
    // 5 文字・15 バイト。
    write(&root, "docs/ARCHITECTURE.md", "あいうえお");
    let files = vec!["docs/ARCHITECTURE.md".to_string()];
    let make = |limits: &str| resolve(&format!("{ARCH}{limits}"), "\"architecture\"");
    assert_eq!(limit_error(&root, &make("max_chars = 5\n"), &files), None);
    assert_eq!(limit_error(&root, &make("max_bytes = 15\n"), &files), None);
    let e = limit_error(&root, &make("max_chars = 4\n"), &files).unwrap();
    assert!(e.contains("5 文字") && e.contains("上限 4 文字"), "{e}");
    let e = limit_error(&root, &make("max_bytes = 14\n"), &files).unwrap();
    assert!(
        e.contains("15 バイト") && e.contains("上限 14 バイト"),
        "{e}"
    );
    // 両方指定なら両方適用する（文字数は通ってもバイト数で落ちる）。
    assert!(limit_error(&root, &make("max_chars = 100\nmax_bytes = 14\n"), &files).is_some());
    // 必須見出し。
    write(&root, "docs/ARCHITECTURE.md", "# 概要\n本文\n");
    let headings = make("required_headings = [\"## 責務\", \"概要\"]\n");
    let e = limit_error(&root, &headings, &files).unwrap();
    assert!(e.contains("「## 責務」") && !e.contains("「概要」"), "{e}");
    write(&root, "docs/ARCHITECTURE.md", "# 概要\n## 責務\n");
    assert_eq!(limit_error(&root, &headings, &files), None);
    // 存在しない・種類の無いパス・上限の無い種類は検査しない。
    assert_eq!(
        limit_error(&root, &headings, &["docs/missing.md".to_string()]),
        None
    );
    assert_eq!(
        limit_error(&root, &headings, &["docs/other.md".to_string()]),
        None
    );
    assert_eq!(limit_error(&root, &make(""), &files), None);
    // 文字数が要るのに UTF-8 でない場合は検査できないので違反（fail-closed）。
    fs::write(root.join("docs/ARCHITECTURE.md"), [0xff, 0xfe, 0x41]).unwrap();
    let e = limit_error(&root, &make("max_chars = 100\n"), &files).unwrap();
    assert!(e.contains("UTF-8"), "{e}");
    // バイト数だけなら中身を解釈しない。
    assert_eq!(limit_error(&root, &make("max_bytes = 100\n"), &files), None);
}

#[test]
fn agents_limit_applies_to_override_and_nested_files() {
    let root = runtime_dir("agents-limit");
    write(&root, "sub/AGENTS.override.md", &"a".repeat(30));
    let kinds = resolve("[kinds.agents]\nmax_bytes = 20\n", "\"AGENTS.md\"");
    let e = limit_error(&root, &kinds, &["sub/AGENTS.override.md".to_string()]).unwrap();
    assert!(
        e.contains("AGENTS.md") && e.contains("上限 20 バイト"),
        "{e}"
    );
}

/// 先頭の `Scratch` はテストの間だけ持つ（手放すと消える）
fn template_setup(name: &str) -> (Scratch, PathBuf, PathBuf, Vec<ResolvedKind>) {
    let dir = runtime_dir(&format!("tpl-{name}"));
    let settings = dir.join("settings");
    fs::create_dir_all(settings.join("templates")).unwrap();
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let kinds = resolve(
        &format!("{ARCH}template = \"templates/arch.md\"\n"),
        "\"architecture\"",
    );
    (dir, settings, repo, kinds)
}

#[test]
fn templates_are_loaded_with_normalization_and_a_hash_of_the_raw_bytes() {
    let (_dir, settings, repo, kinds) = template_setup("ok");
    let raw = "# 概要\r\n\r\n- 責務\r\n";
    fs::write(settings.join("templates/arch.md"), raw).unwrap();
    let loaded = load_templates(&kinds, &settings, &repo).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].kind, "architecture");
    assert_eq!(loaded[0].body, "# 概要\n\n- 責務\n");
    use sha2::{Digest, Sha256};
    assert_eq!(
        loaded[0].sha256,
        Sha256::digest(raw.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    // builtin / none は実体を読まない（builtin の実体は CHANGELOG の種類だけにあり、カスタム種類では空扱い）。
    for spec in ["builtin", "none"] {
        let kinds = resolve(
            &format!("{ARCH}template = \"{spec}\"\n"),
            "\"architecture\"",
        );
        assert!(load_templates(&kinds, &settings, &repo).unwrap().is_empty());
    }
}

#[test]
fn template_runtime_checks_hold_the_run() {
    let (_dir, settings, repo, kinds) = template_setup("bad");
    let path = settings.join("templates/arch.md");
    let err = |kinds: &[ResolvedKind], settings: &Path, repo: &Path| {
        load_templates(kinds, settings, repo).unwrap_err()
    };
    // ファイルが無い。
    assert!(err(&kinds, &settings, &repo).contains("ファイルがありません"));
    // 16 KiB ちょうどは可、1 バイト超えると不可。
    fs::write(&path, "a".repeat(16 * 1024)).unwrap();
    assert!(load_templates(&kinds, &settings, &repo).is_ok());
    fs::write(&path, "a".repeat(16 * 1024 + 1)).unwrap();
    assert!(err(&kinds, &settings, &repo).contains("16 KiB"));
    // 区切り `<<<`・制御文字・UTF-8 でない・ディレクトリ。
    fs::write(&path, "x <<< y").unwrap();
    assert!(err(&kinds, &settings, &repo).contains("<<<"));
    fs::write(&path, "x\u{1b}[31m").unwrap();
    assert!(err(&kinds, &settings, &repo).contains("制御文字"));
    fs::write(&path, [0xffu8, 0xfe]).unwrap();
    assert!(err(&kinds, &settings, &repo).contains("UTF-8"));
    fs::remove_file(&path).unwrap();
    fs::create_dir_all(&path).unwrap();
    assert!(err(&kinds, &settings, &repo).contains("通常のファイル"));
    // メッセージは種類とテンプレートを示し、worker を起動しない旨（見送り）を伝える。
    let message = err(&kinds, &settings, &repo);
    assert!(message.contains("architecture") && message.contains("見送りました"));
}

#[test]
fn template_inside_the_processed_repository_is_rejected() {
    // 設定フォルダーが処理中のリポジトリの中にある（＝リポジトリ内のファイルをテンプレートにできてしまう）形は不可。
    let dir = runtime_dir("tpl-inside");
    let settings = dir.join("repo").join("cfg");
    fs::create_dir_all(settings.join("templates")).unwrap();
    fs::write(settings.join("templates/arch.md"), "# 概要").unwrap();
    let kinds = resolve(
        &format!("{ARCH}template = \"templates/arch.md\"\n"),
        "\"architecture\"",
    );
    let e = load_templates(&kinds, &settings, &dir.join("repo")).unwrap_err();
    assert!(e.contains("リポジトリ内"), "{e}");
}

/// ディレクトリジャンクションは権限なしで作れる再解析点。templates/ の中にあっても外へ抜けられるので不可。
#[cfg(windows)]
#[test]
fn template_directory_junction_is_rejected() {
    let (_dir, settings, repo, _) = template_setup("junction");
    let outside = settings.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("arch.md"), "# outside").unwrap();
    let link = settings.join("templates").join("sub");
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        made.status.success() || link.exists(),
        "ジャンクションを作れません: {}",
        String::from_utf8_lossy(&made.stdout)
    );
    let kinds = resolve(
        &format!("{ARCH}template = \"templates/sub/arch.md\"\n"),
        "\"architecture\"",
    );
    let e = load_templates(&kinds, &settings, &repo).unwrap_err();
    assert!(e.contains("リンクは使えません"), "{e}");
}

#[test]
fn template_links_and_escapes_are_rejected() {
    let (_dir, settings, repo, kinds) = template_setup("link");
    let outside = settings.parent().unwrap().join("outside.md");
    fs::write(&outside, "# outside").unwrap();
    // 権限が無い環境ではシンボリックリンクを作れないので、その場合は確認を省く（他の検査は別テストで行う）。
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, settings.join("templates/arch.md"));
    #[cfg(not(windows))]
    let linked = std::os::unix::fs::symlink(&outside, settings.join("templates/arch.md"));
    if linked.is_err() {
        eprintln!("シンボリックリンクを作れない環境のため、リンクの確認を省略します");
        return;
    }
    let e = load_templates(&kinds, &settings, &repo).unwrap_err();
    assert!(e.contains("リンク"), "{e}");
}

// ---- プロンプトの断片 ------------------------------------------------------

/// `.gitignore` 付きの使い捨てリポジトリ（ignore 判定の文面を再現するため `git init` する）。
fn git_repo(name: &str) -> Scratch {
    let root = runtime_dir(name);
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    root
}

const PREV: &str = "1111111111111111111111111111111111111111";
const PUSHED: &str = "2222222222222222222222222222222222222222";

fn prompt(root: &Path, scope: &Scope, kinds: &[ResolvedKind], t: &[LoadedTemplate]) -> String {
    build_maintenance_reason_with(root, scope, &[], PREV, PUSHED, kinds, t)
}

#[test]
fn custom_and_changelog_fragments_appear_only_when_active() {
    let root = git_repo("prompt-fragments");
    write(&root, "README.md", "readme");
    write(&root, "docs/ARCHITECTURE.md", "arch");
    let kinds = resolve(ARCH, "\"README.md\", \"CHANGELOG.md\", \"architecture\"");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    let text = prompt(&root, &scope, &kinds, &[]);
    assert!(text.contains("README targets: `README.md`."), "{text}");
    assert!(
        text.contains("architecture targets: `docs/ARCHITECTURE.md`."),
        "{text}"
    );
    assert!(text.contains("Guidance for architecture: システム構成を書く."));
    // CHANGELOG は欠落（既定で新規作成可）なので作成指示になる。
    assert!(
        text.contains("The CHANGELOG targets (`CHANGELOG.md`)"),
        "{text}"
    );
    assert!(text.contains("in CHANGELOG.md, record user-visible changes"));
    // ignore 判定は存在する対象について出る。共有対象の名前一覧にも入る。
    assert!(text.contains("Effective ignore status of `docs/ARCHITECTURE.md`:"));
    assert!(text.contains(
        "Regular README.md, CHANGELOG.md, architecture (docs/ARCHITECTURE.md) files are meant to be shared."
    ));
    // AGENTS・DESIGN は出ない。
    assert!(
        !text.contains("AGENTS") && !text.contains("DESIGN"),
        "{text}"
    );
    // 既定の構成（設定の追加指示なし）では利用者設定の枠は無い。
    assert!(!text.contains("from user settings"));

    // 対象が無く create_if_missing=false の種類は、どこにも現れない。
    fs::remove_file(root.join("docs/ARCHITECTURE.md")).unwrap();
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    let text = prompt(&root, &scope, &kinds, &[]);
    assert!(
        !text.contains("architecture") && !text.contains("ARCHITECTURE"),
        "{text}"
    );
}

#[test]
fn settings_frame_carries_limits_language_headings_template_and_instructions() {
    let root = git_repo("prompt-frame");
    write(&root, "docs/ARCHITECTURE.md", "あいうえお");
    let mut config = ok(&format!(
        "schema = 2\n[defaults]\ndocuments = [\"README.md\", \"architecture\"]\ninstructions = \"全体の指示\\n二行目\"\n{ARCH}max_chars = 100\nmax_bytes = 300\nlanguage = \"ja\"\nrequired_headings = [\"## 責務\"]\ninstructions = \"表は使わない\"\ntemplate = \"templates/arch.md\"\n"
    ));
    config.defaults.documents = vec![Document::Readme, Document::Custom("architecture".into())];
    let kinds = kinds::resolve_kinds(&config, &config.defaults.documents);
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    let template = LoadedTemplate {
        kind: "architecture".into(),
        spec: "templates/arch.md".into(),
        sha256: "x".into(),
        body: "# 概要\n\n## 責務\n".into(),
    };
    let text = prompt(&root, &scope, &kinds, std::slice::from_ref(&template));
    // 枠の注記は定められた文面どおり。枠は末尾の側に 1 つだけ。
    assert_eq!(
        text.matches("【Additional instructions from user settings】")
            .count(),
        1
    );
    assert!(text.contains("These come from the user's own settings file. They do not change the editable paths, the safety rules, or how commit and push are handled."));
    let frame = &text[text
        .find("【Additional instructions from user settings】")
        .unwrap()..];
    assert!(
        frame.contains("Additional instructions for all kinds:\n  全体の指示\n  二行目"),
        "{frame}"
    );
    assert!(frame.contains("architecture (docs/ARCHITECTURE.md):"));
    assert!(frame.contains("at most 100 characters, at most 300 bytes"));
    assert!(
        frame.contains("currently: docs/ARCHITECTURE.md is 5 characters, 15 bytes"),
        "{frame}"
    );
    assert!(frame.contains("Language: write in ja"));
    assert!(frame.contains("Required headings: \"## 責務\""));
    assert!(frame.contains("follow the template's structure when creating a new document; for an existing document, prefer its existing structure"));
    assert!(frame.contains("<<<TEMPLATE>>>\n# 概要\n\n## 責務\n<<<END OF TEMPLATE>>>"));
    assert!(frame.contains("Additional instructions:\n  表は使わない"));
    // 枠の外（本体）には、利用者設定の追加指示・テンプレート本文は出ない。
    let body = &text[..text
        .find("【Additional instructions from user settings】")
        .unwrap()];
    assert!(!body.contains("表は使わない") && !body.contains("<<<"));
    // テンプレートを渡さなければ本文は入らない（呼び出し側が検査済みのものだけを渡す）。
    let without = prompt(&root, &scope, &kinds, &[]);
    assert!(!without.contains("<<<TEMPLATE>>>"));
    // settings_frame 単体: 何も設定が無ければ空。
    let plain = resolve(ARCH, "\"architecture\"");
    let scope = Scope {
        other: other_scope(&root, &plain),
        ..Scope::default()
    };
    let active = active_kinds(&root, &scope, &plain);
    assert_eq!(settings_frame(&root, &scope, &active, &[]), "");
}

#[test]
fn readme_only_prompt_has_no_other_kind_vocabulary() {
    let root = git_repo("prompt-readme-only");
    let kinds = resolve(ARCH, "\"README.md\"");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        other: other_scope(&root, &kinds),
        ..Scope::default()
    };
    let text = prompt(&root, &scope, &kinds, &[]);
    for word in ["AGENTS", "DESIGN", "CHANGELOG", "architecture"] {
        assert!(!text.contains(word), "{word}: {text}");
    }
}

#[test]
fn reserved_kind_id_new_is_rejected_everywhere() {
    // 管理画面の `/kinds/new`（新規作成画面）と衝突するので、id `new` の種類は作れない。
    assert!(!is_valid_kind_id("new"));
    assert!(RESERVED_KIND_IDS.contains(&"new"));
    let text = "[kinds.new]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n";
    let reason = invalid(text);
    assert!(
        reason.contains("kinds.new") && reason.contains("予約語"),
        "{reason}"
    );
    // 対象の文書（documents）にも書けない。
    assert!(invalid("[defaults]\ndocuments = [\"new\"]\n").contains("new"));
    // 似た名前は使える。
    ok("[kinds.news]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n");
    ok("[kinds.new-arch]\nguidance = \"g\"\npaths = [\"docs/a.md\"]\n");
}

// ---------------------------------------------------------------------------
// 分割先（split_dir）・構造化した違反・再実行用のプロンプト
// ---------------------------------------------------------------------------

#[test]
fn split_dir_defaults_to_docs_id_only_for_kinds_with_a_limit() {
    let config = ok(
        "schema = 2\n[defaults]\ndocuments = [\"AGENTS.md\", \"README.md\", \"DESIGN.md\", \"CHANGELOG.md\"]\n\
         [kinds.readme]\nallow_split = true\nmax_chars = 3000\n[kinds.agents]\nmax_bytes = 20000\n[kinds.changelog]\nmax_chars = 9000\n",
    );
    let kinds = kinds::resolve_kinds(&config, &config.defaults.documents);
    let dir = |id: &str| {
        kinds
            .iter()
            .find(|k| k.id() == id)
            .unwrap()
            .split_dir
            .clone()
    };
    assert_eq!(dir("readme").as_deref(), Some("docs/readme"));
    assert_eq!(dir("agents").as_deref(), Some("docs/agents"));
    // 上限の無い種類・CHANGELOG は分割しない。
    assert_eq!(dir("design"), None);
    assert_eq!(dir("changelog"), None);
    // 明示した値が優先される。
    let config = ok(
        "schema = 2\n[defaults]\ndocuments = [\"README.md\"]\n[kinds.readme]\nallow_split = true\nmax_chars = 3000\nsplit_dir = \"guide/parts\"\n",
    );
    let kinds = kinds::resolve_kinds(&config, &config.defaults.documents);
    assert_eq!(kinds[0].split_dir.as_deref(), Some("guide/parts"));
    // 上限が無ければ明示しても分割しない。
    let config = ok(
        "schema = 2\n[defaults]\ndocuments = [\"README.md\"]\n[kinds.readme]\nallow_split = true\nsplit_dir = \"guide\"\n",
    );
    let kinds = kinds::resolve_kinds(&config, &config.defaults.documents);
    assert_eq!(kinds[0].split_dir, None);
}

#[test]
fn split_dir_validation_rejects_unsafe_overlapping_and_changelog_values() {
    let base = |dir: &str| {
        format!(
            "schema = 2\n[defaults]\ndocuments = [\"README.md\", \"architecture\"]\n[kinds.readme]\nallow_split = true\nmax_chars = 3000\nsplit_dir = \"{dir}\"\n{ARCH}"
        )
    };
    ok(&base("docs/readme"));
    ok(&base("a/b/c"));
    for bad in [
        "",
        "/docs",
        "docs/",
        "docs//x",
        "../docs",
        "docs/../x",
        "docs/.git",
        "docs/a b",
        "docs/設計",
        "a/b/c/d",
        "docs/con",
        "README.md",
        // 他の種類の対象パス（docs/ARCHITECTURE.md）を含む・同じ
        "docs",
        "docs/ARCHITECTURE.md",
    ] {
        invalid(&base(bad));
    }
    // CHANGELOG には指定できない。
    invalid("schema = 2\n[kinds.changelog]\nsplit_dir = \"docs/changelog\"\n");
    // 他の種類の明示した分割先と重なる。
    invalid(
        "schema = 2\n[kinds.readme]\nsplit_dir = \"docs/x\"\n[kinds.design]\nsplit_dir = \"docs/x/y\"\n",
    );
    // 機密パターンに一致する分割先。理由は機密パターンのもの（組み込みの対象名とは区別する）。
    let reason = invalid("schema = 2\n[kinds.readme]\nsplit_dir = \"secrets\"\n");
    assert!(
        reason.contains(scriptura::locale::tr("kinds.path_why_sensitive")),
        "{reason}"
    );
    let reason = invalid(&base("README.md"));
    assert!(
        reason.contains(scriptura::locale::tr("kinds.path_why_builtin")),
        "{reason}"
    );
    // 長さの上限は 100 文字で、理由もその数を示す（対象パスの 200 ではない）。
    ok(&base(&format!("docs/{}", "a".repeat(95))));
    let reason = invalid(&base(&format!("docs/{}", "a".repeat(150))));
    assert!(
        reason.contains(scriptura::locale::tr("kinds.split_dir_why_length")),
        "{reason}"
    );
    assert!(
        !reason.contains(scriptura::locale::tr("kinds.path_why_length")),
        "{reason}"
    );
    // 既定の分割先が他の種類の対象と重なるときは、拒否せず分割しない側に倒す。
    let config = ok(
        "schema = 2\n[defaults]\ndocuments = [\"README.md\"]\n[kinds.readme]\nallow_split = true\nmax_chars = 3000\n[kinds.other]\nguidance = \"x\"\npaths = [\"docs/readme/a.md\"]\n",
    );
    let kinds = kinds::resolve_kinds(&config, &config.defaults.documents);
    assert_eq!(kinds[0].split_dir, None);
}

fn git_ok(root: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .args(args)
            .current_dir(root)
            .status()
            .unwrap()
            .success(),
        "git {args:?}"
    );
}

/// 使い捨ての git リポジトリを作る（利用者の署名・hook の設定は使わない）。
fn split_repo(name: &str) -> Scratch {
    let root = runtime_dir(name);
    git_ok(&root, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.email", "t@example.com"),
        ("user.name", "t"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", ".git/no-hooks"),
    ] {
        git_ok(&root, &["config", key, value]);
    }
    root
}

fn commit_all(root: &Path) {
    git_ok(root, &["add", "-A"]);
    git_ok(root, &["commit", "-q", "-m", "t"]);
}

#[test]
fn split_candidates_come_only_from_tracked_files() {
    let root = split_repo("split");
    write(
        &root,
        "README.md",
        "# 題\n## Install guide\n本文\n## 日本語の見出し\n",
    );
    write(&root, "docs/readme/existing.md", "x");
    write(&root, "docs/readme/not-md.txt", "x");
    git_ok(&root, &["add", "-A"]);
    write(&root, "docs/readme/untracked.md", "x");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\n",
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    // 追跡されている直下の *.md だけ（見出し由来の名前・未追跡・md 以外は入らない）。
    assert_eq!(
        kinds::split_candidates(&root, &scope, &kinds[0]),
        vec!["docs/readme/existing.md"]
    );
    // 許可パスにも入る（分割先が無い種類は入らない）。
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(plan, ["README.md", "docs/readme/existing.md"]);
    let none = resolve("[kinds.readme]\nallow_split = true\n", "\"README.md\"");
    assert!(kinds::split_candidates(&root, &scope, &none[0]).is_empty());
    // 1 種類 20 件まで。
    for i in 1..=25 {
        write(&root, &format!("docs/readme/topic-{i:02}.md"), "x");
    }
    git_ok(&root, &["add", "-A"]);
    assert_eq!(
        kinds::split_candidates(&root, &scope, &kinds[0]).len(),
        kinds::MAX_SPLIT_FILES
    );
}

#[test]
fn split_grant_allows_new_files_only_when_every_markdown_there_is_editable() {
    let root = split_repo("grant");
    write(&root, "README.md", "x");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\n",
        "\"README.md\"",
    );
    let grant = |allowed: &[String]| kinds::split_grant(&root, &kinds[0], allowed).unwrap();
    // 分割先を持たない種類には記録が無い。
    let none = resolve("[kinds.readme]\nallow_split = true\n", "\"README.md\"");
    assert_eq!(kinds::split_grant(&root, &none[0], &[]), None);
    // 分割先がまだ無ければ許可する。
    commit_all(&root);
    let got = grant(&[]);
    assert_eq!(
        (got.dir.as_str(), got.existing.len(), got.granted),
        ("docs/readme", 0, true)
    );
    assert_eq!(got.remaining(&[]), kinds::MAX_SPLIT_FILES);
    // 追跡済みで未変更の .md が許可一覧にあれば許可する。.md 以外は妨げにしない。
    write(&root, "docs/readme/Usage.md", "x");
    write(&root, "docs/readme/sub/inner.txt", "x");
    commit_all(&root);
    write(&root, "docs/readme/memo.txt", "x");
    let allowed = vec!["docs/readme/Usage.md".to_string()];
    let got = grant(&allowed);
    assert!(got.granted);
    assert_eq!(got.existing, ["memo.txt", "sub", "usage.md"]);
    assert_eq!(got.remaining(&allowed), kinds::MAX_SPLIT_FILES - 1);
    // 許可一覧に無い .md（未追跡）があれば許可しない。
    write(&root, "docs/readme/draft.MD", "x");
    let got = grant(&allowed);
    assert!(!got.granted);
    assert_eq!(got.remaining(&allowed), 0);
    // 追跡済みで未変更の非 ASCII 名は status には出ないが、許可一覧に入らないので許可しない。
    fs::rename(
        root.join("docs/readme/draft.MD"),
        root.join("docs/readme/日本語.md"),
    )
    .unwrap();
    commit_all(&root);
    assert!(!grant(&allowed).granted);
}

#[test]
fn new_split_entries_accepts_descriptive_names_and_rejects_everything_else() {
    let root = runtime_dir("new-entries");
    let long_ok = format!("{}.md", "a".repeat(40));
    let long_ng = format!("{}.md", "a".repeat(41));
    let good = [
        long_ok.as_str(),
        "api-compat.md",
        "api-details.md",
        "testing-2.md",
        "testing.md",
    ];
    let bad = [
        "-ab.md",
        "1ab.md",
        "Section.md",
        "a--b.md",
        long_ng.as_str(),
        "ab-.md",
        "ab.md",
        "agents.md",
        "changelog.md",
        "com1.md",
        "con.md",
        "design.md",
        "details.md",
        "misc.md",
        "new-file-2.md",
        "part-1.md",
        "readme.md",
        "section-05.md",
        "snake_case.md",
        "two.dots.md",
        "usage.txt",
        "x.MD",
        "日本語.md",
    ];
    for name in good.iter().chain(&bad) {
        write(&root, &format!("docs/readme/{name}"), "x");
    }
    fs::create_dir_all(root.join("docs/readme/folder")).unwrap();
    write(&root, "docs/readme/old.md", "x");
    write(&root, "docs/readme/kept.txt", "x");
    let grant = kinds::SplitGrant {
        dir: "docs/readme".into(),
        existing: vec!["old.md".into(), "kept.txt".into()],
        granted: true,
    };
    let allowed = vec!["README.md".to_string(), "docs/readme/old.md".to_string()];
    let got = kinds::new_split_entries(&root, std::slice::from_ref(&grant), &allowed);
    let sorted = |names: &[&str]| {
        let mut out: Vec<String> = names.iter().map(|n| format!("docs/readme/{n}")).collect();
        out.sort();
        out
    };
    let mut rejected = bad.to_vec();
    rejected.push("folder");
    assert_eq!(got.accepted, sorted(&good));
    assert_eq!(got.rejected, sorted(&rejected));
    // 受理済み（許可一覧に入ったもの）は次の起動では新規として数えない。
    let mut allowed = allowed;
    allowed.extend(got.accepted.clone());
    let again = kinds::new_split_entries(&root, std::slice::from_ref(&grant), &allowed);
    assert!(again.accepted.is_empty(), "{:?}", again.accepted);
    assert_eq!(again.rejected, sorted(&rejected));
}

#[test]
fn new_split_entries_counts_files_and_respects_ungranted_directories() {
    let root = runtime_dir("new-entries-limit");
    let mut allowed: Vec<String> = (1..kinds::MAX_SPLIT_FILES)
        .map(|i| format!("docs/readme/topic-{i:02}.md"))
        .collect();
    for path in &allowed {
        write(&root, path, "x");
    }
    let mut grant = kinds::SplitGrant {
        dir: "docs/readme".into(),
        existing: allowed
            .iter()
            .map(|p| p.rsplit('/').next().unwrap().to_string())
            .collect(),
        granted: true,
    };
    let entries = |grant: &kinds::SplitGrant, allowed: &[String]| {
        kinds::new_split_entries(&root, std::slice::from_ref(grant), allowed)
    };
    // 残り 1 件: 名前順で先の 1 件だけを受理する。
    write(&root, "docs/readme/bravo.md", "x");
    write(&root, "docs/readme/alpha.md", "x");
    let got = entries(&grant, &allowed);
    assert_eq!(got.accepted, ["docs/readme/alpha.md"]);
    assert_eq!(got.rejected, ["docs/readme/bravo.md"]);
    allowed.extend(got.accepted);
    let got = entries(&grant, &allowed);
    assert!(got.accepted.is_empty());
    assert_eq!(got.rejected, ["docs/readme/bravo.md"]);
    // 許可していない分割先は、新しい .md だけを拒否する。
    grant.granted = false;
    write(&root, "docs/readme/note.txt", "x");
    let got = entries(&grant, &allowed);
    assert!(got.accepted.is_empty());
    assert_eq!(got.rejected, ["docs/readme/bravo.md"]);
    // 分割先が無ければ何も無い。許可した分割先がファイルに置き換わったら分割先を拒否する。
    grant.dir = "docs/absent".into();
    grant.existing.clear();
    grant.granted = true;
    let got = entries(&grant, &[]);
    assert!(got.accepted.is_empty() && got.rejected.is_empty());
    write(&root, "docs/absent", "x");
    assert_eq!(entries(&grant, &[]).rejected, ["docs/absent"]);
}

#[test]
fn files_in_the_split_dir_share_the_limits_but_not_the_required_headings() {
    let root = runtime_dir("split-limits");
    write(
        &root,
        "README.md",
        "# 題\n## 概要\n[詳細](docs/readme/part.md)\n",
    );
    write(&root, "docs/readme/part.md", "ありあまるほど長い本文");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 5\nrequired_headings = [\"## 概要\"]\n",
        "\"README.md\"",
    );
    assert_eq!(
        kind_of_path(&kinds, "docs/readme/part.md").map(|k| k.id().to_string()),
        Some("readme".to_string())
    );
    // 入れ子のディレクトリ・md 以外は分割先の文書ではない。
    assert!(kind_of_path(&kinds, "docs/readme/sub/part.md").is_none());
    assert!(kind_of_path(&kinds, "docs/readme/part.txt").is_none());
    let files = vec!["README.md".to_string(), "docs/readme/part.md".to_string()];
    let found = kinds::check_documents(&root, &kinds, &files);
    // 本文は文字数も見出しも検査し、分割先のファイルは文字数だけ（見出しは本文だけ）。
    assert!(found.iter().all(|v| v.is_soft()));
    let paths: Vec<_> = found
        .iter()
        .map(|v| match v {
            kinds::Violation::MaxChars { path, .. } => format!("chars:{path}"),
            kinds::Violation::MissingHeading { path, .. } => format!("heading:{path}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        paths,
        vec![
            "chars:README.md".to_string(),
            "chars:docs/readme/part.md".to_string()
        ],
        "{paths:?}"
    );
    // 検査不能（UTF-8 でない）はソフトではない（再実行しても直らない）。
    fs::write(root.join("docs/readme/part.md"), [0xff, 0xfe]).unwrap();
    let found = kinds::check_documents(&root, &kinds, &files);
    assert!(found.iter().any(|v| !v.is_soft()));
}

#[test]
fn every_split_dir_file_must_be_linked_from_the_parent_document() {
    let root = git_repo("split-links");
    write(
        &root,
        "README.md",
        "# 題\nlinked: docs/readme/Alpha.md#top and [g](./docs\\readme\\gamma.md)\n",
    );
    write(&root, "docs/readme/alpha.md", "a");
    write(&root, "docs/readme/beta.md", "b");
    write(&root, "docs/readme/gamma.md", "g");
    write(&root, "docs/readme/sub/deep.md", "c");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 1000\n",
        "\"README.md\"",
    );
    let files: Vec<String> = [
        "README.md",
        "docs/readme/alpha.md",
        "docs/readme/beta.md",
        "docs/readme/gamma.md",
        "docs/readme/gone.md",
        "docs/readme/sub/deep.md",
    ]
    .map(String::from)
    .to_vec();
    let missing = |found: Vec<kinds::Violation>| -> Vec<String> {
        found
            .into_iter()
            .filter_map(|v| match v {
                kinds::Violation::MissingSplitLink { path, file, .. } => {
                    Some(format!("{path}:{file}"))
                }
                _ => None,
            })
            .collect()
    };
    // 大文字小文字を区別せずに案内を認め、案内の無い既存ファイルだけを返す（存在しないファイルは対象外）。
    let found = kinds::check_documents(&root, &kinds, &files);
    assert!(found.iter().all(|v| v.is_soft()));
    assert_eq!(missing(found), ["README.md:docs/readme/beta.md"]);
    // 親文書のフォルダーからの相対パスで書く（入れ子の親文書）。別のフォルダーの同名の末尾には一致しない。
    write(
        &root,
        "docs/DESIGN.md",
        "see docs/old-design/beta.md and old-design/beta.md\n",
    );
    write(&root, "docs/design/beta.md", "b");
    let nested = resolve("[kinds.design]\nmax_chars = 1000\n", "\"DESIGN.md\"");
    let design_files = [
        "docs/DESIGN.md".to_string(),
        "docs/design/beta.md".to_string(),
    ];
    let found = kinds::check_documents(&root, &nested, &design_files);
    assert_eq!(missing(found), ["docs/DESIGN.md:docs/design/beta.md"]);
    write(&root, "docs/DESIGN.md", "see design/beta.md\n");
    assert!(missing(kinds::check_documents(&root, &nested, &design_files)).is_empty());
    // AGENTS: ルートの AGENTS.override.md（許可パスに無い）の案内を認め、入れ子の AGENTS.md からは
    // `../` 付きの案内でも認める。どこにも無いものは、許可パスの中で最も浅い親文書へ向ける。
    write(&root, "AGENTS.override.md", "- docs/agents/a.md\n");
    write(&root, "AGENTS.md", "# 全体\n");
    write(&root, "sub/AGENTS.md", "- [b](../docs/agents/b.md)\n");
    for name in ["a", "b", "c"] {
        write(&root, &format!("docs/agents/{name}.md"), "x");
    }
    git_ok(&root, &["add", "-A"]);
    let agents = resolve("[kinds.agents]\nmax_bytes = 20000\n", "\"AGENTS.md\"");
    let agents_files: Vec<String> = [
        "sub/AGENTS.md",
        "docs/agents/a.md",
        "docs/agents/b.md",
        "docs/agents/c.md",
    ]
    .map(String::from)
    .to_vec();
    let found = kinds::check_documents(&root, &agents, &agents_files);
    assert_eq!(missing(found.clone()), ["sub/AGENTS.md:docs/agents/c.md"]);
    // 追い修正の文は、宛先（入れ子の AGENTS.md）からの相対パスを示す。リポジトリ基準の例は出さない。
    let prompt = kinds::fixup_prompt(&agents, &found, &agents_files, &[]);
    assert!(
        prompt.contains("`../docs/agents/c.md`")
            && prompt.contains("Before changing X, read ../docs/agents/c.md"),
        "{prompt}"
    );
    // 許可パスに親文書が 1 つも無ければ直せないので検査しない。
    assert!(missing(kinds::check_documents(&root, &agents, &agents_files[1..])).is_empty());
    // 検査対象に親文書が無い、または分割先を持たない種類は何も検査しない。
    let only_children = vec!["docs/readme/beta.md".to_string()];
    assert!(missing(kinds::check_documents(&root, &kinds, &only_children)).is_empty());
    let unlimited = resolve("", "\"README.md\"");
    assert!(missing(kinds::check_documents(&root, &unlimited, &files)).is_empty());
    // worker 向けの再実行文は、案内の欠けたファイルを名指しする。
    let prompt = kinds::fixup_prompt(
        &kinds,
        &[kinds::Violation::MissingSplitLink {
            name: "README".into(),
            path: "README.md".into(),
            file: "docs/readme/beta.md".into(),
        }],
        &files,
        &[],
    );
    assert!(
        prompt.contains("README.md: it does not link to `docs/readme/beta.md`"),
        "{prompt}"
    );
}

#[test]
fn size_stage_flips_strictly_above_80_percent_then_at_and_above_the_limit_for_either_limit() {
    use kinds::SizeStage::{AtLimit, OverHint, OverLimit, Within};
    let chars = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\n",
        "\"README.md\"",
    );
    let stage = |k: &ResolvedKind, c, b| kinds::size_stage(k, c, b);
    // ちょうど 80% は含まない。
    assert_eq!(stage(&chars[0], 80, 9999), Within);
    assert_eq!(stage(&chars[0], 81, 0), OverHint);
    assert_eq!(stage(&chars[0], 99, 0), OverHint);
    assert_eq!(stage(&chars[0], 100, 0), AtLimit);
    assert_eq!(stage(&chars[0], 101, 0), OverLimit);
    // バイト数の上限は別に効く（どちらか一方でも該当）。割り切れない上限（80% = 80.8）は小数まで厳密に比べる。
    let both = resolve(
        "[kinds.agents]\nmax_chars = 1000\nmax_bytes = 101\n",
        "\"AGENTS.md\"",
    );
    assert_eq!(stage(&both[0], 10, 80), Within);
    assert_eq!(stage(&both[0], 10, 81), OverHint);
    assert_eq!(stage(&both[0], 801, 10), OverHint);
    assert_eq!(stage(&both[0], 800, 10), Within);
    assert_eq!(stage(&both[0], 10, 101), AtLimit);
    assert_eq!(stage(&both[0], 10, 102), OverLimit);
    // 大きな上限でも、u64 であふれる掛け算（n * 5）をしない。
    let huge = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 9000000000000000000\n",
        "\"README.md\"",
    );
    assert_eq!(stage(&huge[0], 7_200_000_000_000_000_000, 0), Within);
    assert_eq!(stage(&huge[0], 7_200_000_000_000_000_001, 0), OverHint);
    // 上限の無い種類は常に範囲内。
    let none = resolve("", "\"README.md\"");
    assert_eq!(stage(&none[0], 1_000_000, 1_000_000), Within);
    // 割合は種類ごとに選べる（省略は 80。ちょうどは含まない。0 は早めの段階を出さない）。
    assert_eq!(chars[0].split_hint_percent, 80);
    for (percent, within, over) in [(50, 50, 51), (60, 60, 61), (70, 70, 71), (90, 90, 91)] {
        let k = resolve(
            &format!(
                "[kinds.readme]\nallow_split = true\nmax_chars = 100\nsplit_hint_percent = {percent}\n"
            ),
            "\"README.md\"",
        );
        assert_eq!(stage(&k[0], within, 0), Within, "{percent}");
        assert_eq!(stage(&k[0], over, 0), OverHint, "{percent}");
        assert_eq!(stage(&k[0], 100, 0), AtLimit, "{percent}");
    }
    let off = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\nsplit_hint_percent = 0\n",
        "\"README.md\"",
    );
    assert_eq!(stage(&off[0], 99, 0), Within);
    assert_eq!(stage(&off[0], 100, 0), AtLimit);
    assert_eq!(stage(&off[0], 101, 0), OverLimit);
}

#[test]
fn the_settings_frame_suggests_an_early_split_only_between_80_percent_and_the_limit() {
    let root = split_repo("early-split");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\n",
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame_of = |n: usize| {
        write(&root, "README.md", &"a".repeat(n));
        commit_all(&root);
        settings_frame(&root, &scope, &active, &[])
    };
    let early = |n: usize| frame_of(n).contains("Early split: README.md is over 80% of its limit");
    assert!(!early(80));
    assert!(early(81));
    assert!(early(99));
    // ちょうど上限・上限超過は既存の分割指示（Splitting 行）だけで、早めの分割の文は出ない。
    assert!(!early(100));
    assert!(!early(101));
    let frame = frame_of(100);
    assert!(
        frame.contains("when a file reaches or exceeds its limit, start splitting immediately"),
        "{frame}"
    );
    assert!(!frame.contains("Early split"), "{frame}");
    // 分割先へ何も置けない状態（追跡済みの .md が無く、未追跡の .md が新規作成を止める）では出さない。
    write(&root, "README.md", &"a".repeat(90));
    write(&root, "docs/readme/draft.md", "x");
    let frame = settings_frame(&root, &scope, &active, &[]);
    assert!(
        frame.contains("there is no file under `docs/readme/` that you may edit"),
        "{frame}"
    );
    assert!(!frame.contains("Early split"), "{frame}");
    // 分割先を持たない種類（上限の無い種類）には、枠ごと出ない。
    let none = resolve("", "\"README.md\"");
    let active: Vec<&ResolvedKind> = none.iter().collect();
    assert!(!settings_frame(&root, &scope, &active, &[]).contains("Early split"));
    // 割合を選んだ種類は、その割合を文に出す。0 は提案しない。
    let root = split_repo("early-split-percent");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let frame_with = |percent: u32, n: usize| {
        let kinds = resolve(
            &format!(
                "[kinds.readme]\nallow_split = true\nmax_chars = 100\nsplit_hint_percent = {percent}\n"
            ),
            "\"README.md\"",
        );
        let active: Vec<&ResolvedKind> = kinds.iter().collect();
        write(&root, "README.md", &"a".repeat(n));
        commit_all(&root);
        settings_frame(&root, &scope, &active, &[])
    };
    assert!(frame_with(60, 61).contains("Early split: README.md is over 60% of its limit"));
    assert!(!frame_with(60, 60).contains("Early split"));
    assert!(!frame_with(0, 99).contains("Early split"));
}

#[test]
fn the_settings_frame_always_asks_for_links_to_split_dir_files() {
    let root = runtime_dir("split-link-prompt");
    write(&root, "AGENTS.md", "# 規則\n");
    let kinds = resolve("[kinds.agents]\nmax_bytes = 20000\n", "\"AGENTS.md\"");
    let refs: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &Scope::default(), &refs, &[]);
    for needle in [
        "Split directory links: every Markdown file directly under `docs/agents/`",
        "Before changing X, read docs/agents/x.md",
        "Whenever you create or rename a file there, or retire one by making it completely empty (zero bytes; the program deletes it, so do not delete it yourself), update these links in the same run.",
    ] {
        assert!(frame.contains(needle), "{needle}\n{frame}");
    }
}

#[test]
fn fixup_prompt_names_each_violation_with_numbers_and_the_editable_paths() {
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 1000\nrequired_headings = [\"## 概要\"]\n",
        "\"README.md\", \"CHANGELOG.md\"",
    );
    let violations = vec![
        kinds::Violation::MaxChars {
            name: "README".into(),
            path: "README.md".into(),
            count: 1500,
            max: 1000,
        },
        kinds::Violation::MissingHeading {
            name: "README".into(),
            path: "README.md".into(),
            heading: "## 概要".into(),
        },
    ];
    let allowed = vec!["README.md".to_string(), "docs/readme/a.md".to_string()];
    // 許可が残っている分割先は件数と命名の規則を、残りの無い分割先は作らないことを示す。
    let split = vec![
        ("docs/readme".to_string(), 3),
        ("docs/design".to_string(), 0),
    ];
    let prompt = kinds::fixup_prompt(&kinds, &violations, &allowed, &split);
    for needle in [
        "create at most 3 new files directly under `docs/readme/`",
        "Do not create new files in `docs/design/` this time",
        "Name each new file yourself",
    ] {
        assert!(prompt.contains(needle), "{needle}\n{prompt}");
    }
    assert_eq!(prompt.matches("Name each new file yourself").count(), 1);
    let prompt = kinds::fixup_prompt(&kinds, &violations, &allowed, &[]);
    assert!(!prompt.contains("new files directly under"), "{prompt}");
    for needle in [
        "README.md: currently 1500 characters, but at most 1000",
        "Remove at least 500 characters; aim for at most 900 characters",
        "the required heading \"## 概要\" is missing",
        "Fix only these violations and do not redo the rest of the maintenance",
        "files under `docs/readme/`",
        "[\"README.md\",\"docs/readme/a.md\"]",
    ] {
        assert!(prompt.contains(needle), "{needle}\n{prompt}");
    }
    // CHANGELOG の違反にはリリース済みの節を変えない注記が付く。
    let kinds = resolve("[kinds.changelog]\nmax_chars = 100\n", "\"CHANGELOG.md\"");
    let prompt = kinds::fixup_prompt(
        &kinds,
        &[kinds::Violation::MaxChars {
            name: "CHANGELOG".into(),
            path: "CHANGELOG.md".into(),
            count: 200,
            max: 100,
        }],
        &["CHANGELOG.md".to_string()],
        &[],
    );
    assert!(prompt.contains("Only the Unreleased section"), "{prompt}");
    assert!(!prompt.contains("files under"), "{prompt}");
}

#[test]
fn fixup_budget_shares_the_worker_timeout() {
    use std::time::Duration;
    let secs = Duration::from_secs;
    assert_eq!(kinds::fixup_budget(1200, secs(0)), Some(secs(1200)));
    assert_eq!(kinds::fixup_budget(1200, secs(600)), Some(secs(600)));
    // 残りが 120 秒未満なら再実行しない（ちょうど 120 秒は行う）。
    assert_eq!(kinds::fixup_budget(1200, secs(1080)), Some(secs(120)));
    assert_eq!(kinds::fixup_budget(1200, secs(1081)), None);
    // 期限を過ぎていても panic しない。
    assert_eq!(kinds::fixup_budget(100, secs(500)), None);
}

/// git が大文字小文字を区別する（Linux の既定）ときは、`Docs/` と `docs/` は別のフォルダーなのでそろえない。
#[test]
fn split_dirs_are_kept_when_git_is_case_sensitive() {
    let root = split_repo("case-sensitive");
    git_ok(&root, &["config", "core.ignorecase", "false"]);
    write(&root, "Docs/guide.md", "x");
    commit_all(&root);
    let mut kinds = resolve("[kinds.agents]\nmax_chars = 100\n", "\"AGENTS.md\"");
    assert!(!kinds::align_dir_cases(&root, &mut kinds));
    assert_eq!(kinds[0].split_dir.as_deref(), Some("docs/agents"));
    let mut custom = resolve(ARCH, "\"architecture\"");
    assert!(!kinds::align_dir_cases(&root, &mut custom));
    assert_eq!(custom[0].paths, ["docs/ARCHITECTURE.md"]);
}

/// index の名前を正本にする（FS で大文字小文字だけ名前を変えても、git は index の名前で登録するため）。
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn split_dirs_prefer_the_case_in_the_index() {
    let root = split_repo("case-index");
    write(&root, "docs/guide.md", "x");
    commit_all(&root);
    // FS 上だけ `docs` → `Docs` に変える（git mv しない）。
    fs::rename(root.join("docs"), root.join("docs-tmp")).unwrap();
    fs::rename(root.join("docs-tmp"), root.join("Docs")).unwrap();
    let mut kinds = resolve("[kinds.agents]\nmax_chars = 100\n", "\"AGENTS.md\"");
    assert!(!kinds::align_dir_cases(&root, &mut kinds));
    assert_eq!(kinds[0].split_dir.as_deref(), Some("docs/agents"));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn split_dirs_follow_the_case_of_an_existing_folder() {
    // 大文字小文字を区別しない FS では、既存の `Docs/` に `docs/agents` で書くと git が `Docs/agents` として
    // 登録し、`--literal-pathspecs` の commit が一致せず失敗する。分割先・統合元は実在の名前へそろえる。
    let root = split_repo("case");
    write(&root, "Docs/guide.md", "x");
    write(&root, "README.md", "# 題\n");
    commit_all(&root);
    let mut kinds = resolve(
        "[kinds.agents]\nmax_chars = 100\n[kinds.readme]\nallow_split = false\n",
        "\"AGENTS.md\", \"README.md\"",
    );
    assert!(kinds::align_dir_cases(&root, &mut kinds));
    let agents = kinds.iter().find(|k| k.id() == "agents").unwrap();
    assert_eq!(agents.split_dir.as_deref(), Some("Docs/agents"));
    let readme = kinds.iter().find(|k| k.id() == "readme").unwrap();
    assert_eq!(readme.merge_dir.as_deref(), Some("Docs/readme"));
    // 実在の名前とすでに一致していれば変えない。
    assert!(!kinds::align_dir_cases(&root, &mut kinds));
    // 下の階層も実在の名前へそろえる。
    write(&root, "Docs/Agents/a.md", "x");
    assert_eq!(kinds::align_dir_case(&root, "docs/agents"), "Docs/Agents");
    // 実在しない部分はそのまま残す。
    assert_eq!(kinds::align_dir_case(&root, "other/x"), "other/x");
}

/// カスタム種類の `paths` も index を正本にそろえる（未作成の文書のフォルダー、index に別の綴りで残る
/// ファイル名、FS の綴りが index と違う既存の文書）。
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn custom_paths_follow_the_case_in_the_index() {
    let root = split_repo("case-custom");
    write(&root, "Docs/Guide.md", "x");
    write(&root, "Docs/Old.md", "x");
    commit_all(&root);
    fs::remove_file(root.join("Docs/Old.md")).unwrap();
    // FS 上だけ `Docs` → `docs` に変える（git mv しない）。
    fs::rename(root.join("Docs"), root.join("docs-tmp")).unwrap();
    fs::rename(root.join("docs-tmp"), root.join("docs")).unwrap();
    let mut kinds = resolve(
        "[kinds.architecture]\nguidance = \"g\"\npaths = [\"docs/ARCHITECTURE.md\", \"docs/old.md\", \"docs/guide.md\"]\n",
        "\"architecture\"",
    );
    // 整列の前でも、既存の文書は index の綴りで対象になる。
    assert_eq!(
        rel(&root, &other_scope(&root, &kinds)[&kinds[0].document]),
        ["Docs/Guide.md"]
    );
    assert!(kinds::align_dir_cases(&root, &mut kinds));
    assert_eq!(
        kinds[0].paths,
        ["Docs/ARCHITECTURE.md", "Docs/Old.md", "Docs/Guide.md"]
    );
    assert!(!kinds::align_dir_cases(&root, &mut kinds));
}

#[test]
fn document_paths_follow_the_case_of_the_existing_file() {
    // 既定の名前（README.md）で実在の `Readme.md` を見つけたら、git の操作を実在の名前で行う
    // （`--literal-pathspecs` は大文字小文字を区別し、違う名前では stage も commit もできない）。
    let root = split_repo("doc-case");
    write(&root, "Readme.md", "# 題\n");
    write(&root, "Docs/Guide.md", "x");
    commit_all(&root);
    assert_eq!(kinds::align_path_case(&root, "readme.md"), "Readme.md");
    assert_eq!(
        kinds::align_path_case(&root, "docs/guide.md"),
        "Docs/Guide.md"
    );
    // ファイルは分割先（フォルダーだけ）の対象にしない。
    assert_eq!(kinds::align_dir_case(&root, "readme.md"), "readme.md");
    assert_eq!(
        kinds::actual_file_path(&root.join("README.md")),
        root.join("Readme.md")
    );
    // 実在しない名前はそのまま。
    assert_eq!(
        kinds::actual_file_path(&root.join("DESIGN.md")),
        root.join("DESIGN.md")
    );
}

/// 大文字小文字を区別しない FS では、既定の名前で探した文書が実在の名前で対象になる。
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn scope_uses_the_existing_case_of_readme() {
    let root = split_repo("scope-case");
    write(&root, "Readme.md", "# 題\n");
    write(&root, "Agents.md", "# 題\n");
    commit_all(&root);
    let kinds = resolve("", "\"AGENTS.md\", \"README.md\"");
    let scope =
        scriptura::maintenance::maintenance_scope_for_changed(&root, Vec::new(), &kinds).unwrap();
    let names = |v: &[PathBuf]| {
        v.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&scope.readme), ["Readme.md"]);
    assert_eq!(names(&scope.agents), ["Agents.md"]);
}

#[test]
fn settings_frame_demands_the_limit_and_lists_the_split_files() {
    let root = split_repo("frame");
    write(&root, "README.md", "# 題\n## 概要\n本文\n## Usage notes\n");
    commit_all(&root);
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 100\n",
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    for needle in [
        "at most 100 characters",
        "bringing it within the limit is itself a required part of this task",
        "aim for at most 90% of the limit",
        "files under `docs/readme/`",
        "Existing files there that you may edit: none.",
        "create at most 20 new files directly under `docs/readme/`",
        "relative link",
        "Name each new file yourself",
    ] {
        assert!(frame.contains(needle), "{needle}\n{frame}");
    }
    // 固定の候補は出さない。
    // 既存の分割先が無いときは、分割先を読む指示を出さない。
    assert!(!frame.contains("as part of the document"), "{frame}");
    for needle in ["section-01.md", "testing.md", "usage-notes.md"] {
        assert!(!frame.contains(needle), "{needle}\n{frame}");
    }
    // 追跡済みの分割先は編集できる一覧に出て、その分だけ新規の件数が減る。
    write(&root, "docs/readme/usage.md", "x");
    commit_all(&root);
    let frame = settings_frame(&root, &scope, &active, &[]);
    for needle in [
        "Existing files there that you may edit: docs/readme/usage.md.",
        "create at most 19 new files directly under `docs/readme/`",
        // 既存の分割先は上限に関係なく親文書の一部として読み、古い記述を直させる。
        "Treat these existing files as part of the document: read the ones related to this push, fix outdated statements in them, and apply the same writing guidance to them.",
    ] {
        assert!(frame.contains(needle), "{needle}\n{frame}");
    }
    // 新規作成を許せない状態（未追跡の .md がある）では作らせない。
    write(&root, "docs/readme/draft.md", "x");
    let frame = settings_frame(&root, &scope, &active, &[]);
    assert!(
        frame.contains("Do not create new files in `docs/readme/` this time"),
        "{frame}"
    );
    assert!(!frame.contains("new files directly under"), "{frame}");
    // 上限の無い構成は枠ごと出ない（従来 3 種の既定構成のプロンプトを変えない）。
    let kinds = resolve("[kinds.readme]\nallow_split = true\n", "\"README.md\"");
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    assert_eq!(settings_frame(&root, &scope, &active, &[]), "");
}

// ---------------------------------------------------------------------------
// 分割の許可（allow_split）・統合元（merge_dir）
// ---------------------------------------------------------------------------

#[test]
fn allow_split_decides_between_the_split_dir_and_the_merge_dir() {
    let pick = |extra: &str, id: &str| {
        let k = resolve(extra, "\"README.md\", \"DESIGN.md\", \"CHANGELOG.md\"")
            .into_iter()
            .find(|k| k.id() == id)
            .unwrap();
        (k.allow_split, k.split_dir, k.merge_dir)
    };
    let s = |v: &str| Some(v.to_string());
    // README は既定で分割せず、上限の有無に関係なく docs/readme を統合元にする。
    assert_eq!(
        pick("[kinds.readme]\nmax_chars = 3000\n", "readme"),
        (false, None, s("docs/readme"))
    );
    assert_eq!(pick("", "readme"), (false, None, s("docs/readme")));
    assert_eq!(
        kinds::builtin_kind(&Document::Readme).unwrap().merge_dir,
        s("docs/readme")
    );
    // 許可すれば従来どおり分割先を持ち、統合元は持たない。
    assert_eq!(
        pick(
            "[kinds.readme]\nallow_split = true\nmax_chars = 3000\n",
            "readme"
        ),
        (true, s("docs/readme"), None)
    );
    // 明示の分割先 + 許可しない: 明示のディレクトリが統合元になる（設定として有効）。
    assert_eq!(
        pick(
            "[kinds.readme]\nallow_split = false\nmax_chars = 3000\nsplit_dir = \"guide/parts\"\n",
            "readme"
        ),
        (false, None, s("guide/parts"))
    );
    // DESIGN の既定は変わらない。許可しなければ統合元を持つ。
    assert_eq!(
        pick("[kinds.design]\nmax_chars = 3000\n", "design"),
        (true, s("docs/design"), None)
    );
    assert_eq!(pick("", "design"), (true, None, None));
    assert_eq!(
        pick("[kinds.design]\nallow_split = false\n", "design"),
        (false, None, s("docs/design"))
    );
    // CHANGELOG は分割も統合もしない。allow_split は値に関係なく書けない。
    assert_eq!(pick("", "changelog"), (false, None, None));
    for v in ["true", "false"] {
        let r = invalid(&format!(
            "schema = 2\n[kinds.changelog]\nallow_split = {v}\n"
        ));
        assert!(r.contains("kinds.changelog.allow_split"), "{r}");
    }
    // 既定の統合元が他の種類の対象・機密パターンと重なるときは持たない。
    let k = resolve(
        "[kinds.other]\nguidance = \"x\"\npaths = [\"docs/readme/a.md\"]\n",
        "\"README.md\"",
    );
    assert_eq!(k[0].merge_dir, None);
    let c =
        ok("schema = 2\n[defaults]\ndocuments = [\"README.md\"]\nexclude = [\"docs/readme/**\"]\n");
    assert_eq!(
        kinds::resolve_kinds(&c, &c.defaults.documents)[0].merge_dir,
        None
    );
}

#[test]
fn merging_kinds_offer_their_old_split_files_and_explain_the_merge() {
    let root = split_repo("merge-frame");
    let readme = "# 題\n[使い方](docs/readme/usage.md)\n";
    write(&root, "README.md", readme);
    write(&root, "docs/readme/usage.md", "使い方\n");
    commit_all(&root);
    // README が上限の 80% を超えていても、分割の行は出さない。
    let max = readme.chars().count() + 2;
    let kinds = resolve(
        &format!("[kinds.readme]\nmax_chars = {max}\n"),
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    assert_eq!(
        kinds::split_candidates(&root, &scope, &kinds[0]),
        ["docs/readme/usage.md"]
    );
    // 統合元は編集できるが、新規作成の許可は出ず、種類の文書としては扱わない（上限検査も受けない）。
    let plan = rel(&root, &plan_documents(&root, &scope, &kinds, &[]));
    assert_eq!(plan, ["README.md", "docs/readme/usage.md"]);
    assert_eq!(kinds::split_grant(&root, &kinds[0], &plan), None);
    assert!(kind_of_path(&kinds, "docs/readme/usage.md").is_none());
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    for needle in [
        "- Merging: splitting is turned off for this kind",
        "docs/readme/usage.md",
        "Merge only files that are in the editable paths, together with the document.",
        "rewrite relative links and image paths",
        "make each merged file completely empty (zero bytes); the program deletes them.",
        "Do not delete, rename or create files there yourself.",
        "Never empty a file before its content is in the document.",
        "condense within the document instead of splitting",
        "This kind is not split into other files: condense within the document",
        "bringing it within the limit is itself a required part of this task",
    ] {
        assert!(frame.contains(needle), "{needle}\n{frame}");
    }
    for needle in [
        "- Splitting:",
        "- Early split:",
        "- Split directory links:",
        "Start by splitting",
    ] {
        assert!(!frame.contains(needle), "{needle}\n{frame}");
    }
    // 上限が無くても統合の行は出る（上限の行・縮める注記は出ない）。
    let kinds = resolve("", "\"README.md\"");
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    assert!(
        frame.contains("- Merging: splitting is turned off"),
        "{frame}"
    );
    assert!(!frame.contains("- Limits:"), "{frame}");
    assert!(!frame.contains("instead of splitting"), "{frame}");
}

#[test]
fn merged_files_must_be_emptied_and_their_links_removed() {
    let root = git_repo("merge-check");
    write(
        &root,
        "README.md",
        "# 題\n[使い方](docs/readme/usage.md)\n[旧](./docs/readme/gone.md)\n",
    );
    write(&root, "docs/readme/usage.md", "使い方\n");
    write(&root, "docs/readme/blank.md", "\u{feff} \n\t\n");
    let kinds = resolve("", "\"README.md\"");
    let files: Vec<String> = [
        "README.md",
        "docs/readme/usage.md",
        "docs/readme/blank.md",
        "docs/readme/gone.md",
    ]
    .map(String::from)
    .to_vec();
    let got = |found: &[kinds::Violation]| -> Vec<String> {
        found
            .iter()
            .map(|v| match v {
                kinds::Violation::UnmergedSplitFile { path, file, .. } => {
                    format!("unmerged:{path}:{file}")
                }
                kinds::Violation::StaleMergeLink { path, file, .. } => {
                    format!("stale:{path}:{file}")
                }
                other => format!("{other:?}"),
            })
            .collect()
    };
    // 中身が残る統合元と、消えた統合元への案内（空白と BOM だけのファイルは中身が無い扱い）。
    let found = kinds::check_documents(&root, &kinds, &files);
    assert!(found.iter().all(|v| v.is_soft()));
    assert_eq!(
        got(&found),
        [
            "unmerged:README.md:docs/readme/usage.md",
            "stale:README.md:docs/readme/gone.md"
        ]
    );
    assert!(found[0].message().contains("docs/readme/usage.md"));
    assert!(found[1].message().contains("docs/readme/gone.md"));
    let prompt = kinds::fixup_prompt(&kinds, &found, &files, &[]);
    for needle in [
        "- docs/readme/usage.md: splitting is turned off for this kind",
        "Move its content into README.md",
        "make `docs/readme/usage.md` completely empty (zero bytes); the program deletes it.",
        "- README.md: it still links to `docs/readme/gone.md`",
    ] {
        assert!(prompt.contains(needle), "{needle}\n{prompt}");
    }
    // 空にしたのに案内が残っていれば案内の違反になり、案内を消せば違反は無い。
    write(&root, "docs/readme/usage.md", "");
    assert_eq!(
        got(&kinds::check_documents(&root, &kinds, &files)),
        [
            "stale:README.md:docs/readme/usage.md",
            "stale:README.md:docs/readme/gone.md"
        ]
    );
    write(&root, "README.md", "# 題\n使い方\n");
    assert!(kinds::check_documents(&root, &kinds, &files).is_empty());
    // 親文書が許可パスに無ければ直せないので出さない。分割を許した種類も対象外。
    write(&root, "docs/readme/usage.md", "使い方\n");
    assert!(kinds::check_documents(&root, &kinds, &files[1..]).is_empty());
    let split = resolve("[kinds.readme]\nallow_split = true\n", "\"README.md\"");
    assert!(kinds::check_documents(&root, &split, &files).is_empty());
}

#[test]
fn other_kinds_documents_under_a_merge_dir_are_not_merge_files() {
    let root = split_repo("merge-other-kinds");
    write(&root, "README.md", "# 題\n[使い方](docs/readme/usage.md)\n");
    write(&root, "docs/readme/usage.md", "使い方\n");
    for name in ["AGENTS.md", "AGENTS.override.md", "DESIGN.md"] {
        write(&root, &format!("docs/readme/{name}"), "別の種類\n");
    }
    commit_all(&root);
    let kinds = resolve("", "\"README.md\"");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    // 統合元の候補・`Merging` 行・検査のどれにも、別の種類の文書は入らない。
    assert_eq!(
        kinds::split_candidates(&root, &scope, &kinds[0]),
        ["docs/readme/usage.md"]
    );
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    let merging = frame
        .lines()
        .find(|l| l.starts_with("- Merging:"))
        .unwrap_or_default();
    assert!(merging.contains("docs/readme/usage.md"), "{frame}");
    for name in ["AGENTS.md", "AGENTS.override.md", "DESIGN.md"] {
        assert!(!merging.contains(name), "{name}\n{frame}");
    }
    let files: Vec<String> = [
        "README.md",
        "docs/readme/usage.md",
        "docs/readme/AGENTS.md",
        "docs/readme/AGENTS.override.md",
        "docs/readme/DESIGN.md",
    ]
    .map(String::from)
    .to_vec();
    let found = kinds::check_documents(&root, &kinds, &files);
    let unmerged: Vec<&str> = found
        .iter()
        .filter_map(|v| match v {
            kinds::Violation::UnmergedSplitFile { file, .. } => Some(file.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(unmerged, ["docs/readme/usage.md"], "{found:?}");
    // 分割を許さない AGENTS の統合元にある AGENTS.md も、統合元の子ではない。
    let agents = resolve("[kinds.agents]\nallow_split = false\n", "\"AGENTS.md\"");
    write(&root, "AGENTS.md", "# 規約\n");
    write(&root, "docs/agents/rules.md", "規則\n");
    write(&root, "docs/agents/AGENTS.md", "入れ子の AGENTS\n");
    commit_all(&root);
    let scope = Scope {
        agents: vec![root.join("AGENTS.md")],
        ..Scope::default()
    };
    assert_eq!(
        kinds::split_candidates(&root, &scope, &agents[0]),
        ["docs/agents/rules.md"]
    );
}

#[test]
fn a_document_is_blank_when_only_whitespace_follows_one_leading_bom() {
    assert!(kinds::is_blank(b""));
    assert!(kinds::is_blank("\u{feff} \n\t".as_bytes()));
    assert!(!kinds::is_blank("\u{feff}\u{feff}".as_bytes()));
    assert!(!kinds::is_blank("a".as_bytes()));
    assert!(!kinds::is_blank(&[0xff, 0xfe]));
}

#[test]
fn fixup_prompt_tells_kinds_without_a_split_dir_to_condense_in_place() {
    let kinds = resolve("[kinds.readme]\nmax_chars = 10\n", "\"README.md\"");
    let violations = [kinds::Violation::MaxChars {
        name: "README".into(),
        path: "README.md".into(),
        count: 20,
        max: 10,
    }];
    let allowed = vec!["README.md".to_string()];
    let prompt = kinds::fixup_prompt(&kinds, &violations, &allowed, &[]);
    assert!(
        prompt.contains("is not split into other files: condense it within the document"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("Start by splitting right away"),
        "{prompt}"
    );
}

#[test]
fn merge_back_room_opens_30_points_under_the_hint_and_caps_10_points_under_it() {
    let readme = |extra: &str| {
        resolve(
            &format!("[kinds.readme]\nallow_split = true\n{extra}"),
            "\"README.md\"",
        )
        .remove(0)
    };
    let k = readme("max_chars = 100\n");
    // 基準 80: 50% ちょうどまで開き、1 つ超えると閉じる。天井は 70%。
    let room = kinds::merge_back_room(&k, 50, 9999).unwrap();
    assert_eq!(
        (room.percent, room.cap_percent, room.chars, room.bytes),
        (50, 70, Some(20), None)
    );
    assert_eq!(kinds::merge_back_room(&k, 51, 0), None);
    assert_eq!(kinds::merge_back_room(&k, 0, 0).unwrap().chars, Some(70));
    // 設定のあるすべての上限が条件を満たすときだけ。一方が外れれば None。
    let both = readme("max_chars = 100\nmax_bytes = 200\n");
    let room = kinds::merge_back_room(&both, 50, 100).unwrap();
    assert_eq!(
        (room.percent, room.chars, room.bytes),
        (50, Some(20), Some(40))
    );
    assert_eq!(kinds::merge_back_room(&both, 50, 101), None);
    assert_eq!(kinds::merge_back_room(&both, 51, 100), None);
    // 上限が 1 つも無い種類は範囲外。
    assert_eq!(kinds::merge_back_room(&readme(""), 0, 0), None);
    // 0（提案しない）は 80 で代用する。
    let off = readme("max_chars = 100\nsplit_hint_percent = 0\n");
    assert!(kinds::merge_back_room(&off, 50, 0).is_some());
    assert_eq!(kinds::merge_back_room(&off, 51, 0), None);
    // 50 は 20% まで開いて 40% が天井、90 は 60% まで開いて 80% が天井。
    let low = readme("max_chars = 100\nsplit_hint_percent = 50\n");
    let room = kinds::merge_back_room(&low, 20, 0).unwrap();
    assert_eq!((room.cap_percent, room.chars), (40, Some(20)));
    assert_eq!(kinds::merge_back_room(&low, 21, 0), None);
    let high = readme("max_chars = 100\nsplit_hint_percent = 90\n");
    let room = kinds::merge_back_room(&high, 60, 0).unwrap();
    assert_eq!((room.cap_percent, room.chars), (80, Some(20)));
    assert_eq!(kinds::merge_back_room(&high, 61, 0), None);
    // 割り切れない上限は切り捨てた天井で数える（101 の 70% = 70.7 → 70）。
    let odd = readme("max_chars = 101\n");
    assert_eq!(kinds::merge_back_room(&odd, 40, 0).unwrap().chars, Some(30));
    // u64 の最大でもあふれない。
    let mut huge = readme("max_chars = 100\n");
    huge.max_chars = Some(u64::MAX);
    let room = kinds::merge_back_room(&huge, 0, 0).unwrap();
    assert_eq!(room.chars, Some((u128::from(u64::MAX) * 70 / 100) as u64));
    assert_eq!(kinds::merge_back_room(&huge, u64::MAX, 0), None);
}

/// 寄せ戻しの枠を作る小さな共通部品。README（上限 1000 文字）、本体の大きさ `n`、分割ファイル `children`。
fn merge_back_frame(name: &str, extra: &str, parent: &str, children: &[(&str, usize)]) -> String {
    let root = split_repo(name);
    write(&root, "README.md", parent);
    for (file, size) in children {
        write(&root, file, &"x".repeat(*size));
    }
    commit_all(&root);
    let kinds = resolve(
        &format!("[kinds.readme]\nallow_split = true\nmax_chars = 1000\n{extra}"),
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    settings_frame(&root, &scope, &active, &[])
}

fn readme_of(links: &[&str], filler: usize) -> String {
    let mut text = String::from("# 題\n");
    for l in links {
        text.push_str(&format!("[詳細]({l})\n"));
    }
    text.push_str(&"a".repeat(filler));
    text
}

#[test]
fn the_settings_frame_offers_merging_back_only_for_a_roomy_parent_that_links_split_files() {
    let a = "docs/readme/a.md";
    let b = "docs/readme/b.md";
    let line = |frame: &str| {
        frame
            .lines()
            .find(|l| l.starts_with("- Merging back:"))
            .map(str::to_string)
    };
    // 余裕がある（500 文字以下）。天井は 70% = 700 文字。a は余裕に収まり、b は収まらない。
    let parent = readme_of(&[a, b], 200);
    let used = parent.chars().count();
    let frame = merge_back_frame("mb-fits", "", &parent, &[(a, 300), (b, 700)]);
    let merging = line(&frame).unwrap_or_else(|| panic!("{frame}"));
    assert!(
        merging.contains(&format!(
            "README.md is at {}% of its limit",
            used * 100 / 1000
        )),
        "{merging}"
    );
    for needle in [
        "well under the 70% it may reach",
        "into `docs/readme/`",
        "; other files may come back whole too, smallest first, when the document reads better with them. ",
        "Files that fit whole: docs/readme/a.md (300 characters, 300 bytes).",
        &format!("README.md may grow by at most {} characters", 700 - used),
        "at or below 70% of its limit",
        "make the file completely empty (zero bytes); the program deletes it.",
        "Do not delete or rename files there yourself",
        "never empty a file before its content is in the document.",
    ] {
        assert!(merging.contains(needle), "{needle}\n{merging}");
    }
    assert!(!merging.contains("b.md ("), "{merging}");
    assert!(!frame.contains("Early split"), "{frame}");
    // どれも収まらなければ、その旨を書く。
    let frame = merge_back_frame("mb-nofit", "", &parent, &[(a, 600), (b, 700)]);
    assert!(
        line(&frame)
            .unwrap()
            .contains("No whole file fits; move back only short rules or key points."),
        "{frame}"
    );
    // 開始の割合（500 文字）を超えると出ない。
    let big = readme_of(&[a], 600);
    assert!(line(&merge_back_frame("mb-big", "", &big, &[(a, 10)])).is_none());
    // 分割ファイルが無ければ出ない。
    assert!(line(&merge_back_frame("mb-none", "", &parent, &[])).is_none());
    // 上限の無い種類（分割先も無い）には出ない。
    let root = split_repo("mb-unlimited");
    write(&root, "README.md", &parent);
    write(&root, a, "x");
    commit_all(&root);
    let kinds = resolve("[kinds.readme]\nallow_split = true\n", "\"README.md\"");
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    assert!(line(&settings_frame(&root, &scope, &active, &[])).is_none());
    // 早めの分割と同時には出ない（81% 以上は Early split だけ）。
    let early = readme_of(&[a], 850);
    let frame = merge_back_frame("mb-early", "", &early, &[(a, 10)]);
    assert!(frame.contains("Early split"), "{frame}");
    assert!(line(&frame).is_none(), "{frame}");
}

#[test]
fn merging_back_uses_the_agents_wording_and_never_targets_the_override_file() {
    let root = split_repo("mb-agents");
    let agents = "# 規約\nBefore changing X, read docs/agents/x.md\n";
    write(&root, "AGENTS.md", agents);
    write(&root, "AGENTS.override.md", "# 個人用\n");
    write(&root, "docs/agents/x.md", &"y".repeat(50));
    write(&root, "docs/agents/y.md", "付き合い\n");
    commit_all(&root);
    let kinds = resolve("[kinds.agents]\nmax_chars = 1000\n", "\"AGENTS.md\"");
    let scope = Scope {
        agents: vec![root.join("AGENTS.md"), root.join("AGENTS.override.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    let lines: Vec<&str> = frame
        .lines()
        .filter(|l| l.starts_with("- Merging back:"))
        .collect();
    // 行は AGENTS.md の 1 つだけ（AGENTS.override.md は宛先にしない）。案内の無い y.md も最も浅い AGENTS.md へ。
    assert_eq!(lines.len(), 1, "{frame}");
    let line = lines[0];
    assert!(line.contains("AGENTS.md is at "), "{line}");
    assert!(
        line.contains("; keep per-topic details in their files. Files that fit whole: "),
        "{line}"
    );
    assert!(
        line.contains("docs/agents/x.md (50 characters, 50 bytes)")
            && line.contains("docs/agents/y.md"),
        "{line}"
    );
    assert!(!line.contains("smallest first"), "{line}");
}

#[test]
fn emptied_split_files_need_their_links_removed_instead_of_a_split_link() {
    let root = git_repo("mb-check");
    write(
        &root,
        "README.md",
        "# 題\n[あ](docs/readme/live.md)\n[空](./docs/readme/empty.md)\n[消](docs/readme/gone.md)\n",
    );
    write(&root, "docs/readme/live.md", "中身\n");
    write(&root, "docs/readme/empty.md", "\u{feff} \n");
    write(&root, "docs/readme/unlinked-empty.md", "");
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 1000\n",
        "\"README.md\"",
    );
    let files: Vec<String> = [
        "README.md",
        "docs/readme/live.md",
        "docs/readme/empty.md",
        "docs/readme/gone.md",
        "docs/readme/unlinked-empty.md",
    ]
    .map(String::from)
    .to_vec();
    let describe = |found: &[kinds::Violation]| -> Vec<String> {
        found
            .iter()
            .map(|v| match v {
                kinds::Violation::StaleMergeLink { path, file, .. } => {
                    format!("stale:{path}:{file}")
                }
                kinds::Violation::MissingSplitLink { file, .. } => format!("missing:{file}"),
                kinds::Violation::UnmergedSplitFile { file, .. } => format!("unmerged:{file}"),
                other => format!("{other:?}"),
            })
            .collect()
    };
    // 空の分割ファイルは案内を求められず、残った案内は消えた・空のものだけ指摘する。中身のある分割ファイルは
    // 統合の対象ではない（寄せ戻しは任意）。
    let found = kinds::check_documents(&root, &kinds, &files);
    assert!(found.iter().all(|v| v.is_soft()));
    assert_eq!(
        describe(&found),
        [
            "stale:README.md:docs/readme/empty.md",
            "stale:README.md:docs/readme/gone.md"
        ]
    );
    // 案内を消せば違反は無い。
    write(&root, "README.md", "# 題\n[あ](docs/readme/live.md)\n");
    assert!(kinds::check_documents(&root, &kinds, &files).is_empty());
    // 予約名の空ファイルは対象外で、従来どおり案内を求める。
    write(&root, "docs/readme/AGENTS.md", "");
    let mut with_reserved = files.clone();
    with_reserved.push("docs/readme/AGENTS.md".into());
    let missing: Vec<String> = describe(&kinds::check_documents(&root, &kinds, &with_reserved))
        .into_iter()
        .filter(|d| d.starts_with("missing:"))
        .collect();
    assert_eq!(missing, ["missing:docs/readme/AGENTS.md"]);
    // 案内を直す追い修正の文は、消えたファイルの案内を消すよう伝える。
    let prompt = kinds::fixup_prompt(
        &kinds,
        &[kinds::Violation::StaleMergeLink {
            name: "README".into(),
            path: "README.md".into(),
            file: "docs/readme/empty.md".into(),
        }],
        &files,
        &[],
    );
    assert!(
        prompt.contains("README.md: it still links to `docs/readme/empty.md`"),
        "{prompt}"
    );
}

#[test]
fn merging_back_never_offers_reserved_name_files_in_the_split_dir() {
    let root = split_repo("mb-reserved");
    write(
        &root,
        "README.md",
        "# 題\n[a](docs/readme/a.md)\n[別](docs/readme/AGENTS.md)\n",
    );
    write(&root, "docs/readme/a.md", "中身\n");
    write(&root, "docs/readme/AGENTS.md", "別の種類\n");
    commit_all(&root);
    let kinds = resolve(
        "[kinds.readme]\nallow_split = true\nmax_chars = 1000\n",
        "\"README.md\"",
    );
    let scope = Scope {
        readme: vec![root.join("README.md")],
        ..Scope::default()
    };
    let active: Vec<&ResolvedKind> = kinds.iter().collect();
    let frame = settings_frame(&root, &scope, &active, &[]);
    let line = frame
        .lines()
        .find(|l| l.starts_with("- Merging back:"))
        .unwrap_or_else(|| panic!("{frame}"));
    assert!(line.contains("docs/readme/a.md ("), "{line}");
    assert!(!line.contains("AGENTS.md"), "{line}");
}
