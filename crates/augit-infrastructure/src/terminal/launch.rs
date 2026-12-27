//! 终端启动信息、受支持 shell 的登记与可执行文件解析。

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// 与 C# 设置契约一致的 shell 标识符。
pub struct TerminalShellIds;

impl TerminalShellIds {
    pub const WINDOWS_POWERSHELL: &'static str = "WindowsPowerShell";
    pub const POWERSHELL7: &'static str = "PowerShell7";
    pub const COMMAND_PROMPT: &'static str = "CommandPrompt";
    pub const GIT_BASH: &'static str = "GitBash";
    pub const WSL: &'static str = "Wsl";
    pub const CUSTOM: &'static str = "Custom";

    /// 与旧客户端一致：缺失或未知的配置标识按默认 Windows PowerShell 处理。
    /// 这不代表解析失败时可以换用另一款 shell；已选 shell 缺失时由解析器明确报错。
    pub fn normalize(shell: Option<&str>) -> &'static str {
        match shell {
            Some(Self::POWERSHELL7) => Self::POWERSHELL7,
            Some(Self::COMMAND_PROMPT) => Self::COMMAND_PROMPT,
            Some(Self::GIT_BASH) => Self::GIT_BASH,
            Some(Self::WSL) => Self::WSL,
            Some(Self::CUSTOM) => Self::CUSTOM,
            _ => Self::WINDOWS_POWERSHELL,
        }
    }

    /// 严格判断配置标识是否是登记过的 shell。
    pub fn is_known(shell: &str) -> bool {
        matches!(
            shell,
            Self::WINDOWS_POWERSHELL
                | Self::POWERSHELL7
                | Self::COMMAND_PROMPT
                | Self::GIT_BASH
                | Self::WSL
                | Self::CUSTOM
        )
    }
}

/// 解析 shell 所需的设置子集，独立于设置持久化层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalShellSettings {
    pub shell_id: String,
    pub custom_command: Option<String>,
    pub git_executable_path: Option<String>,
}

impl Default for TerminalShellSettings {
    fn default() -> Self {
        Self {
            shell_id: TerminalShellIds::WINDOWS_POWERSHELL.to_owned(),
            custom_command: None,
            git_executable_path: None,
        }
    }
}

impl TerminalShellSettings {
    pub fn for_shell(shell_id: impl Into<String>) -> Self {
        Self {
            shell_id: shell_id.into(),
            ..Self::default()
        }
    }
}

/// 已解析并校验过可执行文件的启动信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalLaunchInfo {
    pub shell_id: String,
    pub display_name: String,
    pub executable_path: String,
    pub arguments: String,
}

impl TerminalLaunchInfo {
    /// 传给 `CreateProcessW` 的完整命令行；可执行文件路径始终带引号。
    pub fn command_line(&self) -> String {
        if self.arguments.is_empty() {
            format!("\"{}\"", self.executable_path)
        } else {
            format!("\"{}\" {}", self.executable_path, self.arguments)
        }
    }

    /// 启动前校验工作目录与命令字段，避免把无效配置交给 Win32 后才得到含糊错误。
    pub fn validate_for_start(&self, working_directory: &Path) -> Result<(), String> {
        if self.executable_path.trim().is_empty() {
            return Err("终端可执行文件路径为空。".to_owned());
        }
        if self.executable_path.contains('\0')
            || self.arguments.contains('\0')
            || self.shell_id.contains('\0')
            || self.display_name.contains('\0')
        {
            return Err("终端启动命令包含无效的空字符。".to_owned());
        }
        let executable = Path::new(&self.executable_path);
        if !executable.is_file() {
            return Err(format!(
                "未找到已配置的 {}，终端没有启动，也没有切换到其他 Shell。",
                self.display_name
            ));
        }
        if working_directory.as_os_str().is_empty() {
            return Err("终端工作目录为空。".to_owned());
        }
        if working_directory.to_string_lossy().contains('\0') {
            return Err("终端工作目录包含无效的空字符。".to_owned());
        }
        if !working_directory.is_dir() {
            return Err("终端工作目录不存在。".to_owned());
        }
        Ok(())
    }
}

/// 与 C# `TerminalLaunchResult` 对应的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLaunchResult {
    pub is_success: bool,
    pub launch_info: Option<TerminalLaunchInfo>,
    pub error_message: Option<String>,
}

impl TerminalLaunchResult {
    pub fn success(launch_info: TerminalLaunchInfo) -> Self {
        Self {
            is_success: true,
            launch_info: Some(launch_info),
            error_message: None,
        }
    }

    pub fn failure(error_message: impl Into<String>) -> Self {
        Self {
            is_success: false,
            launch_info: None,
            error_message: Some(error_message.into()),
        }
    }
}

/// `terminal/shells` 中的单个菜单项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalShellListEntry {
    pub shell_id: String,
    pub display_name: String,
    pub available: bool,
    pub reason: Option<String>,
}

/// shell 启动命令拆分结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandLineParse {
    pub executable: String,
    pub arguments: String,
}

/// 按本机可执行文件解析 shell；配置缺失时返回失败，不切换为其他 shell。
pub struct TerminalShellResolver;

impl TerminalShellResolver {
    pub const REGISTERED_SHELL_IDS: [&'static str; 6] = [
        TerminalShellIds::WINDOWS_POWERSHELL,
        TerminalShellIds::POWERSHELL7,
        TerminalShellIds::COMMAND_PROMPT,
        TerminalShellIds::GIT_BASH,
        TerminalShellIds::WSL,
        TerminalShellIds::CUSTOM,
    ];

    /// 用设置中的 shell、自定义命令和 Git 路径解析启动信息。
    pub fn resolve(
        settings: &TerminalShellSettings,
        working_directory: &Path,
    ) -> TerminalLaunchResult {
        Self::resolve_shell(
            &settings.shell_id,
            settings.custom_command.as_deref(),
            settings.git_executable_path.as_deref(),
            working_directory,
        )
    }

    /// 便于桥接层在请求级覆盖 shell / customCommand 后调用。
    pub fn resolve_shell(
        shell_id: &str,
        custom_command: Option<&str>,
        git_executable_path: Option<&str>,
        working_directory: &Path,
    ) -> TerminalLaunchResult {
        let working_directory_text = working_directory.to_string_lossy();
        if working_directory_text.trim().is_empty() || working_directory_text.contains('\0') {
            return TerminalLaunchResult::failure("终端工作目录为空或格式无效。");
        }

        // 未登记的旧配置值与 C# Normalize 一致落到默认 PowerShell。
        // 默认 shell 自身缺失时仍由 ResolveKnown 返回失败，绝不静默换用 CMD 等。
        let shell = TerminalShellIds::normalize(Some(shell_id));
        let environment = HostEnvironment::from_process();
        Self::resolve_in_environment(
            shell,
            custom_command,
            git_executable_path,
            working_directory,
            &environment,
        )
    }

    /// 列出登记过的 shell 及其本机可用性。
    ///
    /// 未配置自定义命令时跳过 Custom，与桥接层旧行为一致；不可用项保留原因。
    pub fn list_shells(
        settings: &TerminalShellSettings,
        working_directory: &Path,
    ) -> Vec<TerminalShellListEntry> {
        let mut entries = Vec::with_capacity(Self::REGISTERED_SHELL_IDS.len());
        for id in Self::REGISTERED_SHELL_IDS {
            if id == TerminalShellIds::CUSTOM
                && settings
                    .custom_command
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
            {
                continue;
            }
            let result = Self::resolve_shell(
                id,
                settings.custom_command.as_deref(),
                settings.git_executable_path.as_deref(),
                working_directory,
            );
            entries.push(TerminalShellListEntry {
                shell_id: id.to_owned(),
                display_name: result
                    .launch_info
                    .as_ref()
                    .map(|info| info.display_name.clone())
                    .unwrap_or_else(|| id.to_owned()),
                available: result.is_success,
                reason: result.error_message,
            });
        }
        entries
    }

    /// 拆分自定义命令：支持带空格的可执行文件用双引号包围，其后整段保留为参数。
    pub fn try_split_command_line(command: &str) -> Option<CommandLineParse> {
        let value = command.trim();
        if value.is_empty() {
            return None;
        }
        if let Some(rest) = value.strip_prefix('"') {
            let closing = rest.find('"')?;
            if closing == 0 {
                return None;
            }
            let executable = &rest[..closing];
            if executable.contains('"') {
                return None;
            }
            let arguments = rest[closing + 1..].trim_start();
            return Some(CommandLineParse {
                executable: executable.to_owned(),
                arguments: arguments.to_owned(),
            });
        }

        let separator = value.find([' ', '\t']).unwrap_or(value.len());
        let executable = &value[..separator];
        if executable.is_empty() {
            return None;
        }
        let arguments = value[separator..].trim_start();
        Some(CommandLineParse {
            executable: executable.to_owned(),
            arguments: arguments.to_owned(),
        })
    }

    fn resolve_in_environment(
        shell: &str,
        custom_command: Option<&str>,
        git_executable_path: Option<&str>,
        working_directory: &Path,
        environment: &HostEnvironment,
    ) -> TerminalLaunchResult {
        let program_files = environment.program_files();
        let system_directory = environment.system_directory();
        match shell {
            TerminalShellIds::POWERSHELL7 => Self::resolve_known(
                shell,
                "PowerShell 7",
                find_program(
                    "pwsh.exe",
                    working_directory,
                    &[program_files.join("PowerShell").join("7").join("pwsh.exe")],
                    environment,
                ),
                "-NoLogo -NoExit",
            ),
            TerminalShellIds::COMMAND_PROMPT => {
                let comspec = environment
                    .var("ComSpec")
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "cmd.exe".to_owned());
                Self::resolve_known(
                    shell,
                    "CMD",
                    find_program(
                        &comspec,
                        working_directory,
                        &[system_directory.join("cmd.exe")],
                        environment,
                    ),
                    "/Q",
                )
            }
            TerminalShellIds::GIT_BASH => Self::resolve_known(
                shell,
                "Git Bash",
                find_git_bash(git_executable_path, working_directory, environment),
                "--login -i",
            ),
            TerminalShellIds::WSL => Self::resolve_known(
                shell,
                "WSL",
                find_program(
                    "wsl.exe",
                    working_directory,
                    &[system_directory.join("wsl.exe")],
                    environment,
                ),
                "",
            ),
            TerminalShellIds::CUSTOM => {
                Self::resolve_custom(custom_command, working_directory, environment)
            }
            _ => Self::resolve_known(
                TerminalShellIds::WINDOWS_POWERSHELL,
                "Windows PowerShell",
                find_program(
                    "powershell.exe",
                    working_directory,
                    &[system_directory
                        .join("WindowsPowerShell")
                        .join("v1.0")
                        .join("powershell.exe")],
                    environment,
                ),
                "-NoExit",
            ),
        }
    }

    fn resolve_custom(
        command: Option<&str>,
        working_directory: &Path,
        environment: &HostEnvironment,
    ) -> TerminalLaunchResult {
        let Some(command) = command.filter(|value| !value.trim().is_empty()) else {
            return TerminalLaunchResult::failure("自定义终端启动命令为空或格式无效。");
        };
        let Some(parts) = Self::try_split_command_line(command) else {
            return TerminalLaunchResult::failure("自定义终端启动命令为空或格式无效。");
        };
        let resolved = find_program(&parts.executable, working_directory, &[], environment);
        if let Some(resolved) = resolved.as_deref() {
            let extension = Path::new(resolved)
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
                let comspec = environment
                    .var("ComSpec")
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "cmd.exe".to_owned());
                let system_directory = environment.system_directory();
                let command_prompt = find_program(
                    &comspec,
                    working_directory,
                    &[system_directory.join("cmd.exe")],
                    environment,
                );
                let resolved_text = resolved.to_owned();
                let batch_arguments = if parts.arguments.is_empty() {
                    format!("/D /Q /K call \"{}\"", resolved_text)
                } else {
                    format!("/D /Q /K call \"{}\" {}", resolved_text, parts.arguments)
                };
                return Self::resolve_known(
                    TerminalShellIds::CUSTOM,
                    "自定义终端",
                    command_prompt,
                    &batch_arguments,
                );
            }
        }
        let executable = resolved.clone();
        Self::resolve_known(
            TerminalShellIds::CUSTOM,
            "自定义终端",
            executable,
            &parts.arguments,
        )
    }

    fn resolve_known<A: AsRef<str>>(
        shell_id: &str,
        display_name: &str,
        executable: Option<String>,
        arguments: A,
    ) -> TerminalLaunchResult {
        match executable {
            Some(executable_path) => TerminalLaunchResult::success(TerminalLaunchInfo {
                shell_id: shell_id.to_owned(),
                display_name: display_name.to_owned(),
                executable_path,
                arguments: arguments.as_ref().to_owned(),
            }),
            None => TerminalLaunchResult::failure(format!(
                "未找到已配置的 {display_name}，终端没有启动，也没有切换到其他 Shell。"
            )),
        }
    }
}

/// 宿主环境快照，便于单元测试脱离真实 PATH/ProgramFiles。
#[derive(Debug, Clone)]
struct HostEnvironment {
    variables: Vec<(OsString, OsString)>,
}

impl HostEnvironment {
    fn from_process() -> Self {
        Self {
            variables: env::vars_os().collect(),
        }
    }

    fn var_os(&self, name: &str) -> Option<&OsString> {
        self.variables
            .iter()
            .find(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    fn var(&self, name: &str) -> Option<String> {
        self.var_os(name)
            .map(|value| value.to_string_lossy().into_owned())
    }

    fn program_files(&self) -> PathBuf {
        if let Some(value) = self.var_os("ProgramFiles") {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
        if let Some(drive) = self.var_os("SystemDrive") {
            return PathBuf::from(drive).join("Program Files");
        }
        PathBuf::from(r"C:\Program Files")
    }

    fn system_directory(&self) -> PathBuf {
        if let Some(root) = self.var_os("SystemRoot").or_else(|| self.var_os("windir")) {
            if !root.is_empty() {
                return PathBuf::from(root).join("System32");
            }
        }
        PathBuf::from(r"C:\Windows\System32")
    }
}

fn find_git_bash(
    configured_git: Option<&str>,
    working_directory: &Path,
    environment: &HostEnvironment,
) -> Option<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let git = match configured_git.filter(|value| !value.trim().is_empty()) {
        Some(configured) => find_program(configured, working_directory, &[], environment),
        None => find_program("git.exe", working_directory, &[], environment),
    };
    if let Some(git) = git {
        if let Some(directory) = Path::new(&git).parent() {
            let name = directory
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            let root = if name == "cmd" || name == "bin" {
                directory.parent().unwrap_or(directory)
            } else {
                directory
            };
            candidates.push(root.join("bin").join("bash.exe"));
            candidates.push(root.join("usr").join("bin").join("bash.exe"));
        }
    }

    let program_files = environment.program_files();
    if !program_files.as_os_str().is_empty() {
        candidates.push(program_files.join("Git").join("bin").join("bash.exe"));
        candidates.push(
            program_files
                .join("Git")
                .join("usr")
                .join("bin")
                .join("bash.exe"),
        );
    }

    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| absolute_existing(&candidate))
        .map(|path| path_to_string(&path))
}

fn find_program(
    program: &str,
    working_directory: &Path,
    preferred_paths: &[PathBuf],
    environment: &HostEnvironment,
) -> Option<String> {
    for preferred in preferred_paths {
        if !preferred.as_os_str().is_empty() && preferred.is_file() {
            if let Some(absolute) = absolute_existing(preferred) {
                return Some(path_to_string(&absolute));
            }
        }
    }

    let expanded = expand_environment_variables(program.trim(), environment);
    if expanded.trim().is_empty() || expanded.contains('\0') {
        return None;
    }
    let candidate_path = Path::new(&expanded);
    let rooted =
        candidate_path.is_absolute() || expanded.starts_with('\\') || expanded.starts_with('/');
    let has_separator = expanded.contains(['\\', '/']);
    if rooted || has_separator {
        let candidate = if rooted {
            PathBuf::from(&expanded)
        } else {
            working_directory.join(&expanded)
        };
        return if candidate.is_file() {
            absolute_existing(&candidate).map(|path| path_to_string(&path))
        } else {
            None
        };
    }

    let extensions: Vec<String> = if candidate_path.extension().is_some() {
        vec![String::new()]
    } else {
        environment
            .var("PATHEXT")
            .unwrap_or_else(|| ".EXE;.CMD;.BAT;.COM".to_owned())
            .split(';')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    let path_value = environment.var("PATH").unwrap_or_default();
    for directory in path_value
        .split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let directory = directory.trim_matches('"');
        for extension in &extensions {
            let candidate = Path::new(directory).join(format!("{expanded}{extension}"));
            if candidate.is_file() {
                if let Some(absolute) = absolute_existing(&candidate) {
                    return Some(path_to_string(&absolute));
                }
            }
        }
    }
    None
}

fn absolute_existing(path: &Path) -> Option<PathBuf> {
    match std::path::absolute(path) {
        Ok(absolute) if absolute.is_file() => Some(absolute),
        _ if path.is_file() => Some(path.to_path_buf()),
        _ => None,
    }
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 模拟 .NET `Environment.ExpandEnvironmentVariables` 的 `%NAME%` 展开。
fn expand_environment_variables(value: &str, environment: &HostEnvironment) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                if let Some(replacement) = environment.var(name) {
                    result.push_str(&replacement);
                    rest = &after[end + 1..];
                    continue;
                }
            }
            result.push('%');
            rest = after;
        } else {
            result.push('%');
            rest = after;
        }
    }
    result.push_str(rest);
    result
}
