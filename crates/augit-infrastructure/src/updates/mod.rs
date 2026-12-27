//! 自动更新版本、清单验签与下载。
//!
//! 发布内容先验证 detached ECDSA P-256 签名，再解析清单；下载后校验大小和 SHA-256，
//! 安全解压并核对包内可执行文件版本，供外壳的新进程替换器使用。

mod feed;
mod file_version;
mod http;
mod manifest;
mod semver;
mod service;
mod signature;
mod zip_extract;

pub use file_version::{
    read_file_product_version, ExecutableVersionProbe, WindowsFileVersionProbe,
};
pub use http::{HttpError, HttpResponse, HttpTransport, WinHttpTransport};
pub use manifest::{UpdateManifest, UpdateTrust};
pub use semver::{SemanticVersion, SemanticVersionError};
pub use service::{
    release_asset_url, StagedUpdate, UpdateCheckResult, UpdateError, UpdateService,
    UpdateServiceOptions, MANIFEST_ASSET_NAME, RELEASES_DOWNLOAD_ROOT, RELEASES_FEED_URL,
    SIGNATURE_ASSET_NAME,
};
pub use signature::UpdateSignature;

pub(crate) use feed::try_read_latest_release;
