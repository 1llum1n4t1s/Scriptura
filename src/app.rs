use crate::paths;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 単独 `install` の記録（状態フォルダー直下）。
pub const INSTALL_RECORD: &str = "install.json";
/// 以前の版の記録（導入先直下）。読み取りのフォールバックだけに使う。
pub const LEGACY_INSTALL_RECORD: &str = "current.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// 既に同じ内容で、何もしていない。
    Unchanged,
    /// 実行ファイルが無かったので新しく置いた。
    Created,
    /// 既存の実行ファイルを置き換えた。
    Replaced,
}

/// 固定の実行ファイルを、内容を検証したうえで置き換える。
pub fn place_executable(target: &Path, bytes: &[u8]) -> Result<Placement, String> {
    let err = |e: std::io::Error| e.to_string();
    let directory = target.parent().ok_or("INVALID_INSTALL_ROOT")?;
    fs::create_dir_all(directory).map_err(err)?;
    if fs::read(target).is_ok_and(|current| current == bytes) {
        cleanup_retired(directory);
        return Ok(Placement::Unchanged);
    }
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let incoming = directory.join(format!(".scriptura-{suffix}.new"));
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&incoming)
            .map_err(err)?;
        file.write_all(bytes).map_err(err)?;
        file.sync_all().map_err(err)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&incoming, fs::Permissions::from_mode(0o755)).map_err(err)?;
    }
    if fs::read(&incoming).map_err(err)? != bytes {
        let _ = fs::remove_file(&incoming);
        return Err("INSTALL_COPY_VERIFICATION_FAILED".into());
    }
    let existed = target.exists();
    if existed {
        let retired = directory.join(format!(".scriptura-{suffix}.old"));
        fs::rename(target, &retired).map_err(err)?;
        if let Err(e) = fs::rename(&incoming, target) {
            let _ = fs::rename(&retired, target);
            return Err(e.to_string());
        }
    } else {
        fs::rename(&incoming, target).map_err(err)?;
    }
    cleanup_retired(directory);
    Ok(if existed {
        Placement::Replaced
    } else {
        Placement::Created
    })
}

fn cleanup_retired(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".scriptura-") && (name.ends_with(".old") || name.ends_with(".new")) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// 実行中の自分自身を導入先へ置く。
pub fn install() -> Result<Value, String> {
    let app = paths::app_dir();
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let bytes = fs::read(&current).map_err(|e| e.to_string())?;
    let target = paths::app_executable(&app);
    let placement = place_executable(&target, &bytes)?;
    let record =
        json!({"version":VERSION,"sha256":crate::maintenance::hash(&bytes),"executable":target});
    let state = paths::state_dir();
    fs::create_dir_all(&state).map_err(|e| e.to_string())?;
    crate::config::write_atomic(
        &state.join(INSTALL_RECORD),
        &serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "status": match placement { Placement::Unchanged => "already-current", _ => "installed" },
        "version": VERSION,
        "installRoot": app,
        "executable": target,
        "replaced": placement == Placement::Replaced
    }))
}

/// 単独 `install` で導入した版。状態フォルダーの `install.json` を先に読み、無ければ（または読めなければ）
/// 以前の版が導入先に書いた `current.json` を読む。どちらも無ければ None。
pub fn installed_version(state_dir: &Path, app_dir: &Path) -> Option<Value> {
    let read = |path: std::path::PathBuf| {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .map(|v| v["version"].clone())
            .filter(|v| v.is_string())
    };
    read(state_dir.join(INSTALL_RECORD)).or_else(|| read(app_dir.join(LEGACY_INSTALL_RECORD)))
}

/// 導入状態と状態フォルダの場所。worker の設定は利用者設定（config）が正本なので、cli::status が足す。
/// 既存のキーは改名しない（スキル・利用者のスクリプトが読むため）。Setup 版の情報は `setup` に足す。
pub fn status() -> Value {
    let app = paths::app_dir();
    let exe = paths::app_executable(&app);
    let installed = installed_version(&paths::state_dir(), &app);
    let setup = crate::app_update::setup_status();
    let standalone = exe.is_file();
    json!({
        "version": VERSION,
        "installRoot": app,
        "executable": exe,
        "installed": standalone,
        "installForm": install_form(setup["managed"].as_bool() == Some(true), runs_from(&exe)),
        "installedVersion": installed,
        "stateDir": paths::state_dir(),
        "stateDb": crate::maintenance::state_db_path(),
        "setup": setup
    })
}

/// 実行中の exe が、単独 `install` の導入先の exe と同じファイルか（どちらかの実体が取れなければ偽）。
fn runs_from(exe: &Path) -> bool {
    match (
        std::env::current_exe().and_then(fs::canonicalize),
        fs::canonicalize(exe),
    ) {
        (Ok(running), Ok(installed)) => running == installed,
        _ => false,
    }
}

/// 導入の形の判定（Setup 版を優先し、次に実行中の exe が単独導入のもの、どちらでもなければ other）。
pub fn install_form(setup_managed: bool, running_standalone: bool) -> &'static str {
    if setup_managed {
        "setup"
    } else if running_standalone {
        "standalone"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_version_prefers_install_json_and_falls_back_to_current_json() {
        let root =
            std::env::temp_dir().join(format!("scriptura-installed-{}", uuid::Uuid::new_v4()));
        let (state, app) = (root.join("state"), root.join("app"));
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&app).unwrap();
        assert_eq!(installed_version(&state, &app), None);
        fs::write(app.join(LEGACY_INSTALL_RECORD), br#"{"version":"0.0.9"}"#).unwrap();
        assert_eq!(installed_version(&state, &app), Some(json!("0.0.9")));
        fs::write(state.join(INSTALL_RECORD), br#"{"version":"0.1.0"}"#).unwrap();
        assert_eq!(installed_version(&state, &app), Some(json!("0.1.0")));
        fs::write(state.join(INSTALL_RECORD), b"{ broken").unwrap();
        assert_eq!(installed_version(&state, &app), Some(json!("0.0.9")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn executable_placement_is_idempotent_and_replaces_by_rename() {
        let root = std::env::temp_dir().join(format!("scriptura-app-{}", uuid::Uuid::new_v4()));
        let target = root.join("bin").join("scriptura.bin");
        assert_eq!(
            place_executable(&target, b"one").unwrap(),
            Placement::Created
        );
        assert_eq!(
            place_executable(&target, b"one").unwrap(),
            Placement::Unchanged
        );
        let held = fs::File::open(&target).unwrap();
        assert_eq!(
            place_executable(&target, b"two").unwrap(),
            Placement::Replaced
        );
        assert_eq!(fs::read(&target).unwrap(), b"two");
        drop(held);
        cleanup_retired(&root.join("bin"));
        let names: Vec<_> = fs::read_dir(root.join("bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["scriptura.bin".to_string()]);
        let _ = fs::remove_dir_all(root);
    }
}
