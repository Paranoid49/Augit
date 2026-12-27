//! 便携版更新的检查、下载摘要与可信暂存。
//!
//! 服务本身从不执行下载内容；它只接受本次进程内通过 detached ECDSA 验签的清单。
//! 网络内容是带大小上限的流式下载，安装包先校验长度与 SHA-256，再解压并核对版本。

use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use sha2::{Digest, Sha256};

use super::file_version::{ExecutableVersionProbe, WindowsFileVersionProbe};
use super::http::{HttpError, HttpTransport, WinHttpTransport};
use super::zip_extract::extract_zip_safely;
use super::{
    try_read_latest_release, SemanticVersion, UpdateManifest, UpdateSignature, UpdateTrust,
};

/// 公共发布订阅源；不占用 GitHub REST API 匿名配额。
pub const RELEASES_FEED_URL: &str = "https://github.com/Paranoid49/Augit/releases.atom";
pub const RELEASES_DOWNLOAD_ROOT: &str = "https://github.com/Paranoid49/Augit/releases/download/";
pub const MANIFEST_ASSET_NAME: &str = "update.json";
pub const SIGNATURE_ASSET_NAME: &str = "update.json.sig";

const MAXIMUM_FEED_BYTES: u64 = 512 * 1024;
const MAXIMUM_MANIFEST_BYTES: u64 = 128 * 1024;
const MAXIMUM_PACKAGE_BYTES: u64 = 200 * 1024 * 1024;

/// 一次更新检查的结果；常规网络/内容错误体现在 `error`，不向调用方抛出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheckResult {
    pub available: bool,
    pub current_version: String,
    pub version: Option<String>,
    pub manifest: Option<UpdateManifest>,
    pub error: Option<String>,
}

/// 已完成验签清单、下载摘要、解压与 exe 版本校验的暂存更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub manifest: UpdateManifest,
    pub app_directory: PathBuf,
    pub package_path: PathBuf,
}

/// 更新下载与暂存阶段的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    InvalidArgument(String),
    NoVerifiedUpdate,
    InvalidData(String),
    HttpStatus(u16),
    RateLimited,
    Timeout(String),
    Transport(String),
    Cancelled,
    Io(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(message) | Self::InvalidData(message) | Self::Io(message) => {
                f.write_str(message)
            }
            Self::NoVerifiedUpdate => f.write_str("当前没有已通过验签的更新。"),
            Self::HttpStatus(status) => write!(f, "下载更新包失败（HTTP 状态码 {status}）。"),
            Self::RateLimited => {
                f.write_str("GitHub 暂时限制了更新包下载请求，请稍后再试或从发布页手动下载。")
            }
            Self::Timeout(message) | Self::Transport(message) => f.write_str(message),
            Self::Cancelled => f.write_str("更新下载已取消。"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// `UpdateService` 的可注入选项；生产默认选项由 `UpdateService::new` 构造。
pub struct UpdateServiceOptions {
    pub staging_root: Option<PathBuf>,
    pub public_key_base64: Option<String>,
    pub transport: Option<Arc<dyn HttpTransport>>,
    pub version_probe: Option<Arc<dyn ExecutableVersionProbe>>,
}

impl Default for UpdateServiceOptions {
    fn default() -> Self {
        Self {
            staging_root: None,
            public_key_base64: None,
            transport: None,
            version_probe: None,
        }
    }
}

impl fmt::Debug for UpdateServiceOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateServiceOptions")
            .field("staging_root", &self.staging_root)
            .field("public_key_base64", &self.public_key_base64)
            .field(
                "transport",
                &self.transport.as_ref().map(|_| "<HttpTransport>"),
            )
            .field(
                "version_probe",
                &self
                    .version_probe
                    .as_ref()
                    .map(|_| "<ExecutableVersionProbe>"),
            )
            .finish()
    }
}

struct UpdateState {
    last_manifest: Option<UpdateManifest>,
}

/// 便携版更新服务。阻塞式 API 设计用于桥接层工作线程。
pub struct UpdateService {
    current_version: String,
    staging_root: PathBuf,
    public_key_base64: String,
    transport: Arc<dyn HttpTransport>,
    version_probe: Arc<dyn ExecutableVersionProbe>,
    state: Mutex<UpdateState>,
    stage_gate: Mutex<()>,
}

impl fmt::Debug for UpdateService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateService")
            .field("current_version", &self.current_version)
            .field("staging_root", &self.staging_root)
            .finish_non_exhaustive()
    }
}

impl UpdateService {
    /// 使用默认暂存目录、默认公钥和 WinHTTP 传输创建服务。
    pub fn new(current_version: impl Into<String>) -> Result<Self, UpdateError> {
        Self::with_options(current_version, UpdateServiceOptions::default())
    }

    /// 测试或隔离环境可注入传输、公钥、暂存目录与 PE 版本探测。
    pub fn with_options(
        current_version: impl Into<String>,
        options: UpdateServiceOptions,
    ) -> Result<Self, UpdateError> {
        let raw_version = current_version.into();
        if raw_version.trim().is_empty() {
            return Err(UpdateError::InvalidArgument(
                "当前版本不能为空。".to_owned(),
            ));
        }
        let current_version = raw_version
            .split_once('+')
            .map(|(base, _)| base)
            .unwrap_or(raw_version.as_str())
            .to_owned();
        let staging_root = match options.staging_root {
            Some(root) => root,
            None => default_staging_root()?,
        };
        let public_key_base64 = options
            .public_key_base64
            .unwrap_or_else(|| UpdateTrust::PUBLIC_KEY_BASE64.to_owned());
        let transport = options
            .transport
            .unwrap_or_else(|| Arc::new(WinHttpTransport::new(format!("Augit/{current_version}"))));
        let version_probe = options
            .version_probe
            .unwrap_or_else(|| Arc::new(WindowsFileVersionProbe));
        Ok(Self {
            current_version,
            staging_root,
            public_key_base64,
            transport,
            version_probe,
            state: Mutex::new(UpdateState {
                last_manifest: None,
            }),
            stage_gate: Mutex::new(()),
        })
    }

    /// 显式传入内存/自定义传输的便捷构造器，对应 C# 测试构造函数。
    pub fn with_transport(
        current_version: impl Into<String>,
        staging_root: impl Into<PathBuf>,
        transport: Arc<dyn HttpTransport>,
        public_key_base64: impl Into<String>,
    ) -> Result<Self, UpdateError> {
        Self::with_options(
            current_version,
            UpdateServiceOptions {
                staging_root: Some(staging_root.into()),
                public_key_base64: Some(public_key_base64.into()),
                transport: Some(transport),
                version_probe: None,
            },
        )
    }

    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    pub fn staging_root(&self) -> &Path {
        &self.staging_root
    }

    /// 检查 Releases Atom 的最高版本并验证其签名清单。
    pub fn check(&self) -> UpdateCheckResult {
        self.check_with_cancel(|| false)
    }

    /// 同 `check`，在请求阶段与流式读取之间轮询协作取消。
    pub fn check_with_cancel<F: Fn() -> bool>(&self, cancelled: F) -> UpdateCheckResult {
        let mut state = lock(&self.state);
        state.last_manifest = None;
        match self.perform_check(&mut state, &cancelled) {
            Ok(result) => result,
            Err(problem) => {
                state.last_manifest = None;
                UpdateCheckResult {
                    available: false,
                    current_version: self.current_version.clone(),
                    version: None,
                    manifest: None,
                    error: Some(problem.message().to_owned()),
                }
            }
        }
    }

    /// 下载并暂存最近一次 `check` 确认可用的更新。
    pub fn download_last(&self) -> Result<StagedUpdate, UpdateError> {
        self.download_last_with_cancel(|| false)
    }

    /// 下载并暂存的取消版本；取消或失败只保留已通过 SHA-256 校验的文件。
    pub fn download_last_with_cancel<F: Fn() -> bool>(
        &self,
        cancelled: F,
    ) -> Result<StagedUpdate, UpdateError> {
        let manifest = {
            let state = lock(&self.state);
            state
                .last_manifest
                .clone()
                .ok_or(UpdateError::NoVerifiedUpdate)?
        };
        let _stage_guard = lock(&self.stage_gate);
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
        self.stage_verified_manifest(&manifest, &cancelled)
    }

    /// `download_last` 的语义化别名。
    pub fn stage_last(&self) -> Result<StagedUpdate, UpdateError> {
        self.download_last()
    }

    /// `download_last` 的简短别名。
    pub fn stage(&self) -> Result<StagedUpdate, UpdateError> {
        self.download_last()
    }

    fn perform_check<F: Fn() -> bool>(
        &self,
        state: &mut UpdateState,
        cancelled: &F,
    ) -> Result<UpdateCheckResult, CheckProblem> {
        let feed_bytes = fetch_limited(
            self.transport.as_ref(),
            RELEASES_FEED_URL,
            MAXIMUM_FEED_BYTES,
            cancelled,
        )
        .map_err(CheckProblem::from_fetch)?;
        let decoded = String::from_utf8_lossy(&feed_bytes);
        let feed = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded);
        let Some((latest_tag, _)) = try_read_latest_release(feed) else {
            return Err(CheckProblem::InvalidReleaseInfo);
        };
        let manifest_url = release_asset_url(&latest_tag, MANIFEST_ASSET_NAME);
        let signature_url = release_asset_url(&latest_tag, SIGNATURE_ASSET_NAME);
        let manifest_bytes = fetch_small(self.transport.as_ref(), &manifest_url, cancelled)?;
        let signature_bytes = fetch_small(self.transport.as_ref(), &signature_url, cancelled)?;
        let signature_text = String::from_utf8_lossy(&signature_bytes);
        let signature = signature_text.trim();
        if !UpdateSignature::verify(&manifest_bytes, signature, &self.public_key_base64) {
            return Err(CheckProblem::SignatureRejected);
        }
        let manifest = UpdateManifest::try_parse(&manifest_bytes)
            .map_err(|_| CheckProblem::ManifestRejected)?;
        manifest
            .validate(&latest_tag)
            .map_err(|_| CheckProblem::ManifestContentRejected)?;
        let update_version = SemanticVersion::try_parse(&manifest.version)
            .ok_or(CheckProblem::ManifestVersionRejected)?;
        let current_version = SemanticVersion::try_parse(&self.current_version)
            .unwrap_or_else(|| SemanticVersion::try_parse("0.0.0").expect("内置 0.0.0 必须可解析"));
        if update_version <= current_version {
            return Ok(UpdateCheckResult {
                available: false,
                current_version: self.current_version.clone(),
                version: Some(update_version.to_string()),
                manifest: Some(manifest),
                error: None,
            });
        }
        state.last_manifest = Some(manifest.clone());
        Ok(UpdateCheckResult {
            available: true,
            current_version: self.current_version.clone(),
            version: Some(update_version.to_string()),
            manifest: Some(manifest),
            error: None,
        })
    }

    fn stage_verified_manifest<F: Fn() -> bool>(
        &self,
        manifest: &UpdateManifest,
        cancelled: &F,
    ) -> Result<StagedUpdate, UpdateError> {
        // 即便清单来自进程内缓存，也再次验证结构约束，防止调用方意外修改。
        manifest
            .validate(&manifest.tag)
            .map_err(UpdateError::InvalidData)?;
        let version_root = self.staging_root.join(sanitize_version(&manifest.version));
        fs::create_dir_all(&version_root)
            .map_err(|error| UpdateError::Io(format!("无法创建更新暂存目录：{error}")))?;
        let package_path = version_root.join(&manifest.asset);
        let app_root = version_root.join("app");
        if fs::symlink_metadata(&package_path).is_ok() {
            fs::remove_file(&package_path)
                .map_err(|error| UpdateError::Io(format!("无法清理旧暂存更新包：{error}")))?;
        }
        remove_directory_if_present(&app_root)?;

        self.download_package(manifest, &package_path, cancelled)?;
        if cancelled() {
            let _ = fs::remove_file(&package_path);
            return Err(UpdateError::Cancelled);
        }
        fs::create_dir_all(&app_root)
            .map_err(|error| UpdateError::Io(format!("无法创建更新解压目录：{error}")))?;
        if let Err(message) = extract_zip_safely(&package_path, &app_root) {
            let _ = remove_directory_if_present(&app_root);
            return Err(UpdateError::InvalidData(message));
        }
        if cancelled() {
            let _ = remove_directory_if_present(&app_root);
            let _ = fs::remove_file(&package_path);
            return Err(UpdateError::Cancelled);
        }
        let executable = match resolve_packaged_executable(&app_root) {
            Ok(path) => path,
            Err(error) => {
                let _ = remove_directory_if_present(&app_root);
                return Err(error);
            }
        };
        let product_version = self.version_probe.product_version(&executable);
        let normalized = product_version
            .as_deref()
            .map(|value| value.split_once('+').map(|(base, _)| base).unwrap_or(value));
        if normalized
            .map(|value| !value.eq_ignore_ascii_case(&manifest.version))
            .unwrap_or(true)
        {
            let actual = normalized.unwrap_or("unknown");
            let _ = remove_directory_if_present(&app_root);
            return Err(UpdateError::InvalidData(format!(
                "更新包内 Augit.exe 版本为 {actual}，与清单 {} 不一致。",
                manifest.version
            )));
        }
        let app_directory = executable
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| UpdateError::InvalidData("无法确定更新包内程序目录。".to_owned()))?;
        Ok(StagedUpdate {
            manifest: manifest.clone(),
            app_directory,
            package_path,
        })
    }

    fn download_package<F: Fn() -> bool>(
        &self,
        manifest: &UpdateManifest,
        destination: &Path,
        cancelled: &F,
    ) -> Result<(), UpdateError> {
        let result = self.download_package_inner(manifest, destination, cancelled);
        if result.is_err() {
            // 不留下可能不完整或摘要不符的安装包。
            let _ = fs::remove_file(destination);
        }
        result
    }

    fn download_package_inner<F: Fn() -> bool>(
        &self,
        manifest: &UpdateManifest,
        destination: &Path,
        cancelled: &F,
    ) -> Result<(), UpdateError> {
        if cancelled() {
            return Err(UpdateError::Cancelled);
        }
        let mut response = self
            .transport
            .get(&manifest.url)
            .map_err(|error| match error {
                HttpError::Timeout(_) => {
                    UpdateError::Timeout("下载更新包超时，请稍后重试。".to_owned())
                }
                other => UpdateError::Transport(format!("无法下载更新包：{other}")),
            })?;
        if response.status == 403 || response.status == 429 {
            return Err(UpdateError::RateLimited);
        }
        if !(200..300).contains(&response.status) {
            return Err(UpdateError::HttpStatus(response.status));
        }
        if let Some(length) = response.content_length {
            if length > manifest.size as u64 {
                return Err(UpdateError::InvalidData(
                    "更新包响应大小超过清单大小。".to_owned(),
                ));
            }
        }
        let mut target = File::create(destination)
            .map_err(|error| UpdateError::Io(format!("无法创建暂存更新包：{error}")))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if cancelled() {
                return Err(UpdateError::Cancelled);
            }
            let read = match response.body.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) => {
                    let raw = error.raw_os_error().unwrap_or(0);
                    if raw & 0xFFFF == 12002 {
                        return Err(UpdateError::Timeout(
                            "读取更新包超时，请稍后重试。".to_owned(),
                        ));
                    }
                    return Err(UpdateError::Transport(format!(
                        "读取更新包响应失败：{error}"
                    )));
                }
            };
            total = total
                .checked_add(read as u64)
                .ok_or_else(|| UpdateError::InvalidData("更新包超过清单声明的大小。".to_owned()))?;
            if total > MAXIMUM_PACKAGE_BYTES || total > manifest.size as u64 {
                return Err(UpdateError::InvalidData(
                    "更新包超过清单声明的大小。".to_owned(),
                ));
            }
            hasher.update(&buffer[..read]);
            target
                .write_all(&buffer[..read])
                .map_err(|error| UpdateError::Io(format!("写入暂存更新包失败：{error}")))?;
        }
        target
            .flush()
            .map_err(|error| UpdateError::Io(format!("刷新暂存更新包失败：{error}")))?;
        drop(target);
        if total != manifest.size as u64 {
            return Err(UpdateError::InvalidData(format!(
                "更新包大小为 {total}，与清单 {} 不一致。",
                manifest.size
            )));
        }
        let digest = hex::encode(hasher.finalize());
        if !digest.eq_ignore_ascii_case(&manifest.sha256) {
            return Err(UpdateError::InvalidData(
                "更新包 SHA-256 校验失败，已丢弃下载文件。".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckProblem {
    Cancelled,
    RateLimited,
    Timeout,
    Transport,
    InvalidReleaseInfo,
    SignatureRejected,
    ManifestRejected,
    ManifestContentRejected,
    ManifestVersionRejected,
}

impl CheckProblem {
    fn from_fetch(error: FetchError) -> Self {
        match error {
            FetchError::Cancelled => Self::Cancelled,
            FetchError::RateLimited => Self::RateLimited,
            FetchError::Timeout => Self::Timeout,
            FetchError::Transport | FetchError::HttpStatus => Self::Transport,
            FetchError::TooLarge | FetchError::Io => Self::InvalidReleaseInfo,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Cancelled => "更新检查已取消。",
            Self::RateLimited => "GitHub 暂时限制了更新检查请求，请稍后再试或从发布页手动下载。",
            Self::Timeout => "连接 GitHub 更新服务超时，请稍后重试。",
            Self::Transport => "无法连接 GitHub 更新服务，请检查网络或代理后重试。",
            Self::InvalidReleaseInfo => "更新服务返回了无效的发布信息。",
            Self::SignatureRejected => "更新清单签名校验失败，已拒绝本次更新。",
            Self::ManifestRejected => "更新清单无效，已拒绝本次更新。",
            Self::ManifestContentRejected => "更新清单内容无效，已拒绝本次更新。",
            Self::ManifestVersionRejected => "更新清单版本号无效，已拒绝本次更新。",
        }
    }
}

#[derive(Debug)]
enum FetchError {
    Cancelled,
    RateLimited,
    Timeout,
    Transport,
    HttpStatus,
    TooLarge,
    Io,
}

fn fetch_small<F: Fn() -> bool>(
    transport: &dyn HttpTransport,
    url: &str,
    cancelled: &F,
) -> Result<Vec<u8>, CheckProblem> {
    if !super::manifest::is_github_release_asset(url) {
        return Err(CheckProblem::InvalidReleaseInfo);
    }
    fetch_limited(transport, url, MAXIMUM_MANIFEST_BYTES, cancelled)
        .map_err(CheckProblem::from_fetch)
}

fn fetch_limited<F: Fn() -> bool>(
    transport: &dyn HttpTransport,
    url: &str,
    maximum: u64,
    cancelled: &F,
) -> Result<Vec<u8>, FetchError> {
    if cancelled() {
        return Err(FetchError::Cancelled);
    }
    let mut response = transport.get(url).map_err(|error| match error {
        HttpError::Timeout(_) => FetchError::Timeout,
        _ => FetchError::Transport,
    })?;
    if response.status == 403 || response.status == 429 {
        return Err(FetchError::RateLimited);
    }
    if !(200..300).contains(&response.status) {
        return Err(FetchError::HttpStatus);
    }
    if let Some(length) = response.content_length {
        if length > maximum {
            return Err(FetchError::TooLarge);
        }
    }
    let mut bytes = Vec::with_capacity((maximum.min(64 * 1024)) as usize);
    let mut chunk = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        if cancelled() {
            return Err(FetchError::Cancelled);
        }
        let read = match response.body.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => {
                let raw = error.raw_os_error().unwrap_or(0);
                if raw & 0xFFFF == 12002 {
                    return Err(FetchError::Timeout);
                }
                return Err(FetchError::Io);
            }
        };
        total = total.saturating_add(read as u64);
        if total > maximum {
            return Err(FetchError::TooLarge);
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(bytes)
}

/// 构造签名清单/签名资产的 GitHub Release 地址；tag 按 URI 组件转义。
pub fn release_asset_url(tag: &str, asset_name: &str) -> String {
    format!(
        "{}{}/{}",
        RELEASES_DOWNLOAD_ROOT,
        escape_uri_component(tag),
        asset_name
    )
}

fn escape_uri_component(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            escaped.push(byte as char);
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

fn default_staging_root() -> Result<PathBuf, UpdateError> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join("AppData").join("Local"))
        })
        .ok_or_else(|| UpdateError::Io("无法确定本地应用数据目录。".to_owned()))?;
    Ok(local.join("Augit").join("updates"))
}

fn sanitize_version(version: &str) -> String {
    let sanitized: String = version
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.trim().is_empty() {
        "unknown".to_owned()
    } else {
        sanitized
    }
}

fn remove_directory_if_present(path: &Path) -> Result<(), UpdateError> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)
            .map_err(|error| UpdateError::Io(format!("无法清理旧暂存目录：{error}")))
    } else {
        fs::remove_file(path)
            .map_err(|error| UpdateError::Io(format!("无法清理旧暂存路径：{error}")))
    }
}

fn resolve_packaged_executable(extraction_root: &Path) -> Result<PathBuf, UpdateError> {
    let direct = extraction_root.join("Augit.exe");
    if direct.is_file() {
        return Ok(direct);
    }
    let mut candidates = Vec::new();
    collect_executables(extraction_root, &mut candidates)?;
    if candidates.len() != 1 {
        return Err(UpdateError::InvalidData(
            "更新包必须包含唯一的 Augit.exe。".to_owned(),
        ));
    }
    Ok(candidates.remove(0))
}

fn collect_executables(directory: &Path, candidates: &mut Vec<PathBuf>) -> Result<(), UpdateError> {
    let entries = fs::read_dir(directory)
        .map_err(|error| UpdateError::Io(format!("无法读取更新包解压目录：{error}")))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| UpdateError::Io(format!("无法读取更新包解压目录：{error}")))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| UpdateError::Io(format!("无法读取更新包条目：{error}")))?;
        if metadata.file_type().is_symlink() {
            return Err(UpdateError::InvalidData(
                "更新包包含符号链接，已拒绝暂存。".to_owned(),
            ));
        }
        if metadata.is_dir() {
            collect_executables(&path, candidates)?;
        } else if metadata.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.eq_ignore_ascii_case("Augit.exe"))
                .unwrap_or(false)
        {
            candidates.push(path);
        }
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
