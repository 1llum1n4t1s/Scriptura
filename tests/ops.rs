// 設定の保存経路（版・楽観的排他・変更履歴・設定ロック）と ops の操作のテスト。
//
// 隔離: 場所は `config::Store` で明示し、環境変数（SCRIPTURA_* など）は一切触らない。
// 実環境の設定・状態フォルダーは読み書きしない。fixture の置き場は `SCRIPTURA_TEST_BASE`
// （未指定なら cargo の CARGO_TARGET_TMPDIR）。
mod common;
use common::Scratch;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use scriptura::config::{
    self, Config, Document, HISTORY_LIMIT, KindSettings, Loaded, Revision, Store, UpdateError,
};
use scriptura::ops;

/// `Store` と、その作業フォルダー。手放すと（テストの成否を問わず）フォルダーごと消える
/// （残すときは `SCRIPTURA_KEEP_TEST_DIRS`）。
struct TestStore {
    store: Store,
    /// 最後に手放す
    _scratch: Scratch,
}

impl std::ops::Deref for TestStore {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.store
    }
}

/// 設定ファイル（base/config/config.toml）と状態フォルダー（base/state）を分けた場所。
/// 置き場は `SCRIPTURA_TEST_BASE`（未指定なら cargo の CARGO_TARGET_TMPDIR）。
fn store() -> TestStore {
    let parent = std::env::var_os("SCRIPTURA_TEST_BASE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let b = Scratch::create(&parent, "ops-", &uuid::Uuid::new_v4().simple().to_string());
    TestStore {
        store: Store::new(b.join("config").join("config.toml"), b.join("state")),
        _scratch: b,
    }
}

/// 作業フォルダーの中の実在のフォルダー（絶対パス。監視フォルダー・除外の値に使う）。
fn folder(store: &Store, name: &str) -> String {
    let dir = store.state_dir.parent().unwrap().join("work").join(name);
    fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}

/// 監視フォルダー 1 件を持つ設定を保存する（既存の save_to を使う。履歴は作らない）。
fn seed(store: &Store) -> Config {
    let mut c = Config::default();
    c.watch.folders.push(folder(store, "one"));
    config::save_to(&store.config_file, &c).unwrap();
    c
}

fn current(store: &Store) -> Revision {
    config::read_at(&store.config_file).revision
}

fn history_ids(store: &Store) -> Vec<String> {
    config::history_in(store)
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect()
}

// ---------------------------------------------------------------------------
// Revision
// ---------------------------------------------------------------------------

#[test]
fn revision_is_the_sha256_of_the_file_bytes_or_missing() {
    let s = store();
    assert_eq!(current(&s), Revision::missing());
    assert!(current(&s).is_missing());
    assert_eq!(current(&s).as_str(), "missing");
    seed(&s);
    let bytes = fs::read(&s.config_file).unwrap();
    let rev = current(&s);
    assert_eq!(rev, Revision::of(Some(&bytes)));
    assert_eq!(rev.as_str().len(), 64);
    assert_eq!(rev.short(), &rev.as_str()[..12]);
    // 1 バイトでも違えば版も違う。
    let mut changed = bytes.clone();
    changed.push(b'\n');
    assert_ne!(Revision::of(Some(&changed)), rev);
    // 外部から受け取る値の解釈は厳密（形式外は None）。
    assert_eq!(Revision::parse(rev.as_str()), Some(rev.clone()));
    assert_eq!(Revision::parse("missing"), Some(Revision::missing()));
    for bad in [
        "",
        "MISSING",
        &rev.as_str()[..63],
        &rev.as_str().to_uppercase(),
        "../config.toml",
    ] {
        assert_eq!(Revision::parse(bad), None, "{bad}");
    }
    // serde でも同じ規則（フォームの値などをそのまま受けられる）。
    let json = serde_json::to_string(&rev).unwrap();
    assert_eq!(serde_json::from_str::<Revision>(&json).unwrap(), rev);
    assert!(serde_json::from_str::<Revision>("\"zz\"").is_err());
}

// ---------------------------------------------------------------------------
// update: 新規作成・版の照合・衝突・変更なし・検証
// ---------------------------------------------------------------------------

#[test]
fn update_creates_saves_and_reports_revisions() {
    let s = store();
    // 無い状態から作る（期待する版 missing と一致）。退避は無い。
    let u = config::update_in(&s, Some(&Revision::missing()), |c, existed| {
        assert!(!existed);
        // ファイルが無いところへ書くときだけ、AGENTS・DESIGN の 3000 文字を入れる。
        assert_eq!(*c, Config::initial());
        c.defaults.exclude = vec!["x/**".into()];
        Ok(7)
    })
    .unwrap();
    assert_eq!(u.value, 7);
    assert!(u.created && u.saved);
    assert_eq!(u.previous, Revision::missing());
    assert_eq!(u.backup, None);
    assert_eq!(u.revision, current(&s), "返す版は保存したファイルの版");
    assert_eq!(
        config::load_from(&s.config_file),
        Loaded::Ok(u.config.clone())
    );
    assert!(history_ids(&s).is_empty());

    // 期待する版つきの変更。直前の内容がそのまま退避される。
    let before = fs::read(&s.config_file).unwrap();
    let u2 = config::update_in(&s, Some(&u.revision), |c, existed| {
        assert!(existed);
        c.worker.timeout_secs = 300;
        Ok(())
    })
    .unwrap();
    assert!(u2.saved && !u2.created);
    assert_eq!(u2.previous, u.revision);
    let backup = u2.backup.clone().unwrap();
    assert_eq!(
        fs::read(&backup).unwrap(),
        before,
        "退避は生のバイト列そのもの"
    );
    assert!(backup.starts_with(s.history_dir()));
    let ids = history_ids(&s);
    assert_eq!(ids.len(), 1);
    assert!(ids[0].ends_with(&format!("-{}.toml", u.revision.short())));
    assert!(config::is_history_id(&ids[0]));
    // 設定フォルダーには config.toml だけが残る（履歴・ロックは状態フォルダー）。
    let names: Vec<_> = fs::read_dir(s.config_file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
    assert!(s.lock_path().exists());
}

#[test]
fn stale_revision_is_a_conflict_and_writes_nothing() {
    let s = store();
    seed(&s);
    let stale = current(&s);
    // 他（外部の編集）で変更される。
    let mut c = match config::load_from(&s.config_file) {
        Loaded::Ok(c) => c,
        other => panic!("{other:?}"),
    };
    c.worker.timeout_secs = 600;
    config::save_to(&s.config_file, &c).unwrap();
    let after_external = fs::read(&s.config_file).unwrap();
    let mut called = false;
    let err = config::update_in(&s, Some(&stale), |c, _| {
        called = true;
        c.worker.timeout_secs = 900;
        Ok(())
    })
    .unwrap_err();
    assert!(!called, "衝突したら変更関数を呼ばない");
    assert_eq!(
        err,
        UpdateError::Conflict {
            expected: stale.clone(),
            actual: Revision::of(Some(&after_external)),
        }
    );
    assert!(err.to_string().contains("他で変更"));
    assert_eq!(fs::read(&s.config_file).unwrap(), after_external);
    assert!(history_ids(&s).is_empty());
    // 無いはずのファイルが在る場合も衝突（新規作成の競合）。
    let err = config::update_in(&s, Some(&Revision::missing()), |_, _| Ok(())).unwrap_err();
    assert!(matches!(err, UpdateError::Conflict { .. }));
    // ops の操作も同じ（ロック前の事前確認で止まる）。
    let err = ops::set_excluded(&s, &folder(&s, "one"), true, Some(&stale)).unwrap_err();
    assert!(matches!(err, UpdateError::Conflict { .. }));
    assert_eq!(fs::read(&s.config_file).unwrap(), after_external);
}

#[test]
fn unchanged_content_is_not_saved_and_not_backed_up() {
    let s = store();
    seed(&s);
    let before = fs::read(&s.config_file).unwrap();
    let rev = current(&s);
    let u = config::update_in(&s, Some(&rev), |_, _| Ok(())).unwrap();
    assert!(!u.saved && u.backup.is_none());
    assert_eq!(u.revision, rev);
    assert_eq!(fs::read(&s.config_file).unwrap(), before);
    // 同じ除外を繰り返しても履歴は 1 件しか増えない。
    let one = folder(&s, "one");
    assert!(ops::set_excluded(&s, &one, true, None).unwrap().changed);
    assert!(!ops::set_excluded(&s, &one, true, None).unwrap().changed);
    assert_eq!(history_ids(&s).len(), 1);
}

#[test]
fn invalid_result_and_rejection_write_nothing() {
    let s = store();
    seed(&s);
    let before = fs::read(&s.config_file).unwrap();
    let err = config::update_in(&s, None, |c, _| {
        c.worker.timeout_secs = 5;
        Ok(())
    })
    .unwrap_err();
    assert!(
        matches!(err, UpdateError::Invalid(ref r) if r.contains("timeout_secs")),
        "{err:?}"
    );
    let err = config::update_in(&s, None, |_, _| Err::<(), _>("拒否".to_string())).unwrap_err();
    assert_eq!(err, UpdateError::Rejected("拒否".into()));
    assert_eq!(fs::read(&s.config_file).unwrap(), before);
    assert!(history_ids(&s).is_empty());
    // 対象に挙げたカスタム種類の定義は消せない（検証に通らない）。
    let custom = KindSettings {
        paths: vec!["docs/ARCHITECTURE.md".into()],
        guidance: Some("構成を書く".into()),
        ..KindSettings::default()
    };
    ops::set_kind(&s, "architecture", Some(custom), None).unwrap();
    ops::edit(&s, None, |c| {
        c.defaults.documents = vec![Document::Readme, Document::Custom("architecture".into())];
        Ok(())
    })
    .unwrap();
    let before = fs::read(&s.config_file).unwrap();
    let err = ops::set_kind(&s, "architecture", None, None).unwrap_err();
    assert!(
        matches!(err, UpdateError::Invalid(ref r) if r.contains("architecture")),
        "{err:?}"
    );
    assert_eq!(fs::read(&s.config_file).unwrap(), before);
    // id の形式外は拒否。
    assert!(matches!(
        ops::set_kind(&s, "../x", None, None),
        Err(UpdateError::Rejected(_))
    ));
}

// ---------------------------------------------------------------------------
// 壊れた設定は書き換えない
// ---------------------------------------------------------------------------

#[test]
fn broken_config_is_never_rewritten() {
    let s = store();
    fs::create_dir_all(s.config_file.parent().unwrap()).unwrap();
    let broken = "this = is = broken\n";
    fs::write(&s.config_file, broken).unwrap();
    // ops の書き込み系はロックを取る前に拒否する（状態フォルダーを作らない）。
    let one = folder(&s, "one");
    for err in [
        ops::set_excluded(&s, &one, true, None).unwrap_err(),
        ops::watch_remove(&s, &one, None).unwrap_err(),
        ops::set_branches(&s, vec!["main".into()], None).unwrap_err(),
    ] {
        assert!(matches!(err, UpdateError::Broken { .. }), "{err:?}");
        let message = err.to_string();
        assert!(message.contains("壊れている"), "{message}");
        // 理由は先頭行だけ（設定ファイルの内容を出力に写さない）。
        assert!(!message.contains('\n'), "{message}");
    }
    assert!(
        !s.state_dir.exists(),
        "拒否しただけで状態フォルダーを作らない"
    );
    // update_in は版が一致していても書き換えない。
    let rev = current(&s);
    let err = config::update_in(&s, Some(&rev), |c, _| {
        *c = Config::default();
        Ok(())
    })
    .unwrap_err();
    assert!(matches!(err, UpdateError::Broken { .. }));
    // 非 UTF-8 も同じ。
    assert_eq!(fs::read_to_string(&s.config_file).unwrap(), broken);
    fs::write(&s.config_file, [0xff, 0xfe, 0x00]).unwrap();
    assert!(matches!(
        ops::edit(&s, None, |_| Ok(())),
        Err(UpdateError::Broken { .. })
    ));
    assert_eq!(fs::read(&s.config_file).unwrap(), [0xff, 0xfe, 0x00]);
    assert!(history_ids(&s).is_empty());
}

#[test]
fn invalid_watch_edits_are_refused_and_no_op_edits_create_nothing() {
    // 範囲が広がる操作の記録は実環境の状態 DB に触れるので、ここでは拒否経路と、範囲が狭まる・変わらない操作だけを
    // 確かめる（広がる操作と記録は tests/cli.rs が隔離した環境の子プロセスで確かめる）。
    let s = store();
    let one = folder(&s, "one");
    // 絶対パスでないもの・存在しないフォルダーは、ロックを取る前に拒否する。
    for err in [
        ops::watch_add(&s, "relative/dir", None).unwrap_err(),
        ops::watch_add(&s, &format!("{one}-missing"), None).unwrap_err(),
        ops::set_excluded(&s, "relative/dir", true, None).unwrap_err(),
    ] {
        assert!(matches!(err, UpdateError::Rejected(_)), "{err:?}");
    }
    assert!(!s.state_dir.exists() && !s.config_file.exists());
    // 設定が無いときの変化のない操作は、設定ファイルも状態フォルダーも作らない。
    let done = ops::set_excluded(&s, &one, false, None).unwrap();
    assert!(!done.changed && done.revision.is_missing());
    assert!(ops::watch_remove(&s, &one, None).is_ok());
    assert!(!s.state_dir.exists() && !s.config_file.exists());
    // 除外の追加は範囲が狭まるので、設定が無くても作って保存できる（schema 4・監視フォルダーは空のまま）。
    let done = ops::set_excluded(&s, &one, true, None).unwrap();
    assert!(done.changed);
    match config::load_from(&s.config_file) {
        Loaded::Ok(c) => {
            assert_eq!(c.schema, config::CURRENT_SCHEMA);
            assert_eq!(c.watch.exclude.len(), 1);
            assert!(c.watch.folders.is_empty());
        }
        other => panic!("{other:?}"),
    }
    // 監視フォルダーを外す（範囲が狭まる）と、ほかの設定は残る。
    let s = store();
    seed(&s);
    let done = ops::watch_remove(&s, &folder(&s, "one"), None).unwrap();
    assert!(done.changed && done.watch.folders.is_empty());
    assert!(
        !ops::watch_remove(&s, &folder(&s, "one"), None)
            .unwrap()
            .changed
    );
    // 対象ブランチは、同じ内容への置き換えなら変更なし（範囲も変わらない）。
    let done = ops::set_branches(&s, Vec::new(), None).unwrap();
    assert!(!done.changed);
}

// ---------------------------------------------------------------------------
// 変更履歴: 件数上限・退避内容・id の検証・復元
// ---------------------------------------------------------------------------

#[test]
fn history_keeps_the_newest_entries_up_to_the_limit() {
    let s = store();
    seed(&s);
    // 利用者が置いた別のファイルは刈り込みの対象外。
    fs::create_dir_all(s.history_dir()).unwrap();
    let foreign = s.history_dir().join("note.txt");
    fs::write(&foreign, "keep").unwrap();
    let total = HISTORY_LIMIT + 5;
    let mut previous_bytes = Vec::new();
    for i in 0..total {
        previous_bytes.push(fs::read(&s.config_file).unwrap());
        ops::edit(&s, Some(&current(&s)), |c| {
            c.defaults.exclude = vec![format!("p{i}/**")];
            Ok(())
        })
        .unwrap();
    }
    let entries = config::history_in(&s).unwrap();
    assert_eq!(entries.len(), HISTORY_LIMIT);
    // 新しい順。名前順＝時系列（連続した更新でも順序が崩れない）。
    let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.reverse();
    assert_eq!(ids, sorted);
    // 残るのは最新の 50 件で、各退避はその時点の変更前の内容そのもの。
    for (entry, expected) in entries.iter().zip(previous_bytes.iter().rev()) {
        assert_eq!(&fs::read(&entry.path).unwrap(), expected, "{}", entry.id);
        assert_eq!(entry.revision_prefix, Revision::of(Some(expected)).short());
        assert_eq!(entry.size, expected.len() as u64);
        assert!(entry.saved_at.ends_with('Z'));
        let (bytes, loaded) = ops::read_history(&s, &entry.id).unwrap();
        assert_eq!(&bytes, expected);
        assert!(matches!(loaded, Loaded::Ok(_)));
    }
    assert!(foreign.exists());
    // 一時ファイルが残らない。
    let leftovers: Vec<_> = fs::read_dir(s.history_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn history_ids_are_strictly_validated() {
    let s = store();
    seed(&s);
    ops::set_excluded(&s, &folder(&s, "one"), true, None).unwrap();
    let id = history_ids(&s).remove(0);
    assert!(config::is_history_id(&id));
    // 設定ファイルを履歴フォルダーの隣に置いても、相対パスでは読めない。
    fs::copy(&s.config_file, s.state_dir.join("config.toml")).unwrap();
    for bad in [
        "../config.toml",
        "..\\config.toml",
        "",
        "note.txt",
        &format!("../{id}"),
        &format!("{id}/"),
        &id.replace(".toml", ".TOML"),
        &id.replace('T', ":"),
        "20261115T123456.123456Z-ABCDEF012345.toml",
        "20261115T123456.123456Z-abcdef01234.toml",
        "2026111XT123456.123456Z-abcdef012345.toml",
        "20261399T123456.123456Z-abcdef012345.toml",
    ] {
        assert!(!config::is_history_id(bad), "{bad}");
        assert!(ops::read_history(&s, bad).is_err(), "{bad}");
        assert!(ops::restore(&s, bad, None).is_err(), "{bad}");
    }
    // 形式は正しいが存在しない id。
    let absent = "20000101T000000.000000Z-000000000000.toml";
    assert!(config::is_history_id(absent));
    assert!(ops::read_history(&s, absent).is_err());
}

#[test]
fn restore_goes_through_update_and_keeps_the_pre_restore_content() {
    let s = store();
    seed(&s);
    let original = fs::read(&s.config_file).unwrap();
    ops::edit(&s, None, |c| {
        c.worker.timeout_secs = 300;
        Ok(())
    })
    .unwrap();
    let paused_bytes = fs::read(&s.config_file).unwrap();
    let id = history_ids(&s).remove(0);
    let (bytes, _) = ops::read_history(&s, &id).unwrap();
    assert_eq!(bytes, original);
    // 古い版を期待すると衝突。
    let stale = Revision::of(Some(&original));
    assert!(matches!(
        ops::restore(&s, &id, Some(&stale)),
        Err(UpdateError::Conflict { .. })
    ));
    // 現在の版を期待して復元する。
    let u = ops::restore(&s, &id, Some(&current(&s))).unwrap();
    assert!(u.saved);
    match config::load_from(&s.config_file) {
        Loaded::Ok(c) => assert_eq!(c.worker.timeout_secs, 1200),
        other => panic!("{other:?}"),
    }
    // 復元前の内容（変更後）も履歴に残る。
    let entries = config::history_in(&s).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(fs::read(&entries[0].path).unwrap(), paused_bytes);
    // 今の版で読めない履歴（壊れた退避）は復元しない。
    let bad_id = "20000101T000000.000000Z-000000000000.toml";
    fs::write(s.history_dir().join(bad_id), "broken = = =").unwrap();
    let before = fs::read(&s.config_file).unwrap();
    assert!(matches!(
        ops::restore(&s, bad_id, None),
        Err(UpdateError::Invalid(_))
    ));
    assert_eq!(fs::read(&s.config_file).unwrap(), before);
}

// ---------------------------------------------------------------------------
// 設定ロック
// ---------------------------------------------------------------------------

#[test]
fn concurrent_updates_do_not_lose_changes() {
    let s = Arc::new(store());
    seed(&s);
    const N: usize = 12;
    let threads: Vec<_> = (0..2)
        .map(|t| {
            let s = Arc::clone(&s);
            std::thread::spawn(move || {
                for i in 0..N {
                    // 期待する版なし（CLI と同じ）の read-modify-write。ロックが無いと後勝ちで消える。
                    ops::edit(&s, None, |c| {
                        c.defaults.exclude.push(format!("t{t}-{i}/**"));
                        Ok(())
                    })
                    .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    match config::load_from(&s.config_file) {
        Loaded::Ok(c) => assert_eq!(c.defaults.exclude.len(), 2 * N, "{:?}", c.defaults.exclude),
        other => panic!("{other:?}"),
    }
    assert_eq!(history_ids(&s).len(), 2 * N);
}

#[test]
fn update_waits_for_the_config_lock() {
    let s = store();
    seed(&s);
    fs::create_dir_all(&s.state_dir).unwrap();
    // 別の書き手がロックを持っている状態を作り、少ししてから外す。
    let holder = rusqlite::Connection::open(s.lock_path()).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let flag = released.clone();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        // 解放の直前に印を立てる（戻った時点で印があれば、ロックを待っている）。
        flag.store(true, Ordering::SeqCst);
        drop(holder);
    });
    ops::set_excluded(&s, &folder(&s, "one"), true, None).unwrap();
    assert!(released.load(Ordering::SeqCst), "ロックが外れるまで待つ");
    release.join().unwrap();
}

// ---------------------------------------------------------------------------
// 保存場所
// ---------------------------------------------------------------------------

#[test]
fn store_current_uses_the_state_db_folder() {
    // 環境変数は読むだけ（書き換えない）。状態 DB の親フォルダーが基点であることだけを確かめる。
    let s = Store::current();
    let db = scriptura::maintenance::state_db_path();
    assert_eq!(
        Some(s.state_dir.as_path()),
        db.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .or(Some(Path::new(".")))
    );
    assert_eq!(s.lock_path(), s.state_dir.join("config-lock.sqlite3"));
    assert_eq!(s.history_dir(), s.state_dir.join("config-history"));
}

// ---------------------------------------------------------------------------
// 履歴の復元: 監視の範囲が狭まる復元は記録なしで戻せる（広がる復元の記録は tests/cli.rs で隔離して確かめる）
// ---------------------------------------------------------------------------

#[test]
fn restore_of_a_narrower_watch_range_needs_no_record() {
    let s = store();
    seed(&s);
    // 監視フォルダーを足した版（範囲が広い）から、足す前の版へ戻す。
    ops::edit(&s, None, |c| {
        c.watch.folders.push(folder(&s, "two"));
        Ok(())
    })
    .unwrap();
    let before_two = history_ids(&s).remove(0);
    ops::restore(&s, &before_two, None).unwrap();
    match config::load_from(&s.config_file) {
        Loaded::Ok(c) => assert_eq!(c.watch.folders, vec![folder(&s, "one")]),
        other => panic!("{other:?}"),
    }
    assert!(
        !s.state_dir.join("state.sqlite3").exists(),
        "範囲が狭まる復元は状態 DB に記録しない"
    );
}

// ---------------------------------------------------------------------------
// 旧形式からの変換の通知・親フォルダーの除外の下での再開
// ---------------------------------------------------------------------------

#[test]
fn the_first_write_to_a_legacy_config_reports_the_dropped_registrations_once() {
    let s = store();
    fs::create_dir_all(s.config_file.parent().unwrap()).unwrap();
    let legacy = "schema = 3\n[[repository]]\nroot = \"/x\"\n[[repository]]\nroot = \"/y\"\n";
    fs::write(&s.config_file, legacy).unwrap();
    let one = folder(&s, "one");
    // 範囲が狭まる書き込み（状態 DB に触れない）が、旧形式を schema 4 で保存し、捨てた登録を返す。
    let done = ops::set_excluded(&s, &one, true, None).unwrap();
    let notice = done.legacy.expect("変換して登録を捨てたことを返す");
    assert_eq!(notice.stopped, 2);
    // 変換は 1 回きり。以降の書き込みは通知を返さない。
    let again = ops::watch_remove(&s, &one, None).unwrap();
    assert!(again.legacy.is_none());
    // 捨てる登録が無い旧形式（schema の書き換えだけ）も通知しない。
    let s = store();
    fs::create_dir_all(s.config_file.parent().unwrap()).unwrap();
    fs::write(&s.config_file, "schema = 3\n").unwrap();
    let done = ops::set_excluded(&s, &folder(&s, "one"), true, None).unwrap();
    assert!(done.legacy.is_none());
}

#[test]
fn resume_is_refused_under_a_parent_exclusion_and_names_the_parent() {
    let s = store();
    let group = folder(&s, "group");
    let child = Path::new(&group).join("repo");
    fs::create_dir_all(&child).unwrap();
    let child = child.to_string_lossy().into_owned();
    ops::edit(&s, None, |c| {
        c.watch.folders.push(group.clone());
        c.watch.exclude.push(group.clone());
        Ok(())
    })
    .unwrap();
    let before = current(&s);
    let found = ops::excluded_by_parent(&loaded_watch(&s), &child);
    assert!(
        found.is_some_and(|p| same_text(&p) == same_text(&group)),
        "親の除外のパスを返す"
    );
    let err = ops::resume(&s, &child, None).unwrap_err();
    match err {
        UpdateError::Rejected(m) => assert!(same_text(&m).contains(&same_text(&group)), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(current(&s), before, "断るときは何も書かない");
    // リポジトリ自身の除外項目があっても、それを外した後に親の除外が残るので、親の除外を返す（詳細画面も再開を出さない）。
    ops::set_excluded(&s, &child, true, None).unwrap();
    assert!(ops::excluded_by_parent(&loaded_watch(&s), &child).is_some());
    // 自身と親の両方で除外されているときは、自身の項目を外しても親の除外が残るので、断って何も書かない。
    let both = current(&s);
    match ops::resume(&s, &child, None).unwrap_err() {
        UpdateError::Rejected(m) => assert!(same_text(&m).contains(&same_text(&group)), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(current(&s), both, "断るときは何も書かない");
}

// ---------------------------------------------------------------------------
// Web サイトの指定（CHANGELOG を持たないリポジトリ）
// ---------------------------------------------------------------------------

/// Git リポジトリにした作業フォルダー（置き場がこのリポジトリの中なので、init しないと親が返る）。
fn repo(store: &Store, name: &str) -> String {
    let dir = folder(store, name);
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    dir
}

fn loaded(store: &Store) -> Config {
    match config::load_from(&store.config_file) {
        Loaded::Ok(c) => c,
        other => panic!("{other:?}"),
    }
}

fn sites(c: &Config) -> Vec<String> {
    c.kinds
        .get("changelog")
        .and_then(|k| k.changelog.as_ref())
        .map_or_else(Vec::new, |c| c.sites.iter().map(|s| same_text(s)).collect())
}

#[test]
fn set_site_adds_and_removes_through_the_revision_checked_update() {
    let s = store();
    seed(&s);
    let site = repo(&s, "site");
    let stale = Revision::of(Some(b"other"));
    assert!(matches!(
        ops::set_site(&s, &site, true, Some(&stale)),
        Err(UpdateError::Conflict { .. })
    ));
    let before = current(&s);
    // 未指定の解除は何も書かない（空の表も作らない）。
    assert!(!ops::set_site(&s, &site, false, None).unwrap().changed);
    assert_eq!(current(&s), before);
    assert!(history_ids(&s).is_empty());
    // 下の階層を指しても、リポジトリのルートを保存する。
    let sub = Path::new(&site).join("src");
    fs::create_dir_all(&sub).unwrap();
    let done = ops::set_site(&s, &sub.to_string_lossy(), true, Some(&before)).unwrap();
    assert!(done.changed);
    assert_eq!(done.revision, current(&s));
    assert_eq!(sites(&loaded(&s)).len(), 1);
    assert!(sites(&loaded(&s))[0].ends_with("/work/site"));
    assert!(!ops::set_site(&s, &site, true, None).unwrap().changed);
    assert_eq!(history_ids(&s).len(), 1);
    // 消えたフォルダーの指定も外せる。
    fs::remove_dir_all(&site).unwrap();
    assert!(ops::set_site(&s, &site, false, None).unwrap().changed);
    assert!(sites(&loaded(&s)).is_empty());
    // 設定が無いときの解除はファイルを作らない。
    let s = store();
    let done = ops::set_site(&s, &folder(&s, "x"), false, None).unwrap();
    assert!(!done.changed && done.revision.is_missing());
    assert!(!s.config_file.exists());
}

#[test]
fn set_site_rejections_write_nothing() {
    let s = store();
    let watched = repo(&s, "one");
    seed(&s);
    let before = current(&s);
    assert!(matches!(
        ops::set_site(&s, "relative/dir", true, None),
        Err(UpdateError::Rejected(_))
    ));
    let missing = Path::new(&watched).with_file_name("absent");
    assert!(matches!(
        ops::set_site(&s, &missing.to_string_lossy(), true, None),
        Err(UpdateError::Rejected(_))
    ));
    // 監視フォルダーの親は指定できない。
    let ancestor = repo(&s, "");
    assert!(matches!(
        ops::set_site(&s, &ancestor, true, None),
        Err(UpdateError::Invalid(_))
    ));
    assert_eq!(current(&s), before);
    assert!(!s.state_dir.exists(), "拒否はロックを取る前");
}

#[test]
fn added_site_removals_compares_the_effective_sets() {
    let s = store();
    let site = repo(&s, "site");
    let mut off = Config::default();
    ops::apply_site(&mut off, &site, true);
    // CHANGELOG が対象の文書に無ければ、指定しても削除は起きない。
    assert!(ops::added_site_removals(&Config::default(), &off).is_empty());
    let mut on = off.clone();
    on.defaults.documents.push(Document::Changelog);
    let mut enabled = Config::default();
    enabled.defaults.documents.push(Document::Changelog);
    assert_eq!(ops::added_site_removals(&enabled, &on).len(), 1);
    assert!(ops::added_site_removals(&on, &on).is_empty());
    assert!(ops::added_site_removals(&on, &enabled).is_empty());
    // 対象の文書へ CHANGELOG を戻す・skip_sites を ON に戻すと、指定済みのサイトが削除対象になる。
    assert_eq!(ops::added_site_removals(&off, &on).len(), 1);
    let mut kept = on.clone();
    kept.kinds
        .get_mut("changelog")
        .unwrap()
        .changelog
        .as_mut()
        .unwrap()
        .skip_sites = Some(false);
    assert!(ops::added_site_removals(&enabled, &kept).is_empty());
    assert_eq!(ops::added_site_removals(&kept, &on).len(), 1);
}

/// 区切りと大文字小文字の差を除いた比較用の表記。
fn same_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c == std::path::MAIN_SEPARATOR {
                '/'
            } else {
                c
            }
        })
        .collect::<String>()
        .to_lowercase()
}

fn loaded_watch(store: &Store) -> config::Watch {
    match config::load_from(&store.config_file) {
        Loaded::Ok(c) => c.watch,
        other => panic!("{other:?}"),
    }
}
