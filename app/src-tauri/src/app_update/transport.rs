use hanaloom_core::AppError;
use reqwest::{Client, Response, Url};
use semver::Version;
use serde::Deserialize;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tauri_plugin_updater::{Update, UpdaterExt};
use tempfile::TempPath;
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

pub(super) const RELEASES: &str = "https://github.com/xiaoyeuzixi/Hanaloom/releases";
const RELEASE_INDEX: &str =
    "https://api.github.com/repos/xiaoyeuzixi/Hanaloom/releases?per_page=20";
const ASSET_PATH: &str = "/xiaoyeuzixi/Hanaloom/releases/download/";
const PACKAGE_LIMIT: u32 = 256 * 1024 * 1024;
const MANIFEST_LIMIT: u32 = 256 * 1024;
const CDN: [&str; 2] = [
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];

pub(super) struct VerifiedInstaller {
    // 句柄先于临时文件释放。安装前始终持有只读共享句柄，避免已验签内容被改写。
    _read_lock: File,
    path: TempPath,
}

impl VerifiedInstaller {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn preserve(&mut self) {
        self.path.disable_cleanup(true);
    }
}

#[derive(Clone)]
pub(super) struct Channel {
    endpoint: Url,
    fixture: bool,
    client: Client,
}

impl Channel {
    pub fn load(app: &tauri::AppHandle) -> Option<Self> {
        let config = &app.config().plugins.0;
        let public_key = config.get("updater")?.get("pubkey")?.as_str()?;
        if public_key.trim().is_empty() {
            return None;
        }
        let fixture = app
            .config()
            .identifier
            .starts_with("cn.hanaloom.qa.update-");
        let endpoint = if fixture {
            // 升级验收使用独立标识。正式应用始终使用发布仓库的固定地址。
            let url = Url::parse(
                config
                    .get("hanaloomUpdateFixture")?
                    .get("endpoint")?
                    .as_str()?,
            )
            .ok()?;
            if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") || !plain(&url) {
                return None;
            }
            url
        } else {
            Url::parse(RELEASE_INDEX).ok()?
        };
        let mut client = Client::builder()
            .user_agent("Hanaloom")
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::custom(move |redirect| {
                let url = redirect.url();
                if !fixture
                    && redirect.previous().len() < 4
                    && secure(url)
                    && url.host_str().is_some_and(|host| CDN.contains(&host))
                {
                    redirect.follow()
                } else {
                    redirect.stop()
                }
            }));
        if fixture {
            client = client.no_proxy();
        }
        let client = client.build().ok()?;
        Some(Self {
            endpoint,
            fixture,
            client,
        })
    }

    pub async fn check(&self, app: &tauri::AppHandle) -> Result<Option<Update>, AppError> {
        let target = tauri_plugin_updater::target().ok_or_else(platform_error)?;
        let arch = match target.as_str() {
            "windows-x86_64" => "x64",
            "windows-i686" => "x86",
            "windows-aarch64" => "arm64",
            _ => return Err(platform_error()),
        };
        let response = self.get(&self.endpoint, 15, "application/json").await?;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        // GitHub 的 latest 会排除预发布版。所有用户按相同的版本顺序接收已发布的安装包。
        let (contents, published) = if self.fixture {
            (read(response, MANIFEST_LIMIT, |_, _| {}).await?, None)
        } else {
            let index = read(response, 1024 * 1024, |_, _| {}).await?;
            let version = latest_version(&index, arch)?;
            if !version.cmp_precedence(&app.package_info().version).is_gt() {
                return Ok(None);
            }
            let url = Url::parse(&format!("{RELEASES}/download/v{version}/latest.json"))
                .map_err(|_| manifest_error())?;
            let response = self.get(&url, 15, "application/json").await?;
            (
                read(response, MANIFEST_LIMIT, |_, _| {}).await?,
                Some(version),
            )
        };
        let manifest: serde_json::Value =
            serde_json::from_slice(&contents).map_err(|_| manifest_error())?;
        if let Some(version) = published
            && manifest.get("version").and_then(|v| v.as_str()) != Some(&version.to_string())
        {
            return Err(manifest_error());
        }
        if !manifest
            .get("platforms")
            .is_some_and(serde_json::Value::is_object)
        {
            return Err(manifest_error());
        }
        let builder = app
            .updater_builder()
            .target(format!("{target}-nsis"))
            .version_comparator(|current, remote| remote.version.cmp_precedence(&current).is_gt());
        // restore_update 对传入的清单应用同一版本比较，并要求签名绑定所宣布的版本。
        let updater = builder
            .endpoints(vec![
                Url::parse(RELEASE_INDEX).map_err(|_| manifest_error())?,
            ])
            .and_then(|builder| builder.build())
            .map_err(|_| manifest_error())?;
        let update = updater
            .restore_update(manifest)
            .map_err(|error| match error {
                tauri_plugin_updater::Error::TargetNotFound(_)
                | tauri_plugin_updater::Error::TargetsNotFound(_) => platform_error(),
                _ => manifest_error(),
            })?;
        if let Some(update) = &update {
            let url = &update.download_url;
            let origin = if self.fixture {
                url.origin() == self.endpoint.origin()
            } else {
                github_asset(url).is_some_and(|(tag, file)| {
                    tag.strip_prefix('v') == Some(update.version.as_str())
                        && file == installer_name(&update.version, arch)
                })
            };
            if !origin || !plain(url) || !url.path().ends_with("-setup.exe") {
                return Err(AppError::new(
                    "update_source",
                    "安装包地址不属于应用的发布通道。",
                ));
            }
        }
        Ok(update)
    }

    pub async fn download(
        &self,
        update: Update,
        directory: PathBuf,
        id: Uuid,
        progress: impl FnMut(u32, Option<u32>),
    ) -> Result<VerifiedInstaller, AppError> {
        let response = self
            .get(&update.download_url, 300, "application/octet-stream")
            .await?;
        let bytes = read(response, PACKAGE_LIMIT, progress).await?;
        tauri::async_runtime::spawn_blocking(move || {
            std::fs::create_dir_all(&directory).map_err(|_| cache_error())?;
            let mut file = tempfile::Builder::new()
                .prefix(&id.to_string())
                .suffix("-setup.exe")
                .rand_bytes(0)
                .tempfile_in(directory)
                .map_err(|_| cache_error())?;
            file.write_all(&bytes).map_err(|_| cache_error())?;
            file.as_file().sync_all().map_err(|_| cache_error())?;
            let path = file.into_temp_path();
            let mut read_lock = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)
                .map_err(|_| cache_error())?;
            // 校验即将交给 Windows 的文件，读取后继续持有同一个防写句柄。
            let mut bytes = bytes;
            bytes.clear();
            (&mut read_lock)
                .take(u64::from(PACKAGE_LIMIT) + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| cache_error())?;
            if bytes.len() > PACKAGE_LIMIT as usize {
                return Err(cache_error());
            }
            verify(&update, &bytes)?;
            Ok(VerifiedInstaller {
                _read_lock: read_lock,
                path,
            })
        })
        .await
        .map_err(|_| cache_error())?
    }

    async fn get(&self, url: &Url, seconds: u64, accept: &str) -> Result<Response, AppError> {
        let response = self
            .client
            .get(url.clone())
            .header(reqwest::header::ACCEPT, accept)
            .timeout(Duration::from_secs(seconds))
            .send()
            .await
            .map_err(|_| network_error())?;
        let status = response.status();
        match status.as_u16() {
            200..=299 => Ok(response),
            404 => Err(AppError::new(
                "update_unavailable",
                "GitHub 发布资产暂不可访问。",
            )),
            429 => Err(AppError::new(
                "update_rate_limit",
                "GitHub 暂时限制请求，请稍后重试。",
            )),
            403 if response
                .headers()
                .get("x-ratelimit-remaining")
                .is_some_and(|value| value == "0")
                || response
                    .headers()
                    .contains_key(reqwest::header::RETRY_AFTER) =>
            {
                Err(AppError::new(
                    "update_rate_limit",
                    "GitHub 暂时限制请求，请稍后重试。",
                ))
            }
            401 | 403 => Err(AppError::new(
                "update_unavailable",
                "GitHub 发布资产暂不可访问。",
            )),
            _ => Err(AppError::new(
                "update_http",
                &format!("更新请求返回 HTTP {}。", status.as_u16()),
            )),
        }
    }
}

fn installer_name(version: &str, arch: &str) -> String {
    format!("Hanaloom_{version}_{arch}-setup.exe")
}

fn latest_version(bytes: &[u8], arch: &str) -> Result<Version, AppError> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        draft: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        state: String,
    }
    let releases: Vec<Release> = serde_json::from_slice(bytes).map_err(|_| manifest_error())?;
    releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let tag = release.tag_name.strip_prefix('v')?;
            let version = Version::parse(tag).ok()?;
            // 上传过程中清单可能先于安装包可见。只向用户提供可下载的同版安装包。
            let uploaded = |name: &str| {
                release
                    .assets
                    .iter()
                    .any(|asset| asset.name == name && asset.state == "uploaded")
            };
            (uploaded("latest.json") && uploaded(&installer_name(tag, arch))).then_some(version)
        })
        .max_by(Version::cmp_precedence)
        .ok_or_else(|| AppError::new("update_unavailable", "暂时没有可用的更新清单。"))
}

fn plain(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

fn secure(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn github_asset(url: &Url) -> Option<(&str, &str)> {
    if !secure(url) || !plain(url) || url.host_str() != Some("github.com") {
        return None;
    }
    let (tag, file) = url.path().strip_prefix(ASSET_PATH)?.split_once('/')?;
    (tag.starts_with('v') && !file.contains('/') && !file.is_empty()).then_some((tag, file))
}

async fn read(
    mut response: Response,
    limit: u32,
    mut progress: impl FnMut(u32, Option<u32>),
) -> Result<Vec<u8>, AppError> {
    let too_big = || AppError::new("update_size", "发布文件超过允许的大小。");
    let total = response
        .content_length()
        .map(|len| {
            u32::try_from(len)
                .ok()
                .filter(|len| *len <= limit)
                .ok_or_else(too_big)
        })
        .transpose()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network_error())? {
        if chunk.len() > limit as usize - bytes.len() {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
        progress(bytes.len() as u32, total);
    }
    if total.is_some_and(|total| total as usize != bytes.len()) {
        return Err(network_error());
    }
    Ok(bytes)
}

pub(super) fn verify(update: &Update, bytes: &[u8]) -> Result<(), AppError> {
    if !bytes.starts_with(b"MZ") {
        return Err(AppError::new(
            "update_format",
            "下载的文件不是 Windows 安装程序。",
        ));
    }
    update.verify(bytes).map_err(|error| match error {
        tauri_plugin_updater::Error::SignedVersionMismatch { .. }
        | tauri_plugin_updater::Error::MissingSignedVersion => {
            AppError::new("update_signed_version", "发布清单版本与安装包签名不一致。")
        }
        _ => AppError::new("update_signature", "安装包签名校验失败，请重新检查更新。"),
    })
}

pub(super) fn cache_error() -> AppError {
    AppError::new("update_cache", "无法读写更新缓存，请检查磁盘和目录权限。")
}

fn network_error() -> AppError {
    AppError::new(
        "update_network",
        "无法连接 GitHub 发布通道，请检查网络后重试。",
    )
}

fn platform_error() -> AppError {
    AppError::new(
        "update_platform",
        "新版本没有适合当前 Windows 架构的安装包。",
    )
}

fn manifest_error() -> AppError {
    AppError::new("update_manifest", "无法读取更新清单，请稍后重新检查。")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str) -> serde_json::Value {
        json!({"tag_name": tag, "draft": false, "assets": [
            {"name":"latest.json","state":"uploaded"},
            {"name":installer_name(tag.trim_start_matches('v'), "x64"),"state":"uploaded"}
        ]})
    }

    #[test]
    fn beta_and_stable_share_version_order() {
        let mut list = vec![
            release("v0.1.0-BETA.10"),
            release("v0.1.0-BETA.2"),
            release("v0.0.9"),
        ];
        let latest = |list: &[_]| {
            latest_version(&serde_json::to_vec(list).unwrap(), "x64")
                .unwrap()
                .to_string()
        };
        assert_eq!(latest(&list), "0.1.0-BETA.10");
        list.push(release("v0.1.0"));
        assert_eq!(latest(&list), "0.1.0");
        list.push(release("v0.2.0-BETA.1"));
        assert_eq!(latest(&list), "0.2.0-BETA.1");
    }

    #[test]
    fn ignores_drafts_incomplete_uploads_and_unrelated_tags() {
        let mut draft = release("v2.0.0");
        draft["draft"] = json!(true);
        let mut incomplete = release("v3.0.0");
        incomplete["assets"][0]["state"] = json!("starter");
        let mut source_only = release("v4.0.0");
        source_only["assets"] = json!([]);
        let mut partial = release("v5.0.0");
        partial["assets"][1]["state"] = json!("starter");
        let mut other_platform = release("v6.0.0");
        other_platform["assets"][1]["name"] = json!("Hanaloom_6.0.0_arm64-setup.exe");
        let list = json!([
            draft,
            incomplete,
            source_only,
            partial,
            other_platform,
            release("nightly"),
            release("v0.1.0-BETA.1")
        ]);
        assert_eq!(
            latest_version(&serde_json::to_vec(&list).unwrap(), "x64")
                .unwrap()
                .to_string(),
            "0.1.0-BETA.1"
        );
        assert_eq!(
            latest_version(&serde_json::to_vec(&list).unwrap(), "arm64").unwrap(),
            Version::new(6, 0, 0)
        );
        assert!(latest_version(b"[]", "x64").is_err());
        assert!(latest_version(b"{}", "x64").is_err());
    }
}
