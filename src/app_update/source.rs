//! 更新元（velopack の [`UpdateSource`]）を包み、取得の前後の検査と通信の時間制限を足す。
//!
//! Velopack は取得したパッケージを確定した直後に、署名を確かめないまま中の `Squirrel.exe` で導入先の
//! `Update.exe` を置き換え（Windows）、Delta があれば `Update.exe` を起動する。フィードの `FileName` も
//! 検査せずに packages へ連結し、HTTP の時間制限は既定で無い。そこで、次をここで行う。
//! - フィードは、Full だけ・単純なファイル名だけを受け付ける（配信は `--delta None`）。
//! - 取得した一時ファイルは、フィードとの照合と署名の検証に通ってから Velopack へ返す（確定させない）。
//! - HTTP はフィードと取得で別の時間制限を持つ。
use std::{fs, path::Path, sync::mpsc::Sender, time::Duration};
use velopack::{
    Error, HttpOptions, VelopackAsset, VelopackAssetFeed,
    bundle::Manifest,
    sources::{HttpSource, UpdateSource},
};

/// フィード（小さな JSON）の取得全体の上限。
pub(super) const FEED_TIMEOUT: Duration = Duration::from_secs(30);
/// パッケージの取得全体の上限。nupkg は数十 MB までで、100 KB/s 程度の低速回線でも終わる長さ。
pub(super) const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// 取得時の検証に通らなかったことを、velopack のエラーの中で見分ける印。
const UNTRUSTED_PREFIX: &str = "untrusted package: ";

/// 取得した一時ファイルの署名の検証。
pub(super) type Verify = fn(&Path) -> anyhow::Result<()>;

/// 本番で使う検証。Linux には署名が無く、置き場の所有者・権限の検査は適用の直前に行う（[`super::trust`]）。
pub(super) fn verify_download(_package: &Path) -> anyhow::Result<()> {
    #[cfg(not(target_os = "linux"))]
    {
        // 導入済みの packId。読めなければ空文字で、manifest の検査に通らない。
        let app_id = super::locate()
            .map(|locator| locator.get_manifest_id())
            .unwrap_or_default();
        super::trust::verify_package(_package, &app_id)?;
    }
    Ok(())
}

/// 取得時の検証で拒否されたエラーなら、その理由。
pub(super) fn untrusted_reason(error: &Error) -> Option<&str> {
    match error {
        Error::Other(message) => message.strip_prefix(UNTRUSTED_PREFIX),
        _ => None,
    }
}

/// packages の直下だけを指すファイル名か（区切り・ドライブ指定・`.`・`..` を含まない）。
pub(super) fn simple_file_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':', '\0'])
}

/// ファイルがフィードの資産と一致するか（velopack の取得時の照合と同じ。Size と、SHA256。空なら SHA1）。
pub(super) fn matches_feed(path: &Path, asset: &VelopackAsset) -> bool {
    if !fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == asset.Size) {
        return false;
    }
    velopack::misc::calculate_sha1_sha256(path).is_ok_and(|(sha1, sha256)| {
        if asset.SHA256.is_empty() {
            sha1.eq_ignore_ascii_case(&asset.SHA1)
        } else {
            sha256.eq_ignore_ascii_case(&asset.SHA256)
        }
    })
}

/// 検査を足した更新元。
pub(super) struct GuardedSource {
    feed: Box<dyn UpdateSource>,
    package: Box<dyn UpdateSource>,
    verify: Verify,
}

impl GuardedSource {
    pub(super) fn new(
        feed: Box<dyn UpdateSource>,
        package: Box<dyn UpdateSource>,
        verify: Verify,
    ) -> Self {
        Self {
            feed,
            package,
            verify,
        }
    }

    /// HTTP の更新元。
    pub(super) fn http(url: &str, feed_timeout: Duration, download_timeout: Duration) -> Self {
        let source = |timeout: Duration| -> Box<dyn UpdateSource> {
            Box::new(HttpSource::new_with_options(
                url,
                HttpOptions {
                    TimeoutMilliseconds: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                    ..Default::default()
                },
            ))
        };
        Self::new(
            source(feed_timeout),
            source(download_timeout),
            verify_download,
        )
    }

    /// ローカルフォルダーの更新元（隔離した E2E 検証用）。
    #[cfg(feature = "update-feed-test")]
    pub(super) fn folder(directory: std::path::PathBuf) -> Self {
        let source = velopack::sources::FileSource::new(directory);
        Self::new(Box::new(source.clone()), Box::new(source), verify_download)
    }
}

impl UpdateSource for GuardedSource {
    fn get_release_feed(
        &self,
        channel: &str,
        app: &Manifest,
        staged_user_id: &str,
    ) -> Result<VelopackAssetFeed, Error> {
        let feed = self.feed.get_release_feed(channel, app, staged_user_id)?;
        for asset in &feed.Assets {
            if !asset.Type.eq_ignore_ascii_case("Full") || !simple_file_name(&asset.FileName) {
                return Err(Error::Other(
                    "the update feed has an entry that is not allowed".into(),
                ));
            }
        }
        Ok(feed)
    }

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        local_file: &Path,
        progress_sender: Option<Sender<i16>>,
    ) -> Result<(), Error> {
        self.package
            .download_release_entry(asset, local_file, progress_sender)?;
        // 転送の破損を署名の不一致と取り違えないよう、先にフィードと照合する。
        let refused = if !matches_feed(local_file, asset) {
            Error::Other("the downloaded package does not match the update feed".into())
        } else if let Err(error) = (self.verify)(local_file) {
            Error::Other(format!("{UNTRUSTED_PREFIX}{error}"))
        } else {
            return Ok(());
        };
        let _ = fs::remove_file(local_file);
        Err(refused)
    }
}
