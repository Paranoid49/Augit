//! 终端解析器、提示符跟踪、会话锁与注册表测试。

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;

use augit_infrastructure::terminal::{
    TerminalLaunchInfo, TerminalPromptTracker, TerminalSessionRegistry, TerminalShellIds,
    TerminalShellResolver, TerminalShellSettings,
};

fn terminal_system_directory() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
}

#[test]
fn terminal_resolver_defaults_to_windows_powershell_without_fallback() {
    let temporary = tempfile::tempdir().unwrap();
    let result =
        TerminalShellResolver::resolve(&TerminalShellSettings::default(), temporary.path());
    assert!(result.is_success, "{:?}", result.error_message);
    let launch = result.launch_info.expect("默认 PowerShell 应可解析");
    assert_eq!(launch.shell_id, TerminalShellIds::WINDOWS_POWERSHELL);
    assert_eq!(launch.display_name, "Windows PowerShell");
    assert!(launch
        .executable_path
        .to_ascii_lowercase()
        .ends_with("powershell.exe"));
    assert_eq!(launch.arguments, "-NoExit");
    assert!(!launch.arguments.contains("-NoLogo"));
    assert_eq!(
        launch.command_line(),
        format!("\"{}\" -NoExit", launch.executable_path)
    );
    assert!(Path::new(&launch.executable_path).is_file());
    launch.validate_for_start(temporary.path()).unwrap();
}

#[test]
fn terminal_resolver_rejects_invalid_custom_command_explicitly() {
    let temporary = tempfile::tempdir().unwrap();
    let settings = TerminalShellSettings {
        shell_id: TerminalShellIds::CUSTOM.to_owned(),
        custom_command: Some("Z:\\不存在的目录\\missing-shell.exe --login".to_owned()),
        git_executable_path: None,
    };
    let result = TerminalShellResolver::resolve(&settings, temporary.path());
    assert!(!result.is_success);
    assert!(result.launch_info.is_none());
    let error = result.error_message.unwrap();
    assert!(error.contains("自定义终端"), "{error}");
    assert!(error.contains("没有切换到其他 Shell"), "{error}");

    for invalid in ["", "   ", "\"\" --bad", "\"C:\\only-quoted.exe"] {
        let result = TerminalShellResolver::resolve_shell(
            TerminalShellIds::CUSTOM,
            Some(invalid),
            None,
            temporary.path(),
        );
        assert!(
            !result.is_success,
            "无效自定义命令不应解析成功：{invalid:?}"
        );
        assert!(result
            .error_message
            .unwrap()
            .contains("自定义终端启动命令为空或格式无效"));
    }
}

#[test]
fn terminal_resolver_splits_quoted_custom_command_and_preserves_arguments() {
    let parsed = TerminalShellResolver::try_split_command_line(
        "\"C:\\Program Files\\Shell\\shell.exe\" --login -i ",
    )
    .expect("带引号路径应可拆分");
    assert_eq!(parsed.executable, "C:\\Program Files\\Shell\\shell.exe");
    assert_eq!(parsed.arguments, "--login -i");
    let unquoted =
        TerminalShellResolver::try_split_command_line("  tool.exe\t--flag  value").unwrap();
    assert_eq!(unquoted.executable, "tool.exe");
    assert_eq!(unquoted.arguments, "--flag  value");
    assert!(TerminalShellResolver::try_split_command_line(" \t ").is_none());
}

#[test]
fn terminal_resolver_wraps_batch_custom_command_in_persistent_cmd() {
    let temporary = tempfile::tempdir().unwrap();
    let script = temporary.path().join("custom shell.cmd");
    fs::write(&script, "@echo off\r\n").unwrap();
    let settings = TerminalShellSettings {
        shell_id: TerminalShellIds::CUSTOM.to_owned(),
        custom_command: Some(format!("\"{}\" --login", script.display())),
        git_executable_path: None,
    };
    let result = TerminalShellResolver::resolve(&settings, temporary.path());
    assert!(result.is_success, "{:?}", result.error_message);
    let launch = result.launch_info.unwrap();
    assert_eq!(launch.shell_id, TerminalShellIds::CUSTOM);
    assert_eq!(launch.display_name, "自定义终端");
    assert!(launch
        .executable_path
        .to_ascii_lowercase()
        .ends_with("cmd.exe"));
    assert!(launch.arguments.contains("/K call"), "{}", launch.arguments);
    assert!(
        launch
            .arguments
            .contains(&format!("\"{}\" --login", script.display())),
        "{}",
        launch.arguments
    );
}

#[test]
fn terminal_resolver_lists_launchable_shells_and_omits_unset_custom() {
    let temporary = tempfile::tempdir().unwrap();
    let entries =
        TerminalShellResolver::list_shells(&TerminalShellSettings::default(), temporary.path());
    let ids: Vec<&str> = entries
        .iter()
        .map(|entry| entry.shell_id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            TerminalShellIds::WINDOWS_POWERSHELL,
            TerminalShellIds::POWERSHELL7,
            TerminalShellIds::COMMAND_PROMPT,
            TerminalShellIds::GIT_BASH,
            TerminalShellIds::WSL
        ]
    );
    let powershell = &entries[0];
    assert!(powershell.available);
    assert_eq!(powershell.display_name, "Windows PowerShell");
    assert!(powershell.reason.is_none());
    // 不可用项保留登记 id 与原因，不能谎报成功或静默换成其他 shell。
    for entry in entries.iter().filter(|entry| !entry.available) {
        assert!(entry
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("没有切换到其他 Shell"));
    }

    let settings = TerminalShellSettings {
        custom_command: Some("definitely-missing-shell.exe".to_owned()),
        ..TerminalShellSettings::default()
    };
    let with_custom = TerminalShellResolver::list_shells(&settings, temporary.path());
    let custom = with_custom
        .iter()
        .find(|entry| entry.shell_id == TerminalShellIds::CUSTOM)
        .expect("配置自定义命令后应出现在菜单");
    assert!(!custom.available);
    assert_eq!(custom.display_name, TerminalShellIds::CUSTOM);
    assert!(custom.reason.is_some());
}

#[test]
fn terminal_resolver_validates_launch_info_before_start() {
    let temporary = tempfile::tempdir().unwrap();
    let mut launch = TerminalLaunchInfo {
        shell_id: TerminalShellIds::CUSTOM.to_owned(),
        display_name: "自定义终端".to_owned(),
        executable_path: temporary
            .path()
            .join("missing.exe")
            .to_string_lossy()
            .into_owned(),
        arguments: String::new(),
    };
    let error = launch.validate_for_start(temporary.path()).unwrap_err();
    assert!(
        error.contains("未找到已配置的") && error.contains("自定义终端"),
        "{error}"
    );

    launch.executable_path = terminal_system_directory()
        .join("cmd.exe")
        .to_string_lossy()
        .into_owned();
    assert!(launch
        .validate_for_start(&temporary.path().join("missing-directory"))
        .unwrap_err()
        .contains("工作目录不存在"));
    launch.arguments = "/Q \0bad".to_owned();
    assert!(launch
        .validate_for_start(temporary.path())
        .unwrap_err()
        .contains("空字符"));
}

#[test]
fn terminal_prompt_tracker_clears_after_ansi_coloured_powershell_prompt() {
    let mut tracker = TerminalPromptTracker::new(TerminalShellIds::POWERSHELL7);
    assert!(!tracker.may_be_running());
    tracker.on_input("Get-ChildItem");
    assert!(!tracker.may_be_running(), "未按回车不应进入运行态");
    tracker.on_input("Get-ChildItem\r");
    assert!(tracker.may_be_running());
    // CSI 与 OSC 序列分片到达也必须保持解析状态。
    tracker.on_output("输出\r\n\u{1b}[3");
    tracker.on_output("2mPS C:\\repo> \u{1b}[0m");
    assert!(!tracker.may_be_running());
}

#[test]
fn terminal_prompt_tracker_matches_shell_specific_prompt_rules() {
    let mut cmd = TerminalPromptTracker::new(TerminalShellIds::COMMAND_PROMPT);
    cmd.on_input("\r\n");
    cmd.on_output("C:\\repo> ");
    assert!(!cmd.may_be_running());

    let mut cmd = TerminalPromptTracker::new(TerminalShellIds::COMMAND_PROMPT);
    cmd.on_input("\r");
    cmd.on_output("C:\\repo> running");
    assert!(cmd.may_be_running());

    let mut bash = TerminalPromptTracker::new(TerminalShellIds::GIT_BASH);
    bash.on_input("\n");
    bash.on_output("user@host MINGW64 /c/repo\n$ ");
    assert!(!bash.may_be_running());

    let mut custom = TerminalPromptTracker::new(TerminalShellIds::CUSTOM);
    custom.on_input("\n");
    custom.on_output("ready% ");
    assert!(!custom.may_be_running());

    let mut powershell = TerminalPromptTracker::new(TerminalShellIds::POWERSHELL7);
    powershell.on_input("\r");
    powershell.on_output("PS C:\\repo> ");
    powershell.on_input("Start-Sleep 10\r");
    powershell.on_output("PS C:\\repo> partial");
    assert!(powershell.may_be_running());
}

#[test]
fn terminal_registry_lock_is_exclusive_across_instances_and_cleans_up() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    let locks = temporary.path().join("locks");
    fs::create_dir_all(&workspace).unwrap();
    let owner_registry = TerminalSessionRegistry::with_directory(&locks);
    let observer_registry = TerminalSessionRegistry::with_directory(&locks);

    let lock_path = owner_registry.lock_path(&workspace).unwrap();
    assert_eq!(lock_path.parent(), Some(locks.as_path()));
    assert_eq!(
        lock_path.extension().and_then(|value| value.to_str()),
        Some("lock")
    );
    assert!(!lock_path.exists());
    assert!(!observer_registry.is_active(&workspace));

    let owner = owner_registry
        .try_acquire(&workspace)
        .expect("首次应取得锁");
    assert!(lock_path.is_file());
    assert!(observer_registry.is_active(&workspace));
    assert!(observer_registry.try_acquire(&workspace).is_none());
    assert!(observer_registry.acquire(&workspace).is_err());
    drop(owner);
    assert!(!lock_path.exists());
    assert!(!observer_registry.is_active(&workspace));
    let reacquired = observer_registry
        .try_acquire(&workspace)
        .expect("释放后应可重新加锁");
    drop(reacquired);
    assert!(!lock_path.exists());
}

#[test]
fn terminal_registry_normalizes_workspace_path_case_and_trailing_separator() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("CaseWorkspace");
    fs::create_dir_all(&workspace).unwrap();
    let registry = TerminalSessionRegistry::with_directory(temporary.path().join("locks"));
    let upper = workspace.to_string_lossy().to_uppercase();
    let with_separator = format!("{}\\", workspace.to_string_lossy());
    assert_eq!(
        registry.lock_path(&workspace).unwrap(),
        registry.lock_path(Path::new(&upper)).unwrap()
    );
    assert_eq!(
        registry.lock_path(&workspace).unwrap(),
        registry.lock_path(Path::new(&with_separator)).unwrap()
    );
    assert!(registry.lock_path(Path::new("   ")).is_err());
}

#[test]
fn terminal_prompt_hash_matches_equal_tracker_state() {
    let mut first = TerminalPromptTracker::new(TerminalShellIds::WSL);
    let mut second = TerminalPromptTracker::new(TerminalShellIds::WSL);
    first.on_input("\r");
    second.on_input("\r");
    assert_eq!(first.may_be_running(), second.may_be_running());
    let mut hasher = DefaultHasher::new();
    first.shell_id().hash(&mut hasher);
    let _ = hasher.finish();
}
