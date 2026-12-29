//! 取得した更新パッケージの署名者の検証（取得時と、適用の直前に行う。Linux の検査は適用の直前だけ）。
//!
//! R2 からの HTTPS と Velopack のフィードのハッシュは、配信元の改ざんと転送の破損を防ぐが、
//! 「配信元に誰かが別のビルドを置いた」場合は防げない。そこで Windows では、適用前に
//! パッケージ内の `scriptura.exe` を取り出し、Authenticode の署名が有効で、署名者の CN が
//! 期待どおり（本人の Certum 証明書）であることを確かめる。満たさなければ適用しない。
//!
//! 検査の対象は、主実行ファイルだけでなく、パッケージ内の全ての PE（.exe・.dll）とする。
//! 後で実行される Update.exe（パッケージ内では `Squirrel.exe`）を差し替えられると、主実行ファイルの
//! 署名だけでは防げないため。Squirrel.exe と主実行ファイルは、ちょうど1つずつあることも確かめる。
//!
//! 検査の読み手（zip 9）と、展開の読み手（velopack の zip 8）は、同じ nupkg の項目名や中身を違って読むことがある
//! （名前を上書きする拡張フィールドなど）。そこで項目名の一覧（件数・順序・内容）と展開後の合計サイズが一致する
//! ことを確かめ、中身は velopack の読み手で取り出して調べる。
//!
//! 限界（意図して範囲を絞っている）:
//! - 検査から適用までの間に利用者権限で nupkg を差し替えられる競合は防げない（同じ権限なら導入先の
//!   実行ファイルそのものも書き換えられるため、この検査の脅威モデルの外）。
//! - 失効確認（OCSP/CRL）は行わない（ログオン時にネットワークが無くても適用できるようにするため）。
//!
//! # Linux（AppImage）の信頼モデル（本人の判断、2026-11-15）
//! AppImage にはコード署名の標準が無いため、Linux は「R2 からの HTTPS」と「Velopack のフィードのハッシュ照合」
//! で信頼する。Velopack は取得時に、nupkg の SHA-256（無ければ SHA-1）をフィード `releases.linux-*.json` の値と
//! 照合してから確定する（velopack crate 1.2.161 `UpdateManager::download_updates` / `verify_package_checksum`）。
//! ここでは、それに加えて署名の検証はしない。代わりに、適用の直前に次の「置き場の健全性」だけを確かめる。
//! - Velopack の Linux の取得先は `/var/tmp/velopack/<packId>/packages` に固定されている（HOME に従わない。
//!   crate の locator）。`/var/tmp` は他の利用者も書けるため、別の利用者が先にこのフォルダーを作っておくと、
//!   ハッシュ照合の後で nupkg を差し替えられる（`get_update_pending_restart` は置き場の nupkg を版だけで選び、
//!   適用時にハッシュを照合し直さない）。そこで、nupkg と packages フォルダーと `<packId>` フォルダーが
//!   いずれも自分の所有で、他人（other）が書けず、グループが書ける場合はそのグループが自分の主グループである
//!   こと（Ubuntu の既定 umask 002 の利用者別グループを許すため）、nupkg がリンクでない通常ファイルであることを
//!   要求する。満たさなければ適用しない（untrusted）。
//! - nupkg の中身は、vpk 1.2.161 の Linux 版の形（`lib/app/` 直下に AppImage がちょうど1つ）であることと、
//!   曖昧な名前（`\`・`:`・`..`・絶対パス）が無いことを確かめる。
//!
//! 限界: R2 の配信元に別のビルドを置かれた場合（フィードごと差し替えられた場合）は防げない。将来、独自の署名
//! （例: ed25519 の公開鍵をアプリに埋め込み、nupkg の署名を配信物に添える）を足す余地があるが、今は実装しない。
//! 検査から適用までの間の差し替え（TOCTOU）も、同じ利用者の権限なら AppImage そのものを書き換えられるため
//! 範囲外とする。
//!
//! macOS では、UpdateMac が導入先へ展開するのと同じ関数（velopack の `extract_lib_contents_to_path`）で
//! nupkg を私的な一時フォルダーへ展開し、その .app を `codesign --verify --deep --strict` と、
//! 「Apple が発行した Developer ID Application 証明書で、チーム ID が本人のもの」という要件（-R）で検証する。
//! `--deep` で、バンドル内の全ての Mach-O（主実行ファイルと UpdateMac）の署名と、封印された全ファイルの
//! ハッシュを確かめる（封印外のファイルの追加も `--strict` で拒否される）。
//! 続けて公証を `spctl --assess --type execute` で確かめる（`source=Notarized Developer ID` であること）。
//! vpk は .app を公証してチケットを貼ってから nupkg を作るため、チケットは nupkg の中にある（実機で確認）。
//! そのため、ログイン時にネットワークが無くても判定できる見込み（オフラインでの判定は未検証）。
//! 失効確認は Windows と同じく行わない。
use anyhow::{Result, bail};
use std::path::Path;

/// 期待する署名者の CN（本人の共通のコード署名証明書。thumbprint は年次更新で変わるため CN で照合する）。
#[cfg_attr(not(windows), allow(dead_code))]
pub const EXPECTED_SIGNER_COMMON_NAME: &str = "Open Source Developer Yuichiro Shinozaki";
/// パッケージ内の主実行ファイルのパス（Velopack の nupkg は `lib/app/` 配下に導入物を持つ）。
const MAIN_EXE_ENTRY: &str = "lib/app/scriptura.exe";
/// Velopack の Update.exe の、パッケージ内での名前。
const UPDATER_ENTRY: &str = "lib/app/Squirrel.exe";
/// 期待する Apple Developer のチーム ID（Developer ID Application 証明書の OU）。公開情報で秘密ではない。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const EXPECTED_TEAM_ID: &str = "SL228Y8UUR";
/// macOS のパッケージ内の主実行ファイル（nupkg の `lib/app/` が .app の中身そのもの）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAC_MAIN_EXE_ENTRY: &str = "lib/app/Contents/MacOS/scriptura";
/// macOS の更新器（UpdateMac）の、パッケージ内での名前。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAC_UPDATER_ENTRY: &str = "lib/app/Contents/MacOS/UpdateMac";

/// 署名の検証を省いてよいか。テスト用の feature を付けたビルドで、環境変数が明示されたときだけ真。
/// 本番ビルドでは常に偽で、この分岐自体がコンパイルされない。
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn unsigned_allowed_for_test() -> bool {
    #[cfg(feature = "update-feed-test")]
    {
        std::env::var_os("SCRIPTURA_UPDATE_ALLOW_UNSIGNED").is_some_and(|value| value == "1")
    }
    #[cfg(not(feature = "update-feed-test"))]
    {
        false
    }
}

/// nupkg の中の主実行ファイルを検証する。通れば Ok、満たさなければ理由つきの Err。`app_id` は導入済みの packId。
pub fn verify_package(package: &Path, app_id: &str) -> Result<()> {
    // テスト用に省けるのは「署名」の検証だけ。Linux には署名が無く、検証は置き場の所有者・権限と
    // パッケージの形（モジュールの説明の信頼モデル）なので、テスト用の環境変数でも省かない。
    // 省くと、他人が書ける置き場を拒否する検査が隔離 E2E（ALLOW_UNSIGNED=1）で一度も働かない。
    #[cfg(not(target_os = "linux"))]
    if unsigned_allowed_for_test() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        windows::verify_package(package, app_id, EXPECTED_SIGNER_COMMON_NAME)
    }
    #[cfg(target_os = "macos")]
    {
        macos::verify_package(package, app_id, EXPECTED_TEAM_ID)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = app_id;
        // 署名は検証しない（モジュールの説明の信頼モデル）。置き場の健全性と中身の形だけを確かめる。
        linux::verify_package(package)
    }
}

/// 名前が、書き出し先で曖昧になるか。区切りの `\`、ドライブの `:`、空の要素（絶対パスと連続する
/// `/`。展開は先頭の `lib/<任意>/` を除くので、残りが絶対パスになる）、末尾が `.` か空白の要素（`.`・`..` と、
/// Windows が末尾を落として別の名前で書くもの）は、正規のパッケージには現れないため、
/// 見つかればパッケージごと拒否する（3 つの OS の検査で共通）。末尾の `/`（フォルダー項目）は許す。
fn ambiguous(name: &str) -> bool {
    name.contains(['\\', ':'])
        || name
            .strip_suffix('/')
            .unwrap_or(name)
            .split('/')
            .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
}

/// 展開で同じ場所へ書かれる名前があるか（後に書いた方が残る）。展開する項目は `lib/<任意>/` を除いた後の
/// パス（リンクは作るリンクのパス）を、展開しない項目は名前そのものを、Unicode の大小同一視（`ſ` と `s` など）で
/// 比べる。
fn case_collision<'a>(mut names: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = std::collections::HashSet::new();
    !names.all(|name| {
        let written = mac_link_path(name).or_else(|| extracted_path(name));
        let key = written.as_deref().unwrap_or(name);
        seen.insert((written.is_some(), caseless::default_case_fold_str(key)))
    })
}

/// 展開が書き出す項目なら、書き出し先の相対パス（velopack crate の `extract_lib_contents_to_path` と同じ
/// `lib/<任意>/` の置き換え）。
fn extracted_path(name: &str) -> Option<String> {
    static PREFIX: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"lib[\\/][^\\/]*[\\/]").ok());
    let prefix = PREFIX.as_ref()?;
    if !prefix.is_match(name) || name.ends_with('/') {
        return None;
    }
    Some(prefix.replace(name, "").into_owned())
}

/// 展開が書き出すのに、`lib/app/` 配下ではないか、除かれる `lib/<任意>/` が名前の途中にもある項目か。
/// 除去は先頭に固定されないため、途中にあると書き出し先の名前が項目名と違ってしまう
/// （`evil.dlib/x/ll` は `evil.dll` になる）。正規のパッケージの展開対象はすべて `lib/app/` 配下にある。
fn misplaced(name: &str) -> bool {
    extracted_path(name).is_some()
        && !name
            .strip_prefix("lib/app/")
            .is_some_and(|rest| extracted_path(rest).is_none())
}

/// macOS の展開がリンクとして復元する項目なら、バンドル内に作るリンクのパス（velopack crate の
/// `extract_lib_contents_to_path` と同じ判定。`.__symlink$` の先頭の `.` は任意の 1 文字）。
fn mac_link_path(name: &str) -> Option<String> {
    let relative = extracted_path(name)?;
    let suffix = regex::Regex::new(".__symlink$").ok()?;
    suffix
        .is_match(&relative)
        .then(|| suffix.replace(&relative, "").into_owned())
}

/// リンク（バンドル内のパスと、リンク先）がバンドルの外へ出ないことを確かめる。展開はリンク先を検査せずに
/// 復元するため、絶対パス・バンドルの外へ出るリンク先・別のリンクを親にするリンクを拒否する。リンク先の
/// `..` が別のリンクから戻る形も、見かけより外へ出られるので拒否する。大小を区別しないファイルシステムと
/// Unicode の正規化による取り違えを避けるため、ASCII 以外も拒否する（公開中の macOS 版のリンクは
/// `Contents/MacOS/sq.version` → `../Resources/sq.version` の1つ）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn check_mac_links(links: &[(String, String)]) -> Result<()> {
    let paths: std::collections::HashSet<String> = links
        .iter()
        .map(|(link, _)| link.trim_end_matches('/').to_ascii_lowercase())
        .collect();
    let is_link = |parts: &[String]| paths.contains(&parts.join("/"));
    for (link, target) in links {
        let link = link.trim_end_matches('/').to_ascii_lowercase();
        let target = target.trim_end_matches('/').to_ascii_lowercase();
        let mut resolved: Vec<String> = Vec::new();
        for part in link.split('/') {
            if !resolved.is_empty() && is_link(&resolved) {
                bail!("A link in the update package is placed under another link.");
            }
            resolved.push(part.to_string());
        }
        resolved.pop();
        if !link.is_ascii()
            || !target.is_ascii()
            || target.is_empty()
            || target.starts_with('/')
            || target.contains('\0')
        {
            bail!("The update package has a link that is not allowed.");
        }
        for part in target.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    // 途中のどこかがリンクなら、`..` はリンク先から戻るので見かけより外へ出られる。
                    if (1..=resolved.len()).any(|end| is_link(&resolved[..end]))
                        || resolved.pop().is_none()
                    {
                        bail!("A link in the update package points outside the application.");
                    }
                }
                part => resolved.push(part.to_string()),
            }
        }
    }
    Ok(())
}

/// 開いた nupkg（velopack の読み手）と、その全エントリの（名前, 展開後のサイズ）。
type PackageListing = (velopack::bundle::BundleZip<'static>, Vec<(String, u64)>);

/// nupkg（zip）を開き、全エントリの名前とサイズ（展開前に読める値）を返す。
/// 検査の読み手と velopack の読み手で、名前の件数・順序・内容か合計サイズが違えば拒否する。
/// 開けなければ、どの OS でも同じ文言のエラーにする。
pub(super) fn open_package(package: &Path) -> Result<PackageListing> {
    let unreadable = || anyhow::anyhow!("The update package is not a readable archive.");
    let mut archive =
        zip::ZipArchive::new(std::fs::File::open(package)?).map_err(|_| unreadable())?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|_| unreadable())?;
        entries.push((
            entry.name().map_err(|_| unreadable())?.into_owned(),
            entry.size(),
        ));
    }
    let bundle = velopack::bundle::load_bundle_from_file(package).map_err(|_| unreadable())?;
    let names = bundle.get_file_names().map_err(|_| unreadable())?;
    let total = entries
        .iter()
        .fold(0u64, |total, (_, size)| total.saturating_add(*size));
    if !names.iter().eq(entries.iter().map(|(name, _)| name)) || bundle.calculate_size().1 != total
    {
        bail!("The update package reads differently between the check and the installation.");
    }
    Ok((bundle, entries))
}

/// 梱包物を読む検査を包む。velopack の読み手は想定外の名前（`lib/app/NUL` など）で panic することがあるので、
/// どこで panic しても拒否（Err）にし、呼び出し元の後片付けと失敗の記録へ進ませる。
fn contained(check: impl FnOnce() -> Result<()>) -> Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "The update package could not be read for verification."
        ))
    })
}

/// 検査のために取り出す先の、自分だけの一時フォルダーを作って検査し（[`contained`]）、中身ごと必ず消す。
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn in_private_folder(check: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let work =
        std::env::temp_dir().join(format!("scriptura-update-verify-{}", uuid::Uuid::new_v4()));
    #[cfg_attr(windows, allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&work)?;
    let result = contained(|| check(&work));
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// 項目の中身を、velopack の読み手で `to` へ取り出す。宣言サイズが上限を超えるもの、空のもの、宣言より多く
/// 展開されるもの（zip 爆弾で一時領域を使い切られないため）は拒否する。
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn extract_entry(
    bundle: &velopack::bundle::BundleZip<'_>,
    index: usize,
    declared: u64,
    limit: u64,
    to: &Path,
) -> Result<()> {
    if declared == 0 || declared > limit {
        bail!("A file in the update package is empty or too large.");
    }
    // velopack の展開は進み具合を通知するだけで打ち切れないので、宣言を超えた時点で巻き戻す
    // （`resume_unwind` は panic のメッセージを出さない）。
    let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bundle.extract_zip_idx_to_path_with_progress(index, to, |percent| {
            if percent > 100 {
                std::panic::resume_unwind(Box::new(()));
            }
        })
    }));
    if !matches!(extracted, Ok(Ok(()))) || std::fs::metadata(to)?.len() != declared {
        bail!("A file in the update package could not be extracted for verification.");
    }
    Ok(())
}

/// manifest（nuspec と、展開後に `sq.version` になる項目）の大きさの上限。正規品は 1 KB 未満。
const MAX_MANIFEST: u64 = 64 * 1024;

/// 署名の無い manifest が、起動・登録・追加の導入・導入先の外への書き込みを正規の形から変えないことを確かめる。
/// velopack が読むのは最初の `*.nuspec` と、Windows では展開後の `sq.version`（`lib/<任意>/sq.version` は
/// nuspec の写しを上書きする）なので、そのすべてを同じ読み方（`read_manifest_from_string`）で調べる。
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn check_manifests(
    bundle: &velopack::bundle::BundleZip<'_>,
    entries: &[(String, u64)],
    app_id: &str,
    windows: bool,
    work: &Path,
) -> Result<()> {
    let Some(nuspec) = entries
        .iter()
        .position(|(name, _)| name.ends_with(".nuspec"))
    else {
        bail!("The update package has no manifest.");
    };
    let installed = entries.iter().enumerate().filter(|(_, (name, _))| {
        windows
            && extracted_path(name)
                .is_some_and(|path| caseless::default_caseless_match_str(&path, "sq.version"))
    });
    for index in std::iter::once(nuspec).chain(installed.map(|(index, _)| index)) {
        // 項目ごとに別の名前にする。消せなくても（他のソフトが開いている間など）次の項目に影響せず、
        // 作業フォルダーごと最後に消える。
        let file = work.join(format!("{index}.manifest"));
        extract_entry(bundle, index, entries[index].1, MAX_MANIFEST, &file)?;
        let text = std::fs::read_to_string(&file);
        let _ = std::fs::remove_file(&file);
        let manifest = velopack::bundle::read_manifest_from_string(&text?)
            .map_err(|_| anyhow::anyhow!("The manifest of the update package is not readable."))?;
        let main_exe = if windows {
            "scriptura.exe"
        } else {
            "scriptura"
        };
        // Windows の `Update.exe` は mainExe を起動・登録し、runtimeDependencies を導入し、title と authors を
        // ショートカットのパスに、shortcutLocations と shortcutAumid をその作成に使う（`title` は省くと id）。
        let allowed = manifest.id == app_id
            && manifest.main_exe == main_exe
            && (!windows
                || (manifest.runtime_dependencies.is_empty()
                    && (manifest.title == "Scriptura" || manifest.title == app_id)
                    && matches!(manifest.authors.as_str(), "" | "Kagayoi")
                    && matches!(
                        manifest.shortcut_locations.as_str(),
                        "" | "None" | "StartMenuRoot"
                    )
                    && (manifest.shortcut_aumid.is_empty()
                        || manifest.shortcut_aumid == format!("velopack.{app_id}"))));
        if !allowed {
            bail!("The manifest of the update package has a value that is not allowed.");
        }
    }
    Ok(())
}

/// 全体展開（macOS の検査の `extract_lib_contents_to_path` と、Windows の `Update.exe` の適用）は宣言を超える
/// 項目を打ち切れないので、その前に、書き出す項目を 1 つずつ使い捨てへ取り出して宣言どおりか確かめる（リンクは
/// 別に確かめる）。宣言の合計も `limit` までにする。大きさ 0 の項目は進み具合が通知されず打ち切れないため、
/// 圧縮後の大きさが空の内容に見合うものだけを取り出す。
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn check_extraction(
    bundle: &velopack::bundle::BundleZip<'_>,
    package: &Path,
    entries: &[(String, u64)],
    limit: u64,
    work: &Path,
) -> Result<()> {
    let total = entries
        .iter()
        .fold(0u64, |total, (_, size)| total.saturating_add(*size));
    if total > limit {
        bail!("The update package is too large.");
    }
    let mut archive = zip::ZipArchive::new(std::fs::File::open(package)?)?;
    for (index, (name, size)) in entries.iter().enumerate() {
        if extracted_path(name).is_none() || mac_link_path(name).is_some() {
            continue;
        }
        let file = work.join(format!("{index}.entry"));
        if *size == 0 {
            if archive.by_index_raw(index)?.compressed_size() > 8 {
                bail!("A file in the update package could not be extracted for verification.");
            }
            bundle.extract_zip_idx_to_path(index, &file).map_err(|_| {
                anyhow::anyhow!(
                    "A file in the update package could not be extracted for verification."
                )
            })?;
            if std::fs::metadata(&file)?.len() != 0 {
                bail!("A file in the update package could not be extracted for verification.");
            }
        } else {
            extract_entry(bundle, index, *size, limit, &file)?;
        }
        let _ = std::fs::remove_file(&file);
    }
    Ok(())
}

/// Linux の nupkg の名前を確かめる。曖昧な名前はパッケージごと拒否し、AppImage が全体でちょうど1つで、それが
/// `lib/app/` 直下にあることを要求する（UpdateNix は場所を問わず最初の `.AppImage` を取り出す）（vpk 1.2.161 の Linux の nupkg の形。UpdateNix はこれを取り出して置き換える）。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_package_names(names: &[String]) -> Result<()> {
    let (mut appimages, mut direct) = (0, 0);
    for name in names {
        if ambiguous(name) {
            bail!("The update package has an entry name that is not allowed.");
        }
        if name.to_ascii_lowercase().ends_with(".appimage") {
            appimages += 1;
            direct += usize::from(
                name.strip_prefix("lib/app/")
                    .is_some_and(|file| !file.contains('/')),
            );
        }
    }
    if appimages != 1 || direct != 1 {
        bail!("The update package must contain exactly one AppImage.");
    }
    Ok(())
}

/// 置き場の所有者・権限が安全か（自分の所有で、other が書けず、group が書けるならそのグループが自分の主グループ）。
/// 純関数にして、どの OS の単体テストでも確かめる。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn owned_and_private(owner: u32, group: u32, mode: u32, uid: u32, gid: u32) -> bool {
    owner == uid && mode & 0o002 == 0 && (mode & 0o020 == 0 || group == gid)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    unsafe extern "C" {
        fn getuid() -> u32;
        fn getgid() -> u32;
    }

    pub fn verify_package(package: &Path) -> Result<()> {
        // SAFETY: getuid / getgid は引数を取らず、失敗しない。
        let (uid, gid) = unsafe { (getuid(), getgid()) };
        let file = std::fs::symlink_metadata(package)?;
        if !file.file_type().is_file() {
            bail!("The pending update package is not a regular file.");
        }
        let mut checked = vec![(package.to_path_buf(), file)];
        // packages フォルダーと、その親（`<packId>` フォルダー）。`/var/tmp/velopack` 自体は最初に使った
        // 利用者のものなので確かめない（`<packId>` を差し替えられても、ここで所有者の違いとして気づく）。
        for directory in package.ancestors().skip(1).take(2) {
            checked.push((
                directory.to_path_buf(),
                std::fs::symlink_metadata(directory)?,
            ));
        }
        for (path, meta) in &checked {
            if !owned_and_private(meta.uid(), meta.gid(), meta.mode(), uid, gid) {
                bail!(
                    "The update package location is not private to this user: {}",
                    path.display()
                );
            }
        }
        contained(|| {
            let (_, entries) = open_package(package)?;
            let names: Vec<String> = entries.into_iter().map(|(name, _)| name).collect();
            linux_package_names(&names)
        })
    }
}

/// macOS の nupkg の名前を確かめる。区切りの `\`、ドライブの `:`、`..`、絶対パスを含む名前はパッケージごと
/// 拒否し、主実行ファイルと UpdateMac が大小を無視してちょうど1つずつあることを要求する。
/// 戻り値は展開後の合計サイズ（zip 爆弾の検出に使う）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_package_names(entries: &[(String, u64)]) -> Result<u64> {
    let (mut main, mut updater, mut total) = (0, 0, 0u64);
    for (name, size) in entries {
        // ASCII 以外は、macOS の大小同一視と正規化で別の項目に重なり得る（正規品はすべて ASCII）。
        if ambiguous(name) || !name.is_ascii() || misplaced(name) {
            bail!("The update package has an entry name that is not allowed.");
        }
        main += usize::from(name.eq_ignore_ascii_case(MAC_MAIN_EXE_ENTRY));
        updater += usize::from(name.eq_ignore_ascii_case(MAC_UPDATER_ENTRY));
        total = total.saturating_add(*size);
    }
    if main != 1 || updater != 1 {
        bail!("The update package must contain exactly one main executable and one updater.");
    }
    if case_collision(entries.iter().map(|(name, _)| name.as_str())) {
        bail!("The update package has duplicate entry names.");
    }
    Ok(total)
}

/// codesign に渡す要件。Apple のルートに連なり（anchor apple generic）、中間が Developer ID の CA
/// （1.2.840.113635.100.6.2.6）、葉が Developer ID Application（1.2.840.113635.100.6.1.13）で、
/// 葉の OU（チーム ID）が期待どおりであること。自己署名の証明書に同じ OU を書いても通らない。
/// codesign には `-R=<要件>` の1引数で渡す（getopt が `=<要件>` を値として受け取り、先頭の `=` が
/// 「ファイルではなく要件の文字列」の印になる。要件の側にも `=` を付けると構文エラーになる。実機で確認）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn developer_id_requirement(team_id: &str) -> String {
    format!(
        "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team_id}\""
    )
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{path::PathBuf, process::Command};

    /// 展開後の合計サイズの上限（Scriptura の .app は数十 MB。これを大きく超えるものは異常として拒否する）。
    const MAX_EXTRACTED: u64 = 1024 * 1024 * 1024;
    /// リンク先の文字列の上限（macOS の PATH_MAX を超える長さは扱わない）。
    const MAX_LINK_TARGET: u64 = 4096;

    pub fn verify_package(package: &Path, app_id: &str, team_id: &str) -> Result<()> {
        in_private_folder(|work| {
            // 名前とサイズを先に確かめる（展開前に、曖昧な名前と巨大な展開を拒否する）。
            let (bundle, entries) = open_package(package)?;
            if mac_package_names(&entries)? > MAX_EXTRACTED {
                bail!("The update package is too large.");
            }
            check_manifests(&bundle, &entries, app_id, false, work)?;
            check_extraction(&bundle, package, &entries, MAX_EXTRACTED, work)?;
            verify_in(&bundle, &entries, work, team_id)
        })
    }

    fn verify_in(
        bundle: &velopack::bundle::BundleZip<'_>,
        entries: &[(String, u64)],
        work: &Path,
        team_id: &str,
    ) -> Result<()> {
        // リンクは codesign より前に復元されるので、展開の前に行き先を確かめる。
        let mut links = Vec::new();
        for (index, (name, size)) in entries.iter().enumerate() {
            let Some(link) = mac_link_path(name) else {
                continue;
            };
            let file = work.join(format!("{index}.link"));
            extract_entry(bundle, index, *size, MAX_LINK_TARGET, &file)?;
            links.push((link, std::fs::read_to_string(&file)?));
            let _ = std::fs::remove_file(&file);
        }
        check_mac_links(&links)?;
        // .app としての名前で展開する（codesign はバンドルとして扱う）。展開は UpdateMac と同じ関数で行い、
        // 実際に導入先へ入れ替わる中身（.__symlink の復元や実行権限の付与を含む）を検証する。
        let app: PathBuf = work.join("Scriptura.app");
        bundle
            .extract_lib_contents_to_path(&app, |_| {})
            .map_err(|_| {
                anyhow::anyhow!("The update package could not be extracted for verification.")
            })?;
        verify_app(&app, team_id)
    }

    /// .app の署名が、バンドル全体で有効かつ期待の Developer ID のものであることを確かめる。
    pub fn verify_app(app: &Path, team_id: &str) -> Result<()> {
        let status = Command::new("/usr/bin/codesign")
            .arg("--verify")
            .arg("--deep")
            .arg("--strict")
            .arg(format!("-R={}", developer_id_requirement(team_id)))
            .arg(app)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| anyhow::anyhow!("codesign could not be started."))?;
        if !status.success() {
            bail!("The update package is not signed by the expected Developer ID.");
        }
        if !notarized(app) {
            bail!("The update package is not notarized.");
        }
        Ok(())
    }

    /// 公証の確認。vpk は .app を公証してチケットを .app に貼ってから nupkg を作るため（実機で確認）、
    /// 展開した .app には `Contents/CodeResources` としてチケットがあり、`spctl` はそれで判定できる
    /// （ネットワーク無しでの判定は見込みで、未検証）。
    /// 利用者が Gatekeeper の判定自体を切っている（`spctl --status` が disabled）場合は、この確認を省く
    /// （利用者が公証の保証を自ら外しているため。Developer ID の署名の確認は常に行う）。
    fn notarized(app: &Path) -> bool {
        let assessed = Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute", "-vv"])
            .arg(app)
            .stdin(std::process::Stdio::null())
            .output();
        if let Ok(output) = assessed {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if output.status.success() && text.contains("source=Notarized Developer ID") {
                return true;
            }
        }
        Command::new("/usr/sbin/spctl")
            .arg("--status")
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout).contains("assessments disabled")
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// 未署名・ad-hoc 署名のバンドルは拒否される。
        #[test]
        fn unsigned_and_ad_hoc_bundles_are_rejected() {
            let base = super::super::test_zip::TempDir::new("trust-app");
            let app = base.0.join("Test.app");
            let bin = app.join("Contents/MacOS");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                    "<plist version=\"1.0\"><dict>",
                    "<key>CFBundleExecutable</key><string>tool</string>",
                    "<key>CFBundleIdentifier</key><string>com.example.scriptura-test</string>",
                    "</dict></plist>\n"
                ),
            )
            .unwrap();
            std::fs::copy("/bin/sleep", bin.join("tool")).unwrap();
            assert!(verify_app(&app, EXPECTED_TEAM_ID).is_err());
            let signed = Command::new("/usr/bin/codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(&app)
                .output()
                .unwrap();
            assert!(signed.status.success());
            // ad-hoc 署名は署名としては有効だが、Developer ID の要件を満たさない。
            assert!(
                Command::new("/usr/bin/codesign")
                    .args(["--verify", "--deep", "--strict"])
                    .arg(&app)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(verify_app(&app, EXPECTED_TEAM_ID).is_err());
        }

        /// 署名・公証済みの .app がある環境でだけ、要件の照合を確かめる。
        /// `SCRIPTURA_TEST_SIGNED_APP` を指定したときだけ走る（期待のチーム ID で通り、別の ID で拒否される）。
        #[test]
        fn signed_app_probe() {
            let Some(app) = std::env::var_os("SCRIPTURA_TEST_SIGNED_APP") else {
                return;
            };
            let app = PathBuf::from(app);
            verify_app(&app, EXPECTED_TEAM_ID).unwrap();
            assert!(verify_app(&app, "AAAAAAAAAA").is_err());
            // 署名は正しいが公証されていない .app（`SCRIPTURA_TEST_UNNOTARIZED_APP`）は拒否される。
            if let Some(unnotarized) = std::env::var_os("SCRIPTURA_TEST_UNNOTARIZED_APP") {
                assert!(verify_app(&PathBuf::from(unnotarized), EXPECTED_TEAM_ID).is_err());
            }
        }
    }
}

/// nupkg（zip）の中の名前が、書き出し先で曖昧にならないかを確かめ、全体の展開では書き出されない PE
/// （Update.exe にする `Squirrel.exe` と、適用時に別に取り出される `*_ExecutionStub.exe`）の位置を返す。
/// 区切りの `\`、ドライブの `:`、`..`、絶対パスを含む名前は、正規のパッケージには現れないためパッケージごと
/// 拒否する。主実行ファイルと Update.exe は、大小を無視してちょうど1つずつあること。展開がリンクとして
/// 復元する項目、展開で同じ場所へ書かれる名前、`lib/app/` 以外へ展開する名前（`misplaced`）、8.3 の別名に
/// なり得る `~` を含む名前も拒否する。
#[cfg_attr(not(windows), allow(dead_code))]
fn package_unextracted_entries(names: &[String]) -> Result<Vec<usize>> {
    let (mut main, mut updater, mut squirrels) = (0, 0, 0);
    let mut entries = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if ambiguous(name) || name.contains('~') || mac_link_path(name).is_some() || misplaced(name)
        {
            bail!("The update package has an entry name that is not allowed.");
        }
        // Velopack は名前が `Squirrel.exe` で終わる最初の項目を Update.exe にする。
        squirrels += usize::from(name.to_ascii_lowercase().ends_with("squirrel.exe"));
        main += usize::from(name.eq_ignore_ascii_case(MAIN_EXE_ENTRY));
        let is_updater = name.eq_ignore_ascii_case(UPDATER_ENTRY);
        updater += usize::from(is_updater);
        // スタブは `lib/` の外にあっても、名前の末尾が一致すれば導入先へ書かれる。
        if is_updater || name.ends_with("_ExecutionStub.exe") {
            entries.push(index);
        }
    }
    if main != 1 || updater != 1 || squirrels != 1 {
        bail!("The update package must contain exactly one main executable and one updater.");
    }
    if case_collision(names.iter().map(String::as_str)) {
        bail!("The update package has duplicate entry names.");
    }
    Ok(entries)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::c_void,
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Security::{
            Cryptography::{
                CERT_CONTEXT, CERT_FIND_SUBJECT_CERT, CERT_INFO, CERT_NAME_ATTR_TYPE,
                CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_BINARY,
                CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_CERT_INFO_PARAM, CertCloseStore,
                CertFindCertificateInStore, CertFreeCertificateContext, CertGetNameStringW,
                CryptMsgClose, CryptMsgGetParam, CryptQueryObject, PKCS_7_ASN_ENCODING,
                X509_ASN_ENCODING, szOID_COMMON_NAME,
            },
            WinTrust::{
                WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
                WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
                WTD_UI_NONE, WinVerifyTrust,
            },
        },
    };

    pub fn verify_package(package: &Path, app_id: &str, expected_common_name: &str) -> Result<()> {
        verify_contents(package, app_id, &|file| {
            verify_file(file, expected_common_name)
        })
    }

    /// `verify_package` の本体。署名の確認（`verify`）を引数にして、署名済みの梱包物が無くても
    /// どのファイルを調べるかを確かめられるようにする。
    pub(super) fn verify_contents(
        package: &Path,
        app_id: &str,
        verify: &dyn Fn(&Path) -> Result<()>,
    ) -> Result<()> {
        in_private_folder(|work| {
            let (bundle, listing) = open_package(package)?;
            let (names, sizes): (Vec<String>, Vec<u64>) = listing.iter().cloned().unzip();
            let unextracted = package_unextracted_entries(&names)?;
            check_manifests(&bundle, &listing, app_id, true, work)?;
            // 適用する Update.exe は全項目を展開するので、署名の無い項目も宣言どおりの大きさか確かめる。
            check_extraction(&bundle, package, &listing, 1024 * 1024 * 1024, work)?;
            // Update.exe の適用と同じ関数で展開し、項目名からの推測ではなく書き出された結果を調べる。
            let app = work.join("app");
            bundle
                .extract_lib_contents_to_path(&app, |_| {})
                .map_err(|_| {
                    anyhow::anyhow!("The update package could not be extracted for verification.")
                })?;
            verify_tree(&app, verify)?;
            unextracted.into_iter().try_for_each(|index| {
                let file = work.join(format!("{index}.bin"));
                extract_entry(&bundle, index, sizes[index], 512 * 1024 * 1024, &file)?;
                verify(&file)
            })
        })
    }

    /// Windows が PE として読み込み得る拡張子。中身が `MZ` で始まらなくても署名を要求する。
    const PE_EXTENSIONS: [&str; 16] = [
        "exe", "dll", "sys", "ocx", "cpl", "scr", "com", "drv", "efi", "mui", "node", "pyd", "ax",
        "acm", "tsp", "winmd",
    ];

    /// 展開した中の、PE になり得る全ファイル（上の拡張子か、中身が `MZ` で始まるもの）の署名を確かめる。
    fn verify_tree(folder: &Path, verify: &dyn Fn(&Path) -> Result<()>) -> Result<()> {
        use std::io::Read;
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            if kind.is_dir() {
                verify_tree(&path, verify)?;
                continue;
            }
            if !kind.is_file() {
                bail!("The update package could not be extracted for verification.");
            }
            let mut head = Vec::new();
            std::fs::File::open(&path)?.take(2).read_to_end(&mut head)?;
            let executable = path.extension().is_some_and(|extension| {
                PE_EXTENSIONS
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            });
            if executable || head == b"MZ" {
                verify(&path)?;
            }
        }
        Ok(())
    }

    /// ファイルの Authenticode 署名が有効で、署名者の CN が期待と一致することを確かめる。
    pub fn verify_file(path: &Path, expected_common_name: &str) -> Result<()> {
        if !signature_is_valid(path) {
            bail!("An executable in the update package has no valid Authenticode signature.");
        }
        let actual = signer_common_name(path).ok_or_else(|| {
            anyhow::anyhow!("The signer of the update package could not be read.")
        })?;
        if actual != expected_common_name {
            bail!("The update package is signed by an unexpected publisher.");
        }
        Ok(())
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn signature_is_valid(path: &Path) -> bool {
        let path = wide(path);
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: path.as_ptr(),
            hFile: null_mut(),
            pgKnownSubject: null_mut(),
        };
        // SAFETY: ゼロ初期化した構造体に必要な項目を設定してから渡す。state は VERIFY の後に CLOSE で解放する。
        unsafe {
            let mut data: WINTRUST_DATA = std::mem::zeroed();
            data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
            data.dwUIChoice = WTD_UI_NONE;
            data.fdwRevocationChecks = WTD_REVOKE_NONE;
            data.dwUnionChoice = WTD_CHOICE_FILE;
            data.Anonymous.pFile = &mut file;
            data.dwStateAction = WTD_STATEACTION_VERIFY;
            let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
            let status = WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                &mut data as *mut WINTRUST_DATA as *mut c_void,
            );
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                &mut data as *mut WINTRUST_DATA as *mut c_void,
            );
            status == 0
        }
    }

    /// 埋め込み署名の最初の署名者の証明書から、CN を読む（CryptQueryObject の定番の手順）。
    fn signer_common_name(path: &Path) -> Option<String> {
        let path = wide(path);
        let mut store = null_mut();
        let mut message: *mut c_void = null_mut();
        // SAFETY: 出力はいずれも自分の変数。得たハンドル・コンテキストは末尾で必ず解放する。
        unsafe {
            if CryptQueryObject(
                CERT_QUERY_OBJECT_FILE,
                path.as_ptr() as *const c_void,
                CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
                CERT_QUERY_FORMAT_FLAG_BINARY,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut store,
                &mut message,
                null_mut(),
            ) == 0
            {
                return None;
            }
            let name = (|| {
                let mut size = 0u32;
                if CryptMsgGetParam(
                    message,
                    CMSG_SIGNER_CERT_INFO_PARAM,
                    0,
                    null_mut(),
                    &mut size,
                ) == 0
                {
                    return None;
                }
                // CERT_INFO を指すポインタを含むため、8 バイト境界の領域に取る。
                let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
                if CryptMsgGetParam(
                    message,
                    CMSG_SIGNER_CERT_INFO_PARAM,
                    0,
                    buffer.as_mut_ptr() as *mut c_void,
                    &mut size,
                ) == 0
                {
                    return None;
                }
                let info = buffer.as_ptr() as *const CERT_INFO;
                let certificate: *mut CERT_CONTEXT = CertFindCertificateInStore(
                    store,
                    X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
                    0,
                    CERT_FIND_SUBJECT_CERT,
                    info as *const c_void,
                    null(),
                );
                if certificate.is_null() {
                    return None;
                }
                let length = CertGetNameStringW(
                    certificate,
                    CERT_NAME_ATTR_TYPE,
                    0,
                    szOID_COMMON_NAME as *const c_void,
                    null_mut(),
                    0,
                );
                let mut text = vec![0u16; length as usize];
                let written = CertGetNameStringW(
                    certificate,
                    CERT_NAME_ATTR_TYPE,
                    0,
                    szOID_COMMON_NAME as *const c_void,
                    text.as_mut_ptr(),
                    length,
                );
                CertFreeCertificateContext(certificate);
                if written <= 1 {
                    return None;
                }
                Some(String::from_utf16_lossy(&text[..written as usize - 1]))
            })();
            CertCloseStore(store, 0);
            CryptMsgClose(message);
            name
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn unsigned_executable_is_rejected() {
            // このテスト実行ファイル自身は未署名。
            let me = std::env::current_exe().unwrap();
            assert!(verify_file(&me, EXPECTED_SIGNER_COMMON_NAME).is_err());
        }

        /// 署名済みファイルがある環境でだけ、署名者の CN の取得と照合を確かめる。
        /// `SCRIPTURA_TEST_SIGNED_FILE` と `SCRIPTURA_TEST_SIGNED_CN` を両方指定したときだけ走る。
        #[test]
        fn signed_file_probe() {
            let (Some(file), Some(cn)) = (
                std::env::var_os("SCRIPTURA_TEST_SIGNED_FILE"),
                std::env::var("SCRIPTURA_TEST_SIGNED_CN").ok(),
            ) else {
                return;
            };
            let file = std::path::PathBuf::from(file);
            assert_eq!(signer_common_name(&file).as_deref(), Some(cn.as_str()));
            verify_file(&file, &cn).unwrap();
            assert!(verify_file(&file, "Someone Else").is_err());
        }
    }
}

/// テスト用の zip を手で組む（拡張フィールドで名前を上書きする項目は、zip crate の書き手では作れない）。
#[cfg(test)]
pub(super) mod test_zip {
    /// テスト用の一時フォルダー。テストが失敗しても残らないよう、破棄で消す。
    pub(in crate::app_update) struct TempDir(pub(in crate::app_update) std::path::PathBuf);

    impl TempDir {
        pub(in crate::app_update) fn new(kind: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("scriptura-{kind}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte), |crc, _| {
                (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1))
            })
        })
    }

    /// (名前, 中身, Info-ZIP Unicode Path 0x7075 で順に上書きする名前) の列から、無圧縮の zip を作る。
    /// 上書きを2つ以上並べると、2つ目以降の CRC は直前の名前のものにする。
    pub(in crate::app_update) fn build(entries: &[(&str, &str, &[&str])]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, body, unicode) in entries {
            let mut extra = Vec::new();
            let mut previous = *name;
            for &unicode in *unicode {
                extra.extend(0x7075u16.to_le_bytes());
                extra.extend((5 + unicode.len() as u16).to_le_bytes());
                extra.push(1);
                extra.extend(crc32(previous.as_bytes()).to_le_bytes());
                extra.extend(unicode.as_bytes());
                previous = unicode;
            }
            // version needed, flags, method, time, date, crc, 圧縮後, 展開後, 名前長, 拡張長
            let mut common = Vec::new();
            for value in [20u16, 0, 0, 0, 0x21] {
                common.extend(value.to_le_bytes());
            }
            for value in [crc32(body.as_bytes()), body.len() as u32, body.len() as u32] {
                common.extend(value.to_le_bytes());
            }
            common.extend((name.len() as u16).to_le_bytes());
            common.extend((extra.len() as u16).to_le_bytes());

            let offset = out.len() as u32;
            out.extend(b"PK\x03\x04");
            out.extend(&common);
            out.extend(name.as_bytes());
            out.extend(&extra);
            out.extend(body.as_bytes());

            central.extend(b"PK\x01\x02");
            central.extend(20u16.to_le_bytes());
            central.extend(&common);
            central.extend([0u8; 10]);
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
            central.extend(&extra);
        }
        let start = out.len() as u32;
        let size = central.len() as u32;
        out.extend(central);
        out.extend(b"PK\x05\x06");
        out.extend([0u8; 4]);
        for _ in 0..2 {
            out.extend((entries.len() as u16).to_le_bytes());
        }
        out.extend(size.to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0u8; 2]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{test_zip::TempDir, *};

    /// 検査の読み手（zip 9）と展開の読み手（velopack の zip 8）で名前が食い違うパッケージは拒否する。
    #[test]
    fn entry_names_that_differ_between_readers_are_refused() {
        let base = TempDir::new("trust-zip");
        let package = base.0.join("p.nupkg");
        let write = |unicode: &[&str]| {
            let bytes = test_zip::build(&[
                ("lib/app/scriptura.exe", "main", &[]),
                ("lib/app/notes.txt", "payload", unicode),
            ]);
            std::fs::write(&package, bytes).unwrap();
        };
        write(&[]);
        assert!(open_package(&package).is_ok());
        write(&["lib/app/notes.dat", "lib/app/Squirrel.exe"]);
        let velopack = velopack::bundle::load_bundle_from_file(&package)
            .unwrap()
            .get_file_names()
            .unwrap();
        let zip9 = zip::ZipArchive::new(std::fs::File::open(&package).unwrap()).map(|mut zip| {
            (0..zip.len())
                .map(|i| zip.by_index_raw(i).unwrap().name().unwrap().into_owned())
                .collect::<Vec<_>>()
        });
        eprintln!("velopack={velopack:?} zip9={:?}", zip9.as_ref().ok());
        assert_ne!(Some(&velopack), zip9.as_ref().ok());
        assert!(open_package(&package).is_err());
    }

    /// 宣言より多く展開される項目は、途中で打ち切って拒否する。
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn an_entry_that_expands_beyond_its_declared_size_is_refused() {
        let base = TempDir::new("trust-size");
        let package = base.0.join("p.nupkg");
        std::fs::write(&package, test_zip::build(&[("a", "0123456789", &[])])).unwrap();
        let bundle = velopack::bundle::load_bundle_from_file(&package).unwrap();
        let out = base.0.join("out");
        extract_entry(&bundle, 0, 10, 100, &out).unwrap();
        for (declared, limit) in [(0, 100), (10, 9), (9, 100)] {
            assert!(extract_entry(&bundle, 0, declared, limit, &out).is_err());
        }
        // 中央ディレクトリの展開後サイズ（項目の先頭から 24 バイト目）を小さく偽る。
        let mut bytes = test_zip::build(&[("a", "0123456789", &[])]);
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
        std::fs::write(&package, bytes).unwrap();
        let bundle = velopack::bundle::load_bundle_from_file(&package).unwrap();
        assert!(extract_entry(&bundle, 0, 1, 100, &out).is_err());
    }

    /// nuspec と `sq.version` の manifest が、正規の形から外れた梱包物を拒否する。
    #[cfg(windows)]
    #[test]
    fn manifests_with_values_that_are_not_allowed_are_refused() {
        let base = TempDir::new("trust-nuspec");
        let package = base.0.join("p.nupkg");
        let manifest = |extra: &str| {
            format!(
                "<package><metadata><id>ScripturaApp</id><version>1.0.1</version><title>Scriptura</title><authors>Kagayoi</authors><mainExe>scriptura.exe</mainExe><shortcutLocations>StartMenuRoot</shortcutLocations><shortcutAumid>velopack.ScripturaApp</shortcutAumid>{extra}</metadata></package>"
            )
        };
        let check = |nuspec: &str, installed: &str| {
            let bytes = test_zip::build(&[
                ("ScripturaApp.nuspec", nuspec, &[]),
                ("lib/app/sq.version", installed, &[]),
            ]);
            std::fs::write(&package, bytes).unwrap();
            let (bundle, entries) = open_package(&package).unwrap();
            check_manifests(&bundle, &entries, "ScripturaApp", true, &base.0)
        };
        let good = manifest("");
        check(&good, &good).unwrap();
        for extra in [
            "<mainExe>evil.scr</mainExe>",
            "<mainExe>C:\\Windows\\System32\\cmd.exe</mainExe>",
            "<id>..\\x</id>",
            "<runtimeDependencies>net8</runtimeDependencies>",
            "<title>..\\..\\x</title>",
            "<authors>..\\x</authors>",
            "<shortcutLocations>Startup</shortcutLocations>",
            "<shortcutAumid>other</shortcutAumid>",
        ] {
            let bad = manifest(extra);
            assert!(check(&bad, &good).is_err(), "nuspec {extra}");
            assert!(check(&good, &bad).is_err(), "sq.version {extra}");
            assert!(check(&bad, &bad).is_err(), "both {extra}");
        }
    }

    /// 全体展開の前の検査は、大きさ 0 の項目を許し、宣言より多く展開される項目を拒否する。
    #[cfg(windows)]
    #[test]
    fn mac_entries_are_checked_before_the_whole_extraction() {
        let base = TempDir::new("trust-mac");
        let package = base.0.join("p.nupkg");
        let check = |bytes: Vec<u8>| {
            std::fs::write(&package, bytes).unwrap();
            let (bundle, entries) = open_package(&package).unwrap();
            check_extraction(&bundle, &package, &entries, 100, &base.0)
        };
        let build = || {
            test_zip::build(&[
                ("lib/app/empty", "", &[]),
                ("lib/app/data", "0123456789", &[]),
            ])
        };
        check(build()).unwrap();
        // 2 つ目の項目の宣言サイズを 1 と 0 に偽る。
        for declared in [1u32, 0] {
            let mut bytes = build();
            let central = bytes
                .windows(4)
                .enumerate()
                .filter(|(_, w)| *w == b"PK\x01\x02")
                .nth(1)
                .unwrap()
                .0;
            bytes[central + 24..central + 28].copy_from_slice(&declared.to_le_bytes());
            assert!(check(bytes).is_err(), "{declared}");
        }
    }

    /// 検査するのは実際に書き出されるファイル。`lib/<任意>/` の除去で名前が `.dll` になる項目、
    /// 拡張子が違っても中身が PE の項目、`lib/app/` 以外に置く項目を含む梱包物は通さない。
    #[cfg(windows)]
    #[test]
    fn every_written_executable_is_verified() {
        let base = TempDir::new("trust-scan");
        let package = base.0.join("p.nupkg");
        let nuspec = "<package><metadata><id>ScripturaApp</id><version>1.0.1</version><mainExe>scriptura.exe</mainExe></metadata></package>";
        // 署名の確認の代わりに、中身が `unsigned` で終わるファイルを未署名とみなす。
        let check = |extra: &[(&str, &str)]| {
            let mut items: Vec<(&str, &str, &[&str])> = vec![
                ("ScripturaApp.nuspec", nuspec, &[]),
                ("lib/app/scriptura.exe", "MZ main", &[]),
                ("lib/app/Squirrel.exe", "MZ updater", &[]),
                ("lib/app/README.md", "unsigned text", &[]),
            ];
            items.extend(extra.iter().map(|(name, body)| (*name, *body, &[][..])));
            std::fs::write(&package, test_zip::build(&items)).unwrap();
            super::windows::verify_contents(&package, "ScripturaApp", &|file| {
                if std::fs::read(file)?.ends_with(b"unsigned") {
                    bail!("unsigned {}", file.display());
                }
                Ok(())
            })
        };
        check(&[]).unwrap();
        check(&[("lib/app/Scriptura_ExecutionStub.exe", "MZ stub")]).unwrap();
        for bad in [
            ("evil.dlib/x/ll", "payload unsigned"),
            ("lib/app/evil.dlib/x/ll", "payload unsigned"),
            ("lib/app/notes.txt", "MZ unsigned"),
            ("lib/app/a/data", "MZ unsigned"),
            ("lib/app/plugin.SYS", "unsigned"),
            ("lib/app/x_ExecutionStub.exe", "unsigned"),
            ("x/y_ExecutionStub.exe", "unsigned"),
            ("lib/net45/readme.txt", "text"),
            // velopack の展開が panic する名前（予約デバイス名）も、拒否として返る。
            ("lib/app/NUL", "text"),
        ] {
            assert!(check(&[bad]).is_err(), "{bad:?}");
        }
    }

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn main_executable_and_updater_must_appear_exactly_once() {
        let base = [
            "a.nuspec",
            "lib/app/Scriptura.EXE",
            "lib/app/squirrel.exe",
            "lib/app/x.dll",
            "lib/app/README.md",
        ];
        // 全体の展開で書き出されないもの（Update.exe にする項目とスタブ）の位置。
        assert_eq!(package_unextracted_entries(&names(&base)).unwrap(), vec![2]);
        let mut stubbed = base.to_vec();
        stubbed.push("lib/app/Scriptura_ExecutionStub.exe");
        assert_eq!(
            package_unextracted_entries(&names(&stubbed)).unwrap(),
            vec![2, 5]
        );
        let rejected = |items: &[&str]| package_unextracted_entries(&names(items)).is_err();
        assert!(rejected(&["lib/app/x.dll", "lib/app/Squirrel.exe"]));
        assert!(rejected(&["lib/app/scriptura.exe"]));
        // 大小違いの重複、`Squirrel.exe` で終わる別の名前（Velopack は最初の項目を Update.exe にする）、
        // Unicode の大小同一視（`ſ` と `s`）で同じ名前、8.3 の別名になり得る `~` を含む名前、
        // `lib/app/` 以外へ展開する名前と、途中の `lib/<任意>/` が除かれる名前。
        for bad in [
            &["LIB/APP/scriptura.exe"][..],
            &["lib/app/x/MySquirrel.exe"],
            &["lib/app/X.DLL"],
            &["lib/app/s.txt", "lib/app/ſ.txt"],
            &["lib/app/SQ1A2B~1.VER"],
            &["lib/b/other.txt"],
            &["x/lib/y/z"],
            &["evil.dlib/x/ll"],
            &["lib/app/evil.dlib/x/ll"],
        ] {
            let mut items = base.to_vec();
            items.extend_from_slice(bad);
            assert!(rejected(&items), "{bad:?}");
        }
    }

    #[test]
    fn mac_package_requires_one_main_executable_and_updater() {
        let entries = |items: &[&str]| -> Vec<(String, u64)> {
            items.iter().map(|item| (item.to_string(), 10)).collect()
        };
        let base = [
            "ScripturaApp.nuspec",
            "lib/app/Contents/Info.plist",
            "lib/app/Contents/MacOS/scriptura",
            "lib/app/Contents/MacOS/UpdateMac",
            "lib/app/Contents/_CodeSignature/CodeResources",
        ];
        assert_eq!(mac_package_names(&entries(&base)).unwrap(), 50);
        assert!(mac_package_names(&entries(&base[..3])).is_err());
        let mut duplicated = base.to_vec();
        duplicated.push("LIB/APP/Contents/MacOS/Scriptura");
        assert!(mac_package_names(&entries(&duplicated)).is_err());
        // 除いた後の書き出し先の重複（大小違い・リンクと実体）と、ASCII 以外の名前。
        for bad in [
            "lib/b/Contents/MacOS/Scriptura",
            "lib/b/contents/info.plist",
            "lib/app/Contents/Info.plist.__symlink",
            "lib/app/Contents/ſ",
            "lib/app/CONTENTS/info.plist",
            // `lib/app/` 以外へ展開する名前と、途中の `lib/<任意>/` が除かれる名前。
            "lib/net45/x",
            "evil.dlib/x/ll",
            "lib/app/Contents/lib/x/y",
        ] {
            let mut items = base.to_vec();
            items.push(bad);
            assert!(mac_package_names(&entries(&items)).is_err(), "{bad}");
        }
        for bad in ["lib/app/../x", "/abs", "lib\\app\\x", "C:/x"] {
            let mut items = base.to_vec();
            items.push(bad);
            assert!(mac_package_names(&entries(&items)).is_err(), "{bad}");
        }
        let requirement = developer_id_requirement("ABCDE12345");
        assert!(requirement.starts_with("anchor apple generic"));
        assert!(requirement.ends_with("certificate leaf[subject.OU] = \"ABCDE12345\""));
    }

    #[test]
    fn mac_links_must_stay_inside_the_bundle() {
        // 展開と同じ判定。`__symlink` の直前の 1 文字は何でもよい。
        for (name, link) in [
            ("lib/app/Contents/a.__symlink", Some("Contents/a")),
            ("lib/app/Contents/a_-__symlink", Some("Contents/a_")),
            ("lib/app/Contents/a", None),
            ("lib/app/__symlink", None),
            ("other/a.__symlink", None),
        ] {
            assert_eq!(mac_link_path(name).as_deref(), link, "{name}");
        }
        let check = |links: &[(&str, &str)]| {
            let links: Vec<(String, String)> = links
                .iter()
                .map(|(link, target)| (link.to_string(), target.to_string()))
                .collect();
            check_mac_links(&links)
        };
        assert!(check(&[]).is_ok());
        assert!(check(&[("Contents/F/Current", "A/")]).is_ok());
        assert!(
            check(&[
                ("Contents/F/lib", "Current/lib"),
                ("Contents/F/Current", "A")
            ])
            .is_ok()
        );
        assert!(check(&[("Contents/a", "../b")]).is_ok());
        // 公開中の macOS 版にある唯一のリンク。
        assert!(check(&[("Contents/MacOS/sq.version", "../Resources/sq.version")]).is_ok());
        for bad in [
            &[("Contents/a", "/tmp")][..],
            &[("Contents/a", "")],
            &[("Contents/a", "../../x")],
            &[("a", "..")],
            // 別のリンクを親にする。
            &[("Contents/a", "b"), ("CONTENTS/A/c", "x")],
            // 別のリンクから `..` で戻ると、実際には見かけより上へ出る。
            &[("Contents/a", ".."), ("Contents/b", "a/..")],
            &[("Contents/é", "x")],
            // リンクを通り抜けた先から `..` で戻る（直前の要素がリンクでなくても、途中がリンク）。
            &[
                ("Contents/a", "D"),
                ("Contents/D/c", "../.."),
                ("Contents/b", "a/c/.."),
            ],
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn linux_package_requires_one_appimage_and_a_private_location() {
        let base = ["ScripturaApp.nuspec", "[Content_Types].xml", "_rels/.rels"];
        let with = |extra: &[&str]| {
            let mut items = base.to_vec();
            items.extend_from_slice(extra);
            names(&items)
        };
        assert!(linux_package_names(&with(&["lib/app/ScripturaApp.AppImage"])).is_ok());
        assert!(linux_package_names(&with(&[])).is_err());
        assert!(linux_package_names(&with(&["lib/app/A.AppImage", "lib/app/B.appimage"])).is_err());
        // 入れ子の AppImage は数えない。
        assert!(linux_package_names(&with(&["lib/app/x/A.AppImage"])).is_err());
        for bad in ["lib/app/../x", "/abs", "lib\\app\\x", "C:/x"] {
            assert!(
                linux_package_names(&with(&["lib/app/A.AppImage", bad])).is_err(),
                "{bad}"
            );
        }
        // UpdateNix は場所を問わず最初の `.AppImage` を取り出すので、他の場所にもあれば拒否する。
        assert!(linux_package_names(&with(&["x/B.AppImage", "lib/app/A.AppImage"])).is_err());
        // 所有者・権限: 自分の所有で 0755/0644 は可。other が書ける・他人の所有は不可。
        // グループが書ける場合は、そのグループが自分の主グループのときだけ可（umask 002 の利用者別グループ）。
        assert!(owned_and_private(1000, 1000, 0o40755, 1000, 1000));
        assert!(owned_and_private(1000, 1000, 0o100664, 1000, 1000));
        assert!(!owned_and_private(1000, 50, 0o40775, 1000, 1000));
        assert!(!owned_and_private(1000, 1000, 0o41777, 1000, 1000));
        assert!(!owned_and_private(1001, 1000, 0o40755, 1000, 1000));
    }

    #[test]
    fn ambiguous_entry_names_reject_the_whole_package() {
        for bad in [
            "lib/app/..\\x.exe",
            "lib/../scriptura.exe",
            "C:/x.exe",
            "/abs.exe",
            "lib\\app\\scriptura.exe",
            "lib/app//etc/x",
            "lib//x",
            "lib/app/./x",
            "lib/x/.",
            // Windows は末尾の `.` と空白を落として書くので、検査の拡張子と書き出し先が食い違う。
            "lib/app/evil.dll.",
            "lib/app/evil.dll ",
            // 展開はリンクとして復元する（Windows の正規のパッケージには無い）。
            "lib/app/x.dll.__symlink",
        ] {
            assert!(
                package_unextracted_entries(&names(&[
                    "lib/app/scriptura.exe",
                    "lib/app/Squirrel.exe",
                    bad
                ]))
                .is_err(),
                "{bad}"
            );
        }
    }
}
