// 設定モジュールのテスト。実環境の設定フォルダーは読み書きしない。
// ファイルを使うテストは cargo が用意する CARGO_TARGET_TMPDIR 配下の一意なフォルダーで行う。
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use scriptura::config::*;
use scriptura::paths::resolve_config_file;

/// 旧形式の同意ブロック（変換のテスト用）。
fn consent() -> &'static str {
    "[consent]\nversion = 1\naccepted_at = \"2026-01-01T00:00:00Z\"\nsource = \"cli\"\n"
}

fn ok(text: &str) -> Config {
    match parse(text) {
        Loaded::Ok(c) => c,
        other => panic!("Ok を期待: {other:?}"),
    }
}

fn invalid(text: &str) -> String {
    match parse(text) {
        Loaded::Invalid(r) => r,
        other => panic!("Invalid を期待: {other:?}"),
    }
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("config-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 現行形式（schema 4）の設定。
fn v4(extra: &str) -> Config {
    ok(&format!("schema = 4\n{extra}"))
}

/// この OS で絶対パスになる文字列（`a/b` → `C:\a\b` / `/a/b`）。
fn abs(path: &str) -> String {
    if cfg!(windows) {
        format!("C:\\{}", path.replace('/', "\\"))
    } else {
        format!("/{path}")
    }
}

/// TOML の文字列配列（リテラル文字列。バックスラッシュをそのまま書ける）。
fn toml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| format!("'{i}'")).collect();
    format!("[{}]", quoted.join(", "))
}

fn watch_text(folders: &[String], exclude: &[String], branches: &[&str]) -> String {
    let branches: Vec<String> = branches.iter().map(|b| b.to_string()).collect();
    format!(
        "[watch]\nfolders = {}\nexclude = {}\nbranches = {}\n",
        toml_list(folders),
        toml_list(exclude),
        toml_list(&branches)
    )
}

/// 判定のテスト用に、検証を通さず `watch` だけを組み立てる（resolve は純粋関数なので OS 非依存で書ける）。
fn watching(folders: &[&str], exclude: &[&str], branches: &[&str]) -> Config {
    let strings = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    Config {
        watch: Watch {
            folders: strings(folders),
            exclude: strings(exclude),
            branches: strings(branches),
        },
        ..Config::default()
    }
}

fn skip_of(c: &Config, root: &str, branch: &str, windows: bool) -> Option<SkipReason> {
    resolve_for_os(c, Path::new(root), branch, windows).skip_reason
}

/// 旧形式（schema 2・同意あり）の設定を変換して読む。
fn legacy(extra: &str) -> (Config, LegacyNotice) {
    let text = format!("schema = 2\n{}\n{extra}", consent());
    let (loaded, notice) = parse_with_notice(&text);
    match loaded {
        Loaded::Ok(c) => (c, notice.expect("旧形式として変換される")),
        other => panic!("Ok を期待: {other:?}"),
    }
}

#[test]
fn defaults_are_safe() {
    let c = ok("");
    assert_eq!(c, Config::default());
    assert_eq!(c.schema, CURRENT_SCHEMA);
    assert_eq!(CURRENT_SCHEMA, 4);
    assert_eq!(c.defaults.documents, Document::ALL.to_vec());
    assert_eq!(c.worker.model, "claude-sonnet-5-6");
    assert_eq!(c.worker.effort, "medium");
    assert_eq!(c.worker.timeout_secs, 1200);
    assert_eq!(c.worker.permission, Permission::Restricted);
    // 監視するフォルダーが無ければ、どこも対象外。
    assert!(c.watch.folders.is_empty());
    assert_eq!(
        resolve(&c, Path::new("/x"), "main").skip_reason,
        Some(SkipReason::NotWatched)
    );
}

#[test]
fn rejects_unknown_keys_and_bad_values() {
    assert!(invalid("bogus = 1").contains("不正"));
    assert!(matches!(parse("[defaults]\nzzz = 1"), Loaded::Invalid(_)));
    assert!(matches!(
        parse("[worker]\npermission = \"yolo\""),
        Loaded::Invalid(_)
    ));
    assert!(matches!(parse("this is = not toml ["), Loaded::Invalid(_)));
    // CHANGELOG.md は組み込みの種類として受け付ける。
    assert!(matches!(
        parse("[defaults]\ndocuments = [\"CHANGELOG.md\"]"),
        Loaded::Ok(_)
    ));
    // 定義の無いカスタム id と、文書名の形をした未知の名前は拒否する。
    assert!(invalid("[defaults]\ndocuments = [\"architecture\"]\n").contains("architecture"));
    assert!(matches!(
        parse("[defaults]\ndocuments = [\"FOO.md\"]"),
        Loaded::Invalid(_)
    ));
    assert!(matches!(
        parse("[defaults]\ndocuments = []"),
        Loaded::Invalid(_)
    ));
    assert!(matches!(
        parse("[worker]\nclaude_path = \"relative/claude\""),
        Loaded::Invalid(_)
    ));
    // 廃止した費用上限（max_budget_usd）は、他の未知キーと同じく拒否する。
    assert!(matches!(
        parse("[worker]\nmax_budget_usd = 0.0"),
        Loaded::Invalid(_)
    ));
    // `[watch]` の未知キーも拒否する。
    assert!(matches!(
        parse("schema = 4\n[watch]\nbogus = true\n"),
        Loaded::Invalid(_)
    ));
}

#[test]
fn newer_schema_is_invalid_even_with_unknown_keys() {
    // schema 4 は現行。未知キーは（schema が同じでも）Invalid だが、理由は schema ではなくキー。
    assert!(matches!(
        parse("schema = 4\nfuture_key = true\n"),
        Loaded::Invalid(_)
    ));
    // schema 5 以上は「新しい schema」として未知キーの有無に関わらず断る（旧版が schema 4 を読む場合も同じ）。
    let r = invalid("schema = 5\nfuture_key = true\n");
    assert!(r.contains("schema"));
    assert!(invalid("schema = 5\n").contains("schema"));
    assert!(invalid("schema = 99\n").contains("schema"));
    assert!(matches!(parse("schema = \"1\""), Loaded::Invalid(_)));
    assert!(matches!(parse("schema = 0"), Loaded::Invalid(_)));
    assert!(matches!(parse("schema = -1"), Loaded::Invalid(_)));
}

#[test]
fn schema_four_round_trips_and_old_schemas_are_saved_as_four() {
    let dir = tmp("schema-roundtrip");
    let file = dir.join("config.toml");
    // 旧形式（1〜3・省略）で読んだ設定も、保存すると常に schema 4。
    for text in ["schema = 1\n", "schema = 2\n", "schema = 3\n", ""] {
        let c = ok(text);
        assert_eq!(c.schema, 4, "{text:?}");
        save_to(&file, &c).unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("schema = 4")
        );
    }
    // 新機能（kinds・CHANGELOG・追加指示・監視の範囲）を使っても schema 4 で書かれ、往復で同じ内容に戻る。
    let watch = watch_text(&[abs("w/x")], &[abs("w/x/vendor")], &["main", "release"]);
    for extra in [
        "[kinds.agents]\nmax_bytes = 20000\n".to_string(),
        "[defaults]\ninstructions = \"日本語で書く\"\n".to_string(),
        "[defaults]\ndocuments = [\"README.md\", \"CHANGELOG.md\"]\n".to_string(),
        "[kinds.architecture]\nguidance = \"構成\"\npaths = [\"docs/ARCHITECTURE.md\"]\n[defaults]\ndocuments = [\"architecture\"]\n".to_string(),
        watch,
    ] {
        let c = v4(&extra);
        save_to(&file, &c).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("schema = 4"), "{text}");
        assert_eq!(load_from(&file), Loaded::Ok(c), "{extra}");
    }
    // 何も設定していない `[watch]` は書かない。
    save_to(&file, &Config::default()).unwrap();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("watch"));
    // メモリ上の schema が古くても、保存は現行の版で書く。
    let mut c = ok("");
    c.schema = 1;
    save_to(&file, &c).unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("schema = 4")
    );
}

#[test]
fn schema_four_rejects_registrations_consent_and_mode_keys() {
    for text in [
        "schema = 4\n[[repository]]\nroot = \"/r\"\n".to_string(),
        "schema = 4\n[enrollment]\npolicy = \"all\"\n".to_string(),
        format!("schema = 4\n{}", consent()),
        "schema = 4\n[defaults]\nmode = \"push\"\n".to_string(),
        // schema 3 でも同意と mode は未知のキー。
        format!("schema = 3\n{}", consent()),
        "schema = 3\n[defaults]\nmode = \"push\"\n".to_string(),
    ] {
        assert!(matches!(parse(&text), Loaded::Invalid(_)), "{text}");
    }
    // schema 4 は変換の対象ではない。
    assert_eq!(parse_with_notice("schema = 4\n").1, None);
}

// ---------------------------------------------------------------------------
// `[watch]` の検証
// ---------------------------------------------------------------------------

#[test]
fn watch_accepts_absolute_distinct_paths_and_defaults_the_branches() {
    let c = v4(&watch_text(
        &[abs("dev"), abs("work")],
        &[abs("dev/vendor")],
        &[],
    ));
    assert_eq!(c.watch.folders, vec![abs("dev"), abs("work")]);
    // 省略（空）は main・master。
    assert!(c.watch.branches.is_empty());
    assert_eq!(c.watch.effective_branches(), vec!["main", "master"]);
    let c = v4(&watch_text(&[abs("dev")], &[], &["release"]));
    assert_eq!(c.watch.effective_branches(), vec!["release"]);
    // folders が空・省略でも有効（何もしない）。
    assert!(v4("[watch]\n").watch.folders.is_empty());
}

#[test]
fn watch_rejects_bad_paths_branches_and_counts() {
    let bad = |folders: &[String], exclude: &[String], branches: &[&str]| {
        parse(&format!(
            "schema = 4\n{}",
            watch_text(folders, exclude, branches)
        ))
    };
    let one = [abs("dev")];
    // 相対パス・空・空白だけ。
    for p in ["relative/dir", "", "   ", "./dev"] {
        let p = [p.to_string()];
        assert!(
            matches!(bad(&p, &[], &[]), Loaded::Invalid(_)),
            "folders {p:?}"
        );
        assert!(
            matches!(bad(&one, &p, &[]), Loaded::Invalid(_)),
            "exclude {p:?}"
        );
    }
    // 正規化後の重複（末尾の区切り・Windows は大文字小文字と区切りの違い）。
    let dup = [
        abs("dev"),
        format!("{}{}", abs("dev"), std::path::MAIN_SEPARATOR),
    ];
    assert!(matches!(bad(&dup, &[], &[]), Loaded::Invalid(_)));
    assert!(matches!(bad(&one, &dup, &[]), Loaded::Invalid(_)));
    if cfg!(windows) {
        let dup = ["C:\\Dev".to_string(), "c:/dev".to_string()];
        assert!(matches!(bad(&dup, &[], &[]), Loaded::Invalid(_)));
    } else {
        // 大文字小文字を区別する OS では別のフォルダー。
        let two = ["/Dev".to_string(), "/dev".to_string()];
        assert!(matches!(bad(&two, &[], &[]), Loaded::Ok(_)));
    }
    // 空のブランチ名。
    assert!(matches!(bad(&one, &[], &[""]), Loaded::Invalid(_)));
    assert!(matches!(
        bad(&one, &[], &["main", "  "]),
        Loaded::Invalid(_)
    ));
    // 最大 64 件（folders・exclude それぞれ）。
    let many = |n: usize| -> Vec<String> { (0..n).map(|i| abs(&format!("w/d{i}"))).collect() };
    assert!(matches!(bad(&many(64), &[], &[]), Loaded::Ok(_)));
    assert!(matches!(bad(&many(65), &[], &[]), Loaded::Invalid(_)));
    assert!(matches!(bad(&one, &many(64), &[]), Loaded::Ok(_)));
    assert!(matches!(bad(&one, &many(65), &[]), Loaded::Invalid(_)));
    // 違反は設定全体の Invalid（理由に項目名が入る）。
    let reason = invalid(&format!(
        "schema = 4\n{}",
        watch_text(&["relative".to_string()], &[], &[])
    ));
    assert!(reason.contains("watch.folders"), "{reason}");
}

// ---------------------------------------------------------------------------
// 判定（resolve）
// ---------------------------------------------------------------------------

#[test]
fn folders_match_themselves_and_their_descendants_by_path_segments() {
    let c = watching(&["D:/Dev"], &[], &[]);
    for windows in [true, false] {
        // 一致と配下。
        assert_eq!(skip_of(&c, "D:/Dev", "main", windows), None);
        assert_eq!(skip_of(&c, "D:/Dev/app", "main", windows), None);
        assert_eq!(skip_of(&c, "D:/Dev/a/b/c", "main", windows), None);
        // 区切り単位: 名前が前方一致するだけの隣のフォルダーは拾わない。
        assert_eq!(
            skip_of(&c, "D:/Dev2", "main", windows),
            Some(SkipReason::NotWatched)
        );
        assert_eq!(
            skip_of(&c, "D:/Dev2/app", "main", windows),
            Some(SkipReason::NotWatched)
        );
        // 親は監視の対象ではない。
        assert_eq!(
            skip_of(&c, "D:/", "main", windows),
            Some(SkipReason::NotWatched)
        );
        assert_eq!(
            skip_of(&c, "E:/Dev/app", "main", windows),
            Some(SkipReason::NotWatched)
        );
    }
    // どれか 1 つの配下なら対象。
    let c = watching(&["D:/Dev", "E:/Work"], &[], &[]);
    assert_eq!(skip_of(&c, "E:/Work/x", "main", false), None);
    // folders が空なら何もしない。
    let c = watching(&[], &[], &[]);
    assert_eq!(
        skip_of(&c, "D:/Dev", "main", false),
        Some(SkipReason::NotWatched)
    );
    // ルート自身を指定したときも区切り単位で扱う。
    let c = watching(&["/"], &[], &[]);
    assert_eq!(skip_of(&c, "/any/repo", "main", false), None);
}

#[test]
fn windows_compares_case_slashes_trailing_separators_and_verbatim_prefix() {
    let c = watching(&["D:\\Dev\\"], &[], &[]);
    for root in [
        "d:\\dev",
        "D:\\DEV\\App",
        "D:/Dev/app",
        "\\\\?\\D:\\Dev\\App",
        "D:\\Dev\\App\\",
    ] {
        assert_eq!(skip_of(&c, root, "main", true), None, "{root}");
    }
    assert_eq!(
        skip_of(&c, "D:\\Dev2", "main", true),
        Some(SkipReason::NotWatched)
    );
    // 他 OS は大文字小文字・バックスラッシュを区別する（末尾の区切りだけ許容）。
    let c = watching(&["/w/Dev/"], &[], &[]);
    assert_eq!(skip_of(&c, "/w/Dev/app", "main", false), None);
    assert_eq!(
        skip_of(&c, "/w/dev/app", "main", false),
        Some(SkipReason::NotWatched)
    );
}

#[test]
fn exclude_wins_over_folders_including_itself() {
    let c = watching(&["D:/Dev"], &["D:/Dev/vendor", "D:/Dev/old"], &[]);
    for windows in [true, false] {
        assert_eq!(skip_of(&c, "D:/Dev/app", "main", windows), None);
        // 除外フォルダー自身とその配下。
        assert_eq!(
            skip_of(&c, "D:/Dev/vendor", "main", windows),
            Some(SkipReason::Excluded)
        );
        assert_eq!(
            skip_of(&c, "D:/Dev/vendor/lib/x", "main", windows),
            Some(SkipReason::Excluded)
        );
        // 名前が前方一致するだけのフォルダーは除外しない。
        assert_eq!(skip_of(&c, "D:/Dev/vendor2", "main", windows), None);
        assert_eq!(skip_of(&c, "D:/Dev/older", "main", windows), None);
    }
    // 監視するフォルダー自身を除外すれば、全体が対象外（一時停止の代わり）。
    let c = watching(&["D:/Dev"], &["D:/Dev"], &[]);
    assert_eq!(
        skip_of(&c, "D:/Dev/app", "main", true),
        Some(SkipReason::Excluded)
    );
    // Windows は除外の比較も大文字小文字を区別しない。
    let c = watching(&["D:/Dev"], &["d:\\dev\\VENDOR"], &[]);
    assert_eq!(
        skip_of(&c, "D:/Dev/Vendor/x", "main", true),
        Some(SkipReason::Excluded)
    );
}

#[test]
fn branches_default_to_main_and_master_and_can_be_replaced() {
    let c = watching(&["D:/Dev"], &[], &[]);
    assert_eq!(skip_of(&c, "D:/Dev/a", "main", false), None);
    assert_eq!(skip_of(&c, "D:/Dev/a", "master", false), None);
    assert_eq!(
        skip_of(&c, "D:/Dev/a", "develop", false),
        Some(SkipReason::BranchNotAllowed)
    );
    let c = watching(&["D:/Dev"], &[], &["release", "main"]);
    assert_eq!(skip_of(&c, "D:/Dev/a", "release", false), None);
    assert_eq!(skip_of(&c, "D:/Dev/a", "main", false), None);
    assert_eq!(
        skip_of(&c, "D:/Dev/a", "master", false),
        Some(SkipReason::BranchNotAllowed)
    );
    // 監視外は、ブランチより先に NotWatched。
    assert_eq!(
        skip_of(&c, "D:/Other", "feature", false),
        Some(SkipReason::NotWatched)
    );
}

#[test]
fn decision_carries_defaults_without_per_repository_overrides() {
    let mut c = watching(&["D:/Dev"], &[], &[]);
    c.defaults.exclude = vec!["*.secret".into()];
    c.defaults.documents = vec![Document::Readme];
    let d = resolve_for_os(&c, Path::new("D:/Dev/a"), "main", false);
    assert_eq!(d.skip_reason, None);
    assert_eq!(d.documents, vec![Document::Readme]);
    let mut want: Vec<String> = DEFAULT_SENSITIVE_PATTERNS
        .iter()
        .map(|s| s.to_string())
        .collect();
    want.push("*.secret".into());
    assert_eq!(d.exclude, want);
    assert_eq!(d.worker, c.worker);
}

/// CHANGELOG を有効にして `D:/Dev` を監視し、`sites` を登録した設定。
fn with_sites(sites: &[&str]) -> Config {
    let mut c = watching(&["D:/Dev"], &[], &[]);
    c.defaults.documents = vec![Document::Readme, Document::Changelog];
    c.kinds.insert(
        "changelog".into(),
        KindSettings {
            changelog: Some(ChangelogSettings {
                sites: sites.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c
}

#[test]
fn changelog_site_needs_the_kind_the_option_and_an_exact_root_in_a_watched_scope() {
    let site = |c: &Config, root: &str, branch: &str| {
        resolve_for_os(c, Path::new(root), branch, true).changelog_site
    };
    let c = with_sites(&["d:\\dev\\SITE\\", "D:/Other/site"]);
    assert!(site(&c, "D:/Dev/site", "main"));
    // 種類の一覧からは外さない。
    let d = resolve_for_os(&c, Path::new("D:/Dev/site"), "main", true);
    assert!(d.kinds.iter().any(|k| k.document == Document::Changelog));
    // 完全一致だけ（配下・親・前方一致は含まない）。
    assert!(!site(&c, "D:/Dev/site/sub", "main"));
    assert!(!site(&c, "D:/Dev/site2", "main"));
    // 監視外・対象外のブランチ。
    assert!(!site(&c, "D:/Other/site", "main"));
    assert!(!site(&c, "D:/Dev/site", "develop"));
    let mut excluded = c.clone();
    excluded.watch.exclude = vec!["D:/Dev/site".into()];
    assert!(!site(&excluded, "D:/Dev/site", "main"));
    // CHANGELOG 種類が無効。
    let mut disabled = c.clone();
    disabled.defaults.documents = vec![Document::Readme];
    assert!(!site(&disabled, "D:/Dev/site", "main"));
    // オプションが OFF。キー無しは ON。
    let mut off = c.clone();
    let settings = off.kinds.get_mut("changelog").unwrap();
    settings.changelog.as_mut().unwrap().skip_sites = Some(false);
    assert!(!site(&off, "D:/Dev/site", "main"));
}

#[test]
fn changelog_sites_are_validated_like_watch_paths() {
    let abs = if cfg!(windows) { "D:/Dev" } else { "/dev-root" };
    let check = |sites: Vec<String>| {
        let mut c = Config::default();
        c.watch.folders = vec![format!("{abs}/work")];
        let mut s = with_sites(&[]).kinds.remove("changelog").unwrap();
        s.changelog.as_mut().unwrap().sites = sites;
        c.kinds.insert("changelog".into(), s);
        c.validate()
    };
    assert_eq!(check(vec![format!("{abs}/work/site")]), Ok(()));
    // リポジトリを直接監視する利用者は、監視フォルダーと同じパスを指定する。
    assert_eq!(check(vec![format!("{abs}/work/")]), Ok(()));
    let many = |n: usize| (0..n).map(|i| format!("{abs}/work/s{i}")).collect();
    assert_eq!(check(many(64)), Ok(()));
    for bad in [
        many(65),
        vec![String::new()],
        vec!["relative/site".into()],
        vec![format!("{abs}/a"), format!("{abs}/a/")],
        vec![abs.to_string()],
    ] {
        let error = check(bad.clone()).unwrap_err();
        assert!(
            error.contains("kinds.changelog.changelog.sites"),
            "{bad:?}: {error}"
        );
    }
}

#[test]
fn canonical_watch_resolves_sites_and_drops_unresolvable_ones() {
    let base = std::fs::canonicalize(tmp("canonical-sites")).unwrap();
    let repo = base.join("dev").join("site");
    std::fs::create_dir_all(&repo).unwrap();
    let mut c = with_sites(&[]);
    c.watch.folders = vec![base.join("dev").to_string_lossy().into_owned()];
    let settings = c.kinds.get_mut("changelog").unwrap();
    settings.changelog.as_mut().unwrap().sites = vec![
        repo.join("..").join("site").to_string_lossy().into_owned(),
        base.join("missing").to_string_lossy().into_owned(),
    ];
    let canonical = c.with_canonical_watch();
    assert!(resolve(&canonical, &repo, "main").changelog_site);
    let sites = &canonical.kinds["changelog"]
        .changelog
        .as_ref()
        .unwrap()
        .sites;
    assert_eq!(sites.len(), 1);
}

#[test]
fn canonical_watch_resolves_existing_paths_and_drops_unresolvable_ones() {
    let base = std::fs::canonicalize(tmp("canonical")).unwrap();
    let dev = base.join("dev");
    let repo = dev.join("app");
    let vendor = dev.join("vendor");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(vendor.join("lib")).unwrap();
    let missing = base.join("missing");
    // `..` を含む記述も、実在のフォルダーへ正規化される。
    let dotted = dev.join("app").join("..");
    let mut c = Config::default();
    c.watch.folders = vec![
        dotted.to_string_lossy().into_owned(),
        missing.to_string_lossy().into_owned(),
    ];
    c.watch.exclude = vec![
        vendor.to_string_lossy().into_owned(),
        missing.join("x").to_string_lossy().into_owned(),
    ];
    let canonical = c.with_canonical_watch();
    // 正規化できない監視フォルダーは落ちる（一致なし）。除外は入力のまま残る（落とすと除外が黙って外れる）。
    assert_eq!(canonical.watch.folders.len(), 1);
    assert_eq!(canonical.watch.exclude.len(), 2);
    assert!(
        canonical
            .watch
            .exclude
            .contains(&missing.join("x").to_string_lossy().into_owned())
    );
    let at = |root: &Path| resolve(&canonical, root, "main").skip_reason;
    assert_eq!(at(&repo), None);
    assert_eq!(at(&dev), None);
    assert_eq!(at(&vendor.join("lib")), Some(SkipReason::Excluded));
    assert_eq!(at(&missing), Some(SkipReason::NotWatched));
    assert_eq!(at(&base), Some(SkipReason::NotWatched));
    // 実在しない除外も、入力のまま効く（監視フォルダーが実在のときに除外が外れない）。
    let mut gone = Config::default();
    gone.watch.folders = vec![dev.to_string_lossy().into_owned()];
    gone.watch.exclude = vec![dev.join("gone").to_string_lossy().into_owned()];
    assert_eq!(
        resolve(&gone.with_canonical_watch(), &dev.join("gone"), "main").skip_reason,
        Some(SkipReason::Excluded)
    );
    // 元の設定は変えない。
    assert_eq!(c.watch.folders.len(), 2);
    // 存在しない監視フォルダーだけなら、何も一致しない。
    let mut only_missing = Config::default();
    only_missing.watch.folders = vec![missing.to_string_lossy().into_owned()];
    assert_eq!(
        resolve(&only_missing.with_canonical_watch(), &repo, "main").skip_reason,
        Some(SkipReason::NotWatched)
    );
}

// ---------------------------------------------------------------------------
// 旧形式の変換（登録は引き継がない）
// ---------------------------------------------------------------------------

#[test]
fn legacy_registrations_are_dropped_and_folders_start_empty() {
    // 同意あり・push・自動登録 all でも、登録と方針は引き継がない。
    let (c, notice) = legacy(
        "[defaults]\nmode = \"push\"\nexclude = [\"*.secret\"]\ninstructions = \"日本語で書く\"\n\
         [worker]\neffort = \"high\"\npermission = \"bypass\"\n\
         [enrollment]\npolicy = \"all\"\nowners = [\"github.com/acme\"]\n\
         [kinds.agents]\nmax_chars = 5000\n\
         [[repository]]\nroot = \"/a\"\n\
         [[repository]]\nroot = \"/b\"\nmode = \"push\"\npaused = true\n",
    );
    assert_eq!(
        notice,
        LegacyNotice {
            from_schema: 2,
            stopped: 2,
            policy_reset: true
        }
    );
    assert!(notice.changed_behavior());
    assert_eq!(c.schema, 4);
    assert!(c.watch.folders.is_empty() && c.watch.exclude.is_empty());
    // 登録と無関係な設定は保つ。
    assert_eq!(c.defaults.exclude, vec!["*.secret".to_string()]);
    assert_eq!(c.defaults.instructions, "日本語で書く");
    assert_eq!(c.worker.effort, "high");
    assert_eq!(c.worker.permission, Permission::Bypass);
    assert_eq!(c.kinds["agents"].max_chars, Some(5000));
    // どのリポジトリも対象外。
    assert_eq!(
        resolve_for_os(&c, Path::new("/a"), "main", false).skip_reason,
        Some(SkipReason::NotWatched)
    );
}

#[test]
fn every_old_schema_is_converted_and_only_dropped_content_changes_behavior() {
    let from = |text: &str| {
        let (loaded, notice) = parse_with_notice(text);
        let Loaded::Ok(c) = loaded else {
            panic!("Ok を期待: {text}");
        };
        (c, notice.expect("旧形式として変換される"))
    };
    // 登録なし・方針なしは schema の書き換えだけ（利用者へ知らせない）。
    for (text, schema) in [
        ("", 1),
        ("schema = 1\n", 1),
        ("schema = 2\n", 2),
        ("schema = 3\n", 3),
    ] {
        let (c, notice) = from(text);
        assert_eq!(notice.from_schema, schema, "{text:?}");
        assert!(!notice.changed_behavior(), "{text:?}");
        assert_eq!(c, Config::default(), "{text:?}");
    }
    // schema 3 の登録（一時停止・移行由来の停止を含む）と方針は、件数だけ数えて捨てる。
    let (c, notice) = from(
        "schema = 3\n[enrollment]\npolicy = \"remote-owner\"\nowners = [\"github.com/acme\"]\n\
         [[repository]]\nroot = \"/a\"\nremote = \"github.com/me/a\"\nbranches = [\"main\"]\ndocuments = [\"README.md\"]\n\
         [[repository]]\nroot = \"/b\"\npaused = true\nmigrated_from = \"propose\"\n\
         [[repository]]\nroot = \"/c\"\nexclude = [\"private/**\"]\n",
    );
    assert_eq!(
        notice,
        LegacyNotice {
            from_schema: 3,
            stopped: 3,
            policy_reset: true
        }
    );
    assert!(c.watch.folders.is_empty());
    // explicit の方針は「破棄した方針」に数えない。
    let (_, notice) = from("schema = 3\n[enrollment]\npolicy = \"explicit\"\n");
    assert!(!notice.changed_behavior());
    // 同意なしの旧ファイルも、モードがどうであれ同じ（登録は捨てる）。
    let (_, notice) = from("[defaults]\nmode = \"push\"\n[[repository]]\nroot = \"/a\"\n");
    assert_eq!((notice.from_schema, notice.stopped), (1, 1));
}

#[test]
fn update_in_always_saves_a_legacy_file_as_schema_four_with_a_backup() {
    let dir = tmp("legacy-save");
    let store = Store::new(dir.join("config.toml"), dir.join("state"));
    let text =
        "schema = 3\n[defaults]\nexclude = [\"*.secret\"]\n[[repository]]\nroot = \"/w/a\"\n";
    std::fs::write(&store.config_file, text).unwrap();
    let snapshot = read_at(&store.config_file);
    assert!(matches!(snapshot.loaded, Loaded::Ok(_)));
    assert_eq!(snapshot.legacy.as_ref().map(|l| l.from_schema), Some(3));
    assert_eq!(snapshot.legacy.as_ref().map(|l| l.stopped), Some(1));
    // 内容が変わらない更新でも、旧形式なら保存する（変換結果を確定させる）。
    let updated = update_in(&store, Some(&snapshot.revision), |_, _| Ok(())).unwrap();
    assert!(updated.saved);
    assert_eq!(updated.previous, snapshot.revision);
    let backup = updated.backup.expect("変更前の内容を退避する");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), text);
    let saved = std::fs::read_to_string(&store.config_file).unwrap();
    assert!(saved.contains("schema = 4"), "{saved}");
    assert!(
        saved.contains("*.secret") && !saved.contains("repository"),
        "{saved}"
    );
    let after = read_at(&store.config_file);
    assert_eq!(after.legacy, None);
    assert_eq!(after.revision, updated.revision);
    // 2 回目は新形式なので、内容が同じなら保存しない。
    let again = update_in(&store, None, |_, _| Ok(())).unwrap();
    assert!(!again.saved && again.backup.is_none());
    assert_eq!(history_in(&store).unwrap().len(), 1);
    // 版が違えば衝突として何も書かない。
    let other = tmp("legacy-conflict");
    let store2 = Store::new(other.join("config.toml"), other.join("state"));
    std::fs::write(&store2.config_file, text).unwrap();
    let before = std::fs::read(&store2.config_file).unwrap();
    assert!(matches!(
        update_in(&store2, Some(&Revision::missing()), |_, _| Ok(())),
        Err(UpdateError::Conflict { .. })
    ));
    assert_eq!(std::fs::read(&store2.config_file).unwrap(), before);
}

/// 廃止した全体の上限（`[defaults] max_chars / max_bytes`）は壊れ扱いにせず読み、どの保存でも消す。
#[test]
fn retired_global_limits_are_read_but_removed_on_every_save() {
    let c = ok("schema = 4\n[defaults]\nmax_chars = 0\nmax_bytes = 10\n");
    assert_eq!(
        (c.defaults.max_chars, c.defaults.max_bytes),
        (Some(0), Some(10))
    );
    let dir = tmp("retired-limits");
    let store = Store::new(dir.join("config.toml"), dir.join("state"));
    let text = "schema = 4\n[defaults]\nmax_chars = 3000\nmax_bytes = 40000\n";
    std::fs::write(&store.config_file, text).unwrap();
    // 何も変えない更新でも消して保存し、消す前の内容を履歴へ 1 件退避する。
    let updated = update_in(&store, None, |_, _| Ok(())).unwrap();
    assert!(updated.saved);
    let backup = updated.backup.expect("変更前の内容を退避する");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), text);
    let saved = std::fs::read_to_string(&store.config_file).unwrap();
    assert!(
        !saved.contains("max_chars") && !saved.contains("max_bytes"),
        "{saved}"
    );
    // 2 回目は消すものが無いので保存しない。
    let again = update_in(&store, None, |_, _| Ok(())).unwrap();
    assert!(!again.saved);
    assert_eq!(history_in(&store).unwrap().len(), 1);
    // 関数が値を入れても、保存では消える。
    update_in(&store, None, |c, _| {
        c.defaults.max_chars = Some(5);
        Ok(())
    })
    .unwrap();
    let saved = std::fs::read_to_string(&store.config_file).unwrap();
    assert!(!saved.contains("max_chars"), "{saved}");
}

#[test]
fn history_entries_in_the_old_format_are_converted_when_read() {
    let dir = tmp("legacy-history");
    let store = Store::new(dir.join("config.toml"), dir.join("state"));
    // 旧形式の内容を履歴へ退避させる（最初の保存で退避される）。
    std::fs::write(
        &store.config_file,
        format!(
            "schema = 2\n{}\n[[repository]]\nroot = \"/w/a\"\n",
            consent()
        ),
    )
    .unwrap();
    update_in(&store, None, |_, _| Ok(())).unwrap();
    let id = history_in(&store).unwrap().remove(0).id;
    let (_, loaded) = history_read_in(&store, &id).unwrap();
    let Loaded::Ok(c) = loaded else {
        panic!("Ok を期待");
    };
    // 履歴を読んでも登録は復元されない。
    assert!(c.watch.folders.is_empty());
}

/// 履歴の id の時刻は固定幅の UTC。受け付ける範囲（年 0000〜9999・うるう秒 :60）を固定する。
#[test]
fn history_ids_accept_only_the_fixed_utc_format() {
    for time in [
        "20260115T123456.123456Z",
        "00000101T000000.000000Z",
        "99991231T235959.999999Z",
        "20240229T000000.000000Z",
        "20260115T123460.000000Z",
    ] {
        assert!(
            is_history_id(&format!("{time}-0123456789ab.toml")),
            "{time}"
        );
    }
    for time in [
        "20260229T000000.000000Z",
        "20261301T000000.000000Z",
        "20260100T000000.000000Z",
        "20260115T240000.000000Z",
        "20260115T126000.000000Z",
        "20260115T123461.000000Z",
        "20260115t123456.123456Z",
        "20260115T123456.123456z",
        "20260115T123456,123456Z",
        "+0260115T123456.123456Z",
        "20260115T123456.12345 Z",
    ] {
        assert!(
            !is_history_id(&format!("{time}-0123456789ab.toml")),
            "{time}"
        );
    }
}

/// 時計が最後の退避より前なら、その 1 マイクロ秒後の id にする（うるう秒・年末の繰り上がりを含む）。
/// 一覧の時刻は id と同じ値の RFC 3339（マイクロ秒 6 桁・Z）。
#[test]
fn history_ids_stay_after_the_last_entry() {
    let cases = [
        ("99981231T235959.999999Z", "99990101T000000.000000Z"),
        ("99981231T235960.000001Z", "99981231T235960.000002Z"),
        ("99981231T235960.999999Z", "99990101T000000.000000Z"),
        ("99980228T101010.000009Z", "99980228T101010.000010Z"),
    ];
    for (i, (last, next)) in cases.into_iter().enumerate() {
        let dir = tmp(&format!("history-next-{i}"));
        let store = Store::new(dir.join("config.toml"), dir.join("state"));
        std::fs::create_dir_all(store.history_dir()).unwrap();
        std::fs::write(
            store
                .history_dir()
                .join(format!("{last}-000000000000.toml")),
            "",
        )
        .unwrap();
        std::fs::write(&store.config_file, "schema = 3\n").unwrap();
        update_in(&store, None, |_, _| Ok(())).unwrap();
        let entries = history_in(&store).unwrap();
        assert_eq!(entries.len(), 2, "{last}");
        assert!(entries[0].id.starts_with(next), "{last}: {}", entries[0].id);
        let t = &entries[0].id;
        assert_eq!(
            entries[0].saved_at,
            format!(
                "{}-{}-{}T{}:{}:{}Z",
                &t[0..4],
                &t[4..6],
                &t[6..8],
                &t[9..11],
                &t[11..13],
                &t[13..22]
            )
        );
    }
}

/// 利用者が置いた年 9999 の末尾の id があっても、保存は失敗せず、その退避を上書きしない。
#[test]
fn history_id_after_the_last_representable_time_does_not_overwrite_it() {
    let dir = tmp("history-max");
    let store = Store::new(dir.join("config.toml"), dir.join("state"));
    std::fs::create_dir_all(store.history_dir()).unwrap();
    let last = store
        .history_dir()
        .join("99991231T235959.999999Z-000000000000.toml");
    std::fs::write(&last, "keep").unwrap();
    std::fs::write(&store.config_file, "schema = 3\n").unwrap();
    update_in(&store, None, |_, _| Ok(())).unwrap();
    assert_eq!(std::fs::read_to_string(&last).unwrap(), "keep");
    assert_eq!(history_in(&store).unwrap().len(), 2);
}

#[test]
fn timeout_boundaries() {
    for (secs, valid) in [(59, false), (60, true), (1500, true), (1501, false)] {
        let r = parse(&format!("[worker]\ntimeout_secs = {secs}"));
        assert_eq!(matches!(r, Loaded::Ok(_)), valid, "timeout {secs}: {r:?}");
    }
}

#[test]
fn normalize_remote_forms() {
    let want = Some("github.com/acme/repo".to_string());
    for raw in [
        "https://github.com/acme/repo",
        "https://github.com/acme/repo.git",
        "https://GitHub.com/Acme/Repo.git/",
        "https://user:token@github.com/acme/repo.git",
        "https://github.com:8443/acme/repo.git",
        "ssh://git@github.com/acme/repo.git",
        "ssh://git@github.com:22/acme/repo.git",
        "git@github.com:acme/repo.git",
        "git@GITHUB.com:Acme/repo",
        "github.com:acme/repo.git",
    ] {
        assert_eq!(normalize_remote(raw), want, "{raw}");
    }
    assert_eq!(
        normalize_remote("git@gitlab.com:a/b/c.git").as_deref(),
        Some("gitlab.com/a/b/c")
    );
    for bad in [
        "",
        "  ",
        "C:\\repo",
        "C:/repo",
        "/local/path",
        "file:///x/y",
        "https://github.com/",
        "https://github.com/onlyowner",
        "git@host:",
    ] {
        assert_eq!(normalize_remote(bad), None, "{bad}");
    }
    assert_eq!(
        owner_of("github.com/acme/repo").as_deref(),
        Some("github.com/acme")
    );
}

#[test]
fn config_file_resolution_order() {
    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |n| map.get(n).cloned()
    }
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-paths");
    let (s, h, home, local, xdg) = (
        base.join("c.toml"),
        base.join("h"),
        base.join("home"),
        base.join("local"),
        base.join("xdg"),
    );
    let p = |x: &Path| x.to_str().unwrap().to_string();
    // SCRIPTURA_CONFIG が最優先。
    let both = [("SCRIPTURA_CONFIG", p(&s)), ("SCRIPTURA_HOME", p(&h))];
    let both: Vec<(&str, &str)> = both.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(resolve_config_file(env(&both), "linux"), s);
    // 次に SCRIPTURA_HOME/config.toml。相対パスの CONFIG は無視。
    assert_eq!(
        resolve_config_file(
            env(&[("SCRIPTURA_CONFIG", "rel.toml"), ("SCRIPTURA_HOME", &p(&h))]),
            "windows"
        ),
        h.join("config.toml")
    );
    // OS 標準。
    assert_eq!(
        resolve_config_file(env(&[("LOCALAPPDATA", &p(&local))]), "windows"),
        local.join("Scriptura/config.toml")
    );
    assert_eq!(
        resolve_config_file(env(&[("USERPROFILE", &p(&home))]), "windows"),
        home.join("AppData/Local/Scriptura/config.toml")
    );
    assert_eq!(
        resolve_config_file(env(&[("HOME", &p(&home))]), "macos"),
        home.join("Library/Application Support/Scriptura/config.toml")
    );
    assert_eq!(
        resolve_config_file(env(&[("HOME", &p(&home))]), "linux"),
        home.join(".config/scriptura/config.toml")
    );
    assert_eq!(
        resolve_config_file(
            env(&[("HOME", &p(&home)), ("XDG_CONFIG_HOME", &p(&xdg))]),
            "linux"
        ),
        xdg.join("scriptura/config.toml")
    );
}

#[test]
fn load_states_and_atomic_save() {
    let dir = tmp("save");
    let file = dir.join("sub").join("config.toml");
    assert_eq!(load_from(&file), Loaded::Missing);

    let mut c = v4(&watch_text(&[abs("w/x")], &[], &["main"]));
    c.defaults.exclude = vec!["a/**".into()];
    save_to(&file, &c).unwrap();
    assert_eq!(load_from(&file), Loaded::Ok(c.clone()));
    // 一時ファイルが残らない。
    let names: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![OsString::from("config.toml")]);

    // 検証に通らない設定は書かず、既存の内容も壊さない。
    let before = std::fs::read(&file).unwrap();
    let mut bad = c.clone();
    bad.worker.timeout_secs = 5;
    assert!(save_to(&file, &bad).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let mut bad = c.clone();
    bad.watch.folders = vec!["relative".into()];
    assert!(save_to(&file, &bad).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);

    // 上書き保存。
    c.defaults.exclude = vec!["b/**".into()];
    save_to(&file, &c).unwrap();
    assert_eq!(load_from(&file), Loaded::Ok(c));

    // 壊れたファイルは Invalid（panic しない）。非 UTF-8 も同様。
    std::fs::write(&file, b"schema = [").unwrap();
    assert!(matches!(load_from(&file), Loaded::Invalid(_)));
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert!(matches!(load_from(&file), Loaded::Invalid(_)));
}

#[test]
fn exclude_patterns_that_could_break_permission_rules_are_invalid() {
    // exclude は `Read(<pattern>)` / `Edit(<pattern>)` の規則へ埋め込まれる。`)`・空白・制御文字・空文字は拒否。
    for bad in [
        "a)b",
        "has space",
        "tab\tchar",
        "nl\nchar",
        "",
        "  ",
        "x) Edit(**",
    ] {
        let text = format!("schema = 4\n[defaults]\nexclude = [\"{bad}\"]\n");
        let r = parse(&text);
        assert!(matches!(r, Loaded::Invalid(_)), "{bad:?}: {r:?}");
    }
    // 通常のグロブは受理される。
    let text =
        "schema = 4\n[defaults]\nexclude = [\"private/**\", \"*.secret\", \"a[0-9]?.txt\"]\n";
    assert!(matches!(parse(text), Loaded::Ok(_)));
}
