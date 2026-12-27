//! 新版 Augit.exe 的 `--apply-update` 模式。
//!
//! 正在运行的主程序无法覆盖自身：主程序退出前启动暂存目录里的新版本，由它等待旧进程退出、
//! 备份旧目录、复制新文件、验证新进程出现窗口并重启。此模式必须先于任何窗口或 WebView2 初始化。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use crate::options::{full_path, local_app_data_dir};

const APPLY_SWITCH: &str = "--apply-update";
const PARENT_EXIT_TIMEOUT_MILLISECONDS: u32 = 90_000;

/// 是否以更新应用器模式启动。
pub fn is_update_invocation(arguments: &[String]) -> bool {
    arguments.iter().any(|argument| argument == APPLY_SWITCH)
}

/// 解析出的更新器参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArguments {
    pub parent_process_id: i32,
    pub target: String,
}

impl UpdateArguments {
    /// 与 C# 相同：未知参数忽略；`--parent-pid` 必须是正整数，`--target` 必须非空。
    pub fn parse(arguments: &[String]) -> Result<Self, String> {
        let mut parent_process_id = 0_i32;
        let mut target: Option<String> = None;
        let mut index = 0;
        while index < arguments.len() {
            match arguments[index].as_str() {
                "--parent-pid" => {
                    index += 1;
                    let Some(value) = arguments.get(index) else {
                        return Err("无效的 --parent-pid。".to_owned());
                    };
                    parent_process_id = value
                        .trim()
                        .parse::<i32>()
                        .ok()
                        .filter(|pid| *pid > 0)
                        .ok_or_else(|| "无效的 --parent-pid。".to_owned())?;
                }
                "--target" => {
                    index += 1;
                    let Some(value) = arguments.get(index) else {
                        return Err("无效的 --target。".to_owned());
                    };
                    if value.trim().is_empty() {
                        return Err("无效的 --target。".to_owned());
                    }
                    target = Some(value.clone());
                }
                _ => {}
            }
            index += 1;
        }
        let target = target
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "缺少 --target。".to_owned())?;
        Ok(Self {
            parent_process_id,
            target,
        })
    }
}

/// 更新器入口：返回进程退出码（0 成功，1 应用失败并已尝试恢复旧版本，2 参数无效）。
pub fn run(arguments: &[String]) -> i32 {
    let parsed = match UpdateArguments::parse(arguments) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let staging = application_staging_directory();
    log_message(&format!(
        "update mode start staging={} target={}",
        staging.display(),
        parsed.target
    ));
    let result = wait_for_parent(parsed.parent_process_id).and_then(|_| apply(&parsed, &staging));
    match result {
        Ok(()) => 0,
        Err(message) => {
            log_message(&format!("update failed: {message}"));
            show_failure(&message);
            try_restart_old(&parsed);
            1
        }
    }
}

fn application_staging_directory() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

fn normalize_directory(path: &Path) -> Result<String, String> {
    let full = full_path(path);
    let text = full.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    Ok(trimmed.to_owned())
}

fn is_root_directory(normalized: &str) -> bool {
    if normalized.is_empty() {
        return true;
    }
    let path = Path::new(normalized);
    path.parent().is_none() || normalized.ends_with(':')
}

fn is_subdirectory(child: &str, parent: &str) -> bool {
    let child_lower = child.to_lowercase();
    let parent_lower = parent.to_lowercase();
    child_lower.starts_with(&format!("{parent_lower}\\"))
        || child_lower.starts_with(&format!("{parent_lower}/"))
}

fn apply(arguments: &UpdateArguments, staging_directory: &Path) -> Result<(), String> {
    let target = normalize_directory(Path::new(&arguments.target))?;
    let staging = normalize_directory(staging_directory)?;
    if target.eq_ignore_ascii_case(&staging) {
        return Err("更新暂存目录不能与安装目录相同。".to_owned());
    }
    if is_subdirectory(&staging, &target) {
        return Err("安装目录不能包含更新暂存目录。".to_owned());
    }
    if is_root_directory(&target) {
        return Err("更新目标不能是磁盘根目录。".to_owned());
    }
    let target_path = PathBuf::from(&target);
    let staging_path = PathBuf::from(&staging);
    let target_executable = target_path.join("Augit.exe");
    if !target_executable.is_file() {
        return Err(format!("目标目录缺少 Augit.exe：{target}"));
    }
    if !staging_path.join("Augit.exe").is_file() {
        return Err("暂存目录缺少 Augit.exe。".to_owned());
    }
    if target_path.join(".git").is_dir() {
        return Err("目标目录看起来是源码目录，不执行便携版更新。".to_owned());
    }

    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%3f").to_string();
    let backup = PathBuf::from(format!("{target}.update-backup-{stamp}"));
    if backup.exists() {
        return Err(format!("更新备份目录已存在：{}", backup.display()));
    }

    log_message(&format!("moving target to backup {}", backup.display()));
    move_directory_with_retry(&target_path, &backup)?;
    let copy_result = (|| -> Result<(), String> {
        fs::create_dir_all(&target_path).map_err(|error| format!("重建安装目录失败：{error}"))?;
        copy_directory(&staging_path, &target_path)?;
        log_message(&format!(
            "starting updated app {}",
            target_executable.display()
        ));
        start_and_verify(&target_executable, &target_path)?;
        try_delete_directory(&backup);
        Ok(())
    })();
    if let Err(error) = copy_result {
        log_message("new version failed; rolling back");
        try_delete_directory(&target_path);
        if backup.is_dir() {
            let _ = fs::rename(&backup, &target_path);
        }
        return Err(error);
    }
    log_message("update applied; backup removed");
    Ok(())
}

fn move_directory_with_retry(source: &Path, destination: &Path) -> Result<(), String> {
    let mut last_error = None;
    for _ in 0..20 {
        match fs::rename(source, destination) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(match last_error {
        Some(error) => format!("移动旧程序目录失败：{error}"),
        None => "移动旧程序目录失败。".to_owned(),
    })
}

fn copy_directory(source: &Path, destination: &Path) -> Result<(), String> {
    let entries = fs::read_dir(source)
        .map_err(|error| format!("读取暂存目录失败（{}）：{error}", source.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取 {} 类型失败：{error}", path.display()))?;
        if file_type.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|error| format!("创建 {} 失败：{error}", target.display()))?;
            copy_directory(&path, &target)?;
        } else if file_type.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;
            }
            fs::copy(&path, &target).map_err(|error| {
                format!(
                    "复制 {} 到 {} 失败：{error}",
                    path.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

fn try_delete_directory(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

fn start_and_verify(executable: &Path, working_directory: &Path) -> Result<(), String> {
    let mut child = Command::new(executable)
        .current_dir(working_directory)
        .spawn()
        .map_err(|error| format!("启动更新后的 Augit 失败：{error}"))?;
    let pid = child.id();
    for _ in 0..40 {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!(
                    "更新后的 Augit 启动失败，退出码 {}。",
                    status.code().unwrap_or(-1)
                ));
            }
            Ok(None) => {}
            Err(error) => return Err(format!("查询更新后的 Augit 状态失败：{error}")),
        }
        if has_visible_window(pid) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    kill_process_tree(&mut child);
    Err("更新后的 Augit 在 10 秒内没有显示窗口。".to_owned())
}

fn kill_process_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
fn has_visible_window(pid: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut window_pid = 0_u32;
        GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        if window_pid == search.pid && IsWindowVisible(hwnd).as_bool() {
            search.found = true;
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }

    let mut search = Search { pid, found: false };
    unsafe {
        let _ = EnumWindows(
            Some(callback),
            LPARAM((&mut search as *mut Search) as isize),
        );
    }
    search.found
}

#[cfg(not(windows))]
fn has_visible_window(_pid: u32) -> bool {
    false
}

fn wait_for_parent(parent_process_id: i32) -> Result<(), String> {
    if parent_process_id <= 0 {
        return Err("缺少有效的父进程 PID。".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
        };
        const SYNCHRONIZE_ACCESS: PROCESS_ACCESS_RIGHTS = PROCESS_ACCESS_RIGHTS(0x0010_0000);
        unsafe {
            let Ok(handle) = OpenProcess(SYNCHRONIZE_ACCESS, false, parent_process_id as u32)
            else {
                // 进程已经退出（或 PID 不存在）正是正常情况。
                return Ok(());
            };
            let wait = WaitForSingleObject(handle, PARENT_EXIT_TIMEOUT_MILLISECONDS);
            let _ = CloseHandle(handle);
            if wait == WAIT_OBJECT_0 {
                Ok(())
            } else if wait == WAIT_TIMEOUT {
                Err("等待旧 Augit 退出超时。".to_owned())
            } else {
                Err("等待旧 Augit 退出失败。".to_owned())
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = parent_process_id;
        Err("仅支持 Windows。".to_owned())
    }
}

fn try_restart_old(arguments: &UpdateArguments) {
    let Ok(target) = normalize_directory(Path::new(&arguments.target)) else {
        return;
    };
    let executable = PathBuf::from(&target).join("Augit.exe");
    if executable.is_file() {
        if let Err(error) = Command::new(&executable).current_dir(&target).spawn() {
            log_message(&format!("restart old failed: {error}"));
        }
    }
}

fn log_message(message: &str) {
    let directory = local_app_data_dir().join("Augit").join("logs");
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    let line = format!(
        "{} {message}\r\n",
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, false)
    );
    let path = directory.join("update.log");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(line.as_bytes())
        });
}

#[cfg(windows)]
fn show_failure(message: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let text: Vec<u16> = format!("Augit 更新失败，已尝试恢复旧版本。\n\n{message}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let caption: Vec<u16> = "Augit Update"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR::from_raw(text.as_ptr()),
            PCWSTR::from_raw(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_failure(_message: &str) {}

/// 测试辅助：校验更新目录关系的纯函数。
#[cfg(test)]
fn validate_directory_relationship(target: &Path, staging: &Path) -> Result<(), String> {
    let target_norm = normalize_directory(target)?;
    let staging_norm = normalize_directory(staging)?;
    if target_norm.eq_ignore_ascii_case(&staging_norm) {
        return Err("same".to_owned());
    }
    if is_subdirectory(&staging_norm, &target_norm) {
        return Err("nested".to_owned());
    }
    if is_root_directory(&target_norm) {
        return Err("root".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn detects_update_switch_anywhere() {
        assert!(is_update_invocation(&strings(&["--apply-update"])));
        assert!(is_update_invocation(&strings(&[
            "--foo",
            "--apply-update",
            "--bar"
        ])));
        assert!(!is_update_invocation(&strings(&["--apply-updates"])));
        assert!(!is_update_invocation(&strings(&[] as &[&str])));
    }

    #[test]
    fn parses_parent_and_target_ignoring_unknown_switches() {
        let parsed = UpdateArguments::parse(&strings(&[
            "--apply-update",
            "--parent-pid",
            "4321",
            "--other",
            "--target",
            r"D:\Apps\Augit",
        ]))
        .expect("合法参数");
        assert_eq!(parsed.parent_process_id, 4321);
        assert_eq!(parsed.target, r"D:\Apps\Augit");
    }

    #[test]
    fn missing_or_invalid_arguments_are_rejected() {
        assert_eq!(
            UpdateArguments::parse(&strings(&["--parent-pid", "1"])).unwrap_err(),
            "缺少 --target。"
        );
        assert!(UpdateArguments::parse(&strings(&["--target", r"D:\Augit"])).is_ok());
        assert_eq!(
            UpdateArguments::parse(&strings(&["--parent-pid", "0", "--target", "x"])).unwrap_err(),
            "无效的 --parent-pid。"
        );
        assert_eq!(
            UpdateArguments::parse(&strings(&["--parent-pid"])).unwrap_err(),
            "无效的 --parent-pid。"
        );
        assert_eq!(
            UpdateArguments::parse(&strings(&["--target", "  "])).unwrap_err(),
            "无效的 --target。"
        );
        assert_eq!(
            UpdateArguments::parse(&strings(&["--parent-pid", "8"])).unwrap_err(),
            "缺少 --target。"
        );
    }

    #[test]
    fn directory_relationship_guards_root_and_nesting() {
        assert_eq!(
            validate_directory_relationship(Path::new(r"D:\App"), Path::new(r"d:\app\"))
                .unwrap_err(),
            "same"
        );
        assert_eq!(
            validate_directory_relationship(Path::new(r"D:\App"), Path::new(r"D:\App\staging"))
                .unwrap_err(),
            "nested"
        );
        assert_eq!(
            validate_directory_relationship(Path::new(r"D:\"), Path::new(r"E:\staging"))
                .unwrap_err(),
            "root"
        );
        assert!(
            validate_directory_relationship(Path::new(r"D:\App"), Path::new(r"E:\staging")).is_ok()
        );
    }
}
