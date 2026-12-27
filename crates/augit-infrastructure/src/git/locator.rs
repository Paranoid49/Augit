//! Git 可执行文件定位：用户设置路径优先，否则扫描 PATH；按配置键缓存结果。

use std::env;
use std::path::Path;
use std::sync::Mutex;

use augit_core::git::{GitRuntimeInfo, GitRuntimeStatus, GitVersion};

use super::cancel::GitCancellation;
use super::command_result::GitCommandMode;
use super::command_runner::GitCommandRunner;
use super::paths::{absolute_pathbuf, normalize_full_path};

#[derive(Debug)]
pub struct GitExecutableLocator {
    runner: GitCommandRunner,
    cache: Mutex<Option<(Option<String>, GitRuntimeInfo)>>,
}

impl Default for GitExecutableLocator {
    fn default() -> Self {
        Self::new()
    }
}

impl GitExecutableLocator {
    pub fn new() -> Self {
        Self {
            runner: GitCommandRunner::new(),
            cache: Mutex::new(None),
        }
    }

    pub fn with_runner(runner: GitCommandRunner) -> Self {
        Self {
            runner,
            cache: Mutex::new(None),
        }
    }

    /// 清空按配置路径缓存的结果；用户设置改变或需要重新探测时调用。
    pub fn invalidate_cache(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            *cache = None;
        }
    }

    /// 解析 Git 运行环境。配置路径（非空白）变化时缓存自动失效。
    pub fn resolve<C: GitCancellation + ?Sized>(
        &self,
        configured_executable_path: Option<&str>,
        cancel: &C,
    ) -> GitRuntimeInfo {
        let effective = configured_executable_path
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let key = effective.map(ToOwned::to_owned);
        if let Ok(cache) = self.cache.lock() {
            if let Some((cached_key, cached_info)) = cache.as_ref() {
                if cached_key == &key {
                    return cached_info.clone();
                }
            }
        }
        let resolved = self.resolve_uncached(configured_executable_path, cancel);
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Some((key, resolved.clone()));
        }
        resolved
    }

    pub fn resolve_uncached<C: GitCancellation + ?Sized>(
        &self,
        configured_executable_path: Option<&str>,
        cancel: &C,
    ) -> GitRuntimeInfo {
        let configured = configured_executable_path.filter(|value| !value.trim().is_empty());
        let has_configured_path = configured.is_some();
        let executable_path = if let Some(configured) = configured {
            resolve_configured_path(configured)
        } else {
            find_on_system_path("git.exe")
        };
        let Some(executable_path) = executable_path else {
            return if has_configured_path {
                GitRuntimeInfo::unavailable(
                    GitRuntimeStatus::InvalidConfiguredPath,
                    "设置的 Git 可执行文件不存在，请检查路径。",
                    configured.map(ToOwned::to_owned),
                    None,
                )
            } else {
                GitRuntimeInfo::unavailable(
                    GitRuntimeStatus::NotFound,
                    "未找到 Git for Windows，请安装 2.40 或更高版本，或在设置中指定 git.exe。",
                    None,
                    None,
                )
            };
        };

        let working_directory = env::current_dir()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".to_owned());
        let result = self.runner.run(
            &executable_path,
            &working_directory,
            &["--version"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitRuntimeInfo::unavailable(
                GitRuntimeStatus::CannotStart,
                result.error_message,
                Some(executable_path),
                None,
            );
        }
        let Some(version) = GitVersion::try_parse(&result.standard_output) else {
            return GitRuntimeInfo::unavailable(
                GitRuntimeStatus::UnknownVersion,
                "无法识别 Git 版本，Git 模块已禁用。",
                Some(executable_path),
                None,
            );
        };
        if !version.is_supported() {
            return GitRuntimeInfo::unavailable(
                GitRuntimeStatus::VersionTooOld,
                format!(
                    "Git {version} 低于最低支持版本 {}，Git 模块已禁用。",
                    GitVersion::MINIMUM_SUPPORTED
                ),
                Some(executable_path),
                Some(version),
            );
        }
        GitRuntimeInfo::available(executable_path, version)
    }
}

fn resolve_configured_path(configured_executable_path: &str) -> Option<String> {
    let path = absolute_pathbuf(configured_executable_path.trim())?;
    if path.is_file() {
        Some(path.to_string_lossy().into_owned())
    } else {
        None
    }
}

fn find_on_system_path(file_name: &str) -> Option<String> {
    let path_value = env::var_os("PATH")?;
    for item in env::split_paths(&path_value) {
        let directory = item.to_string_lossy();
        let directory = directory.trim_matches('"');
        if directory.trim().is_empty() {
            continue;
        }
        let candidate = Path::new(directory).join(file_name);
        if candidate.is_file() {
            if let Some(full) = normalize_full_path(&candidate.to_string_lossy()) {
                return Some(full);
            }
        }
    }
    None
}
