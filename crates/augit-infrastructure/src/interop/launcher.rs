//! 通过 Windows ShellExecuteW 打开默认程序、资源管理器、外部终端和新 Augit 窗口。

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::files::path_util;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalLaunchResult {
    pub is_success: bool,
    pub error_message: Option<String>,
}

impl ExternalLaunchResult {
    pub fn success() -> Self {
        Self {
            is_success: true,
            error_message: None,
        }
    }

    pub fn failure(message: impl Into<String>) -> Self {
        Self {
            is_success: false,
            error_message: Some(message.into()),
        }
    }
}

/// 可测试的启动描述；字段对应 C# `ProcessStartInfo` 的 FileName/ArgumentList/WorkingDirectory/UseShellExecute。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub file_name: PathBuf,
    pub arguments: Vec<String>,
    pub working_directory: Option<PathBuf>,
    pub use_shell_execute: bool,
}

pub struct ExternalProgramLauncher;

impl ExternalProgramLauncher {
    pub fn open_with_default_application(file_path: &Path) -> ExternalLaunchResult {
        let full = match path_util::full_path(file_path) {
            Ok(full) => full,
            Err(_) => {
                return ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。")
            }
        };
        let spec = LaunchSpec {
            file_name: full,
            arguments: Vec::new(),
            working_directory: None,
            use_shell_execute: true,
        };
        launch_spec(&spec)
    }

    pub fn open_uri_with_default_application(uri: &str) -> ExternalLaunchResult {
        let trimmed = uri.trim();
        let lower = trimmed.to_ascii_lowercase();
        let valid = if let Some(rest) = lower.strip_prefix("http://") {
            !rest.is_empty() && !rest.starts_with('/')
        } else if let Some(rest) = lower.strip_prefix("https://") {
            !rest.is_empty() && !rest.starts_with('/')
        } else if let Some(rest) = lower.strip_prefix("mailto:") {
            !rest.is_empty()
        } else {
            false
        };
        if !valid {
            return ExternalLaunchResult::failure("此链接协议不受支持。");
        }
        shell_execute(trimmed, None, None)
    }

    pub fn reveal_in_explorer(path: &Path) -> ExternalLaunchResult {
        match create_explorer_start_info(path) {
            Ok(spec) => launch_spec(&spec),
            Err(_) => ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。"),
        }
    }

    pub fn open_external_terminal(path: &Path) -> ExternalLaunchResult {
        match create_terminal_start_info(path) {
            Ok(spec) => launch_spec(&spec),
            Err(_) => ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。"),
        }
    }

    pub fn open_augit_workspace(
        executable_path: &Path,
        workspace_path: &Path,
    ) -> ExternalLaunchResult {
        match create_augit_workspace_start_info(executable_path, workspace_path) {
            Ok(spec) => launch_spec(&spec),
            Err(_) => ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。"),
        }
    }

    pub fn create_explorer_start_info(path: &Path) -> io::Result<LaunchSpec> {
        create_explorer_start_info(path)
    }

    pub fn create_terminal_start_info(path: &Path) -> io::Result<LaunchSpec> {
        create_terminal_start_info(path)
    }

    pub fn create_augit_workspace_start_info(
        executable_path: &Path,
        workspace_path: &Path,
    ) -> io::Result<LaunchSpec> {
        create_augit_workspace_start_info(executable_path, workspace_path)
    }
}

pub fn create_explorer_start_info(path: &Path) -> io::Result<LaunchSpec> {
    let full = path_util::full_path(path)?;
    let full_text = full.to_string_lossy().into_owned();
    let arguments = if full.is_file() {
        vec![format!("/select,{full_text}")]
    } else {
        vec![full_text]
    };
    Ok(LaunchSpec {
        file_name: PathBuf::from("explorer.exe"),
        arguments,
        working_directory: None,
        use_shell_execute: true,
    })
}

pub fn create_terminal_start_info(path: &Path) -> io::Result<LaunchSpec> {
    let full = path_util::full_path(path)?;
    let directory = if full.is_dir() {
        full.clone()
    } else {
        full.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| full.clone())
    };
    Ok(LaunchSpec {
        file_name: PathBuf::from("powershell.exe"),
        arguments: vec!["-NoExit".to_owned()],
        working_directory: Some(directory),
        use_shell_execute: true,
    })
}

pub fn create_augit_workspace_start_info(
    executable_path: &Path,
    workspace_path: &Path,
) -> io::Result<LaunchSpec> {
    let executable = path_util::full_path(executable_path)?;
    let workspace = path_util::full_path(workspace_path)?;
    Ok(LaunchSpec {
        file_name: executable,
        arguments: vec![
            "--workspace".to_owned(),
            workspace.to_string_lossy().into_owned(),
        ],
        working_directory: Some(workspace),
        use_shell_execute: true,
    })
}

/// 执行启动描述。当前所有产品分支都要求系统 Shell 关联。
pub fn launch_spec(spec: &LaunchSpec) -> ExternalLaunchResult {
    if !spec.use_shell_execute {
        return ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。");
    }
    let file = spec.file_name.to_string_lossy().into_owned();
    let parameters = if spec.arguments.is_empty() {
        None
    } else {
        Some(join_arguments(&spec.arguments))
    };
    let directory = spec
        .working_directory
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    shell_execute(&file, parameters.as_deref(), directory.as_deref())
}

#[cfg(windows)]
fn shell_execute(
    file: &str,
    parameters: Option<&str>,
    directory: Option<&str>,
) -> ExternalLaunchResult {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }
    use std::os::windows::ffi::OsStrExt;

    let file_wide = wide(file);
    let parameters_wide = parameters.map(wide);
    let directory_wide = directory.map(wide);
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(file_wide.as_ptr()),
            parameters_wide
                .as_ref()
                .map(|value| PCWSTR(value.as_ptr()))
                .unwrap_or_else(PCWSTR::null),
            directory_wide
                .as_ref()
                .map(|value| PCWSTR(value.as_ptr()))
                .unwrap_or_else(PCWSTR::null),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        ExternalLaunchResult::success()
    } else {
        ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。")
    }
}

#[cfg(not(windows))]
fn shell_execute(
    file: &str,
    _parameters: Option<&str>,
    _directory: Option<&str>,
) -> ExternalLaunchResult {
    match std::process::Command::new(file).spawn() {
        Ok(_) => ExternalLaunchResult::success(),
        Err(_) => ExternalLaunchResult::failure("无法启动外部程序，请检查系统关联和权限。"),
    }
}

fn join_arguments(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_argument(argument: &str) -> String {
    if !argument.is_empty() && !argument.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return argument.to_owned();
    }
    let mut result = String::with_capacity(argument.len() + 2);
    result.push('"');
    let mut backslashes = 0usize;
    for ch in argument.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            result.extend(std::iter::repeat('\\').take(backslashes + 1));
            result.push('"');
            backslashes = 0;
        } else {
            if backslashes > 0 {
                result.extend(std::iter::repeat('\\').take(backslashes));
                backslashes = 0;
            }
            result.push(ch);
        }
    }
    if backslashes > 0 {
        result.extend(std::iter::repeat('\\').take(backslashes * 2));
    }
    result.push('"');
    result
}
