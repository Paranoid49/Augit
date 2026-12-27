//! Windows 互操作测试：剪贴板往返、启动规格、回收站失败语义与单实例登记。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use augit_infrastructure::files::path_util;
use augit_infrastructure::interop::{
    create_augit_workspace_start_info, create_explorer_start_info, create_terminal_start_info,
    launch_spec, registry_name, ClipboardText, ExternalProgramLauncher, LaunchSpec,
    WindowsRecycleBin, WorkspaceInstanceCoordinator, WorkspaceWindowRegistry,
};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

struct ClipboardRestore {
    original: Option<String>,
}

impl Drop for ClipboardRestore {
    fn drop(&mut self) {
        if let Some(original) = &self.original {
            for _ in 0..8 {
                if ClipboardText::try_set_text(original).is_success {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
        }
    }
}

fn write_clipboard_with_retry(text: &str) -> augit_infrastructure::interop::ClipboardWriteResult {
    let mut result = ClipboardText::try_set_text(text);
    for _ in 0..8 {
        if result.is_success {
            return result;
        }
        thread::sleep(Duration::from_millis(30));
        result = ClipboardText::try_set_text(text);
    }
    result
}

fn read_clipboard_until(expected: &str) -> Option<String> {
    let mut actual = ClipboardText::try_get_text();
    for _ in 0..12 {
        if actual.as_deref() == Some(expected) {
            return actual;
        }
        thread::sleep(Duration::from_millis(40));
        actual = ClipboardText::try_get_text();
    }
    actual
}

#[test]
fn clipboard_roundtrips_unicode_long_text_and_rejects_empty() {
    let _lock = CLIPBOARD_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = ClipboardRestore {
        original: ClipboardText::try_get_text(),
    };

    let text = format!("Augit 剪贴板验证 中文与🙂混排 {}", std::process::id());
    let result = write_clipboard_with_retry(&text);
    assert!(result.is_success, "{:?}", result.error_message);
    assert_eq!(read_clipboard_until(&text).as_deref(), Some(text.as_str()));

    let empty = ClipboardText::try_set_text("");
    assert!(!empty.is_success);
    assert!(empty
        .error_message
        .as_deref()
        .is_some_and(|message| !message.is_empty()));

    let long = format!("{}end", "字".repeat(5000));
    let result = write_clipboard_with_retry(&long);
    assert!(result.is_success, "{:?}", result.error_message);
    assert_eq!(read_clipboard_until(&long).as_deref(), Some(long.as_str()));
}

#[test]
fn external_launcher_specs_match_products_and_reject_unsupported_uri_schemes() {
    let temp = tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let nested = workspace.join("src");
    fs::create_dir_all(&nested).unwrap();
    let file = nested.join("Main.cs");
    fs::write(&file, "class Main {}").unwrap();
    let full_file = path_util::full_path(&file)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let full_nested = path_util::full_path(&nested)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let full_workspace = path_util::full_path(&workspace)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let file_reveal = create_explorer_start_info(&file).unwrap();
    assert_eq!(file_reveal.file_name, PathBuf::from("explorer.exe"));
    assert_eq!(file_reveal.arguments, vec![format!("/select,{full_file}")]);
    assert!(file_reveal.working_directory.is_none());
    assert!(file_reveal.use_shell_execute);

    let directory_reveal = create_explorer_start_info(&workspace).unwrap();
    assert_eq!(directory_reveal.arguments, vec![full_workspace.clone()]);

    let terminal_from_file = create_terminal_start_info(&file).unwrap();
    assert_eq!(
        terminal_from_file.file_name,
        PathBuf::from("powershell.exe")
    );
    assert_eq!(terminal_from_file.arguments, vec!["-NoExit"]);
    assert_eq!(
        terminal_from_file.working_directory,
        Some(PathBuf::from(&full_nested))
    );
    assert!(terminal_from_file.use_shell_execute);

    let terminal_from_directory = create_terminal_start_info(&workspace).unwrap();
    assert_eq!(
        terminal_from_directory.working_directory,
        Some(PathBuf::from(&full_workspace))
    );

    let executable = temp.path().join("Augit.exe");
    let full_executable = path_util::full_path(&executable).unwrap();
    let new_window = create_augit_workspace_start_info(&executable, &workspace).unwrap();
    assert_eq!(new_window.file_name, full_executable);
    assert_eq!(
        new_window.arguments,
        vec!["--workspace".to_owned(), full_workspace.clone()]
    );
    assert_eq!(
        new_window.working_directory,
        Some(PathBuf::from(&full_workspace))
    );
    assert!(new_window.use_shell_execute);

    for uri in [
        "ftp://example.com/file",
        "javascript:alert(1)",
        "file:///C:/Windows/win.ini",
        "not a uri",
        "http://",
    ] {
        let result = ExternalProgramLauncher::open_uri_with_default_application(uri);
        assert!(!result.is_success, "must reject {uri}");
        assert_eq!(
            result.error_message.as_deref(),
            Some("此链接协议不受支持。")
        );
    }

    // 真实调用 ShellExecuteW，但目标不存在，只验证 Win32 失败被转换为稳定结果。
    let failed_launch = launch_spec(&LaunchSpec {
        file_name: temp.path().join("missing-program.exe"),
        arguments: Vec::new(),
        working_directory: Some(temp.path().to_path_buf()),
        use_shell_execute: true,
    });
    assert!(!failed_launch.is_success);
    assert_eq!(
        failed_launch.error_message.as_deref(),
        Some("无法启动外部程序，请检查系统关联和权限。")
    );
}

#[test]
fn recycle_bin_reports_invalid_and_missing_paths_without_touching_disk() {
    let temp = tempdir().unwrap();
    let missing = temp.path().join("gone.txt");
    let result = WindowsRecycleBin::move_to_recycle_bin(&missing);
    assert!(!result.is_success);
    assert_eq!(
        result.error_message.as_deref(),
        Some("待删除文件已经不存在，请刷新后重试。")
    );
    let blank = WindowsRecycleBin::move_to_recycle_bin(Path::new("   "));
    assert!(!blank.is_success);
    assert_eq!(blank.error_message.as_deref(), Some("待删除路径无效。"));

    // 已存在文件未被调用，仅确认别名可达。
    let existing = temp.path().join("kept.txt");
    fs::write(&existing, "keep").unwrap();
    assert!(existing.exists());
    let _ = augit_infrastructure::interop::move_to_recycle_bin;
}

#[test]
fn workspace_registry_name_matches_sha256_and_activation_ignores_invalid_handles() {
    // 与 C# Shell 及外壳 host::registry 的固定向量保持一致，保证跨模块单实例登记可互通。
    assert_eq!(
        registry_name(Path::new(r"D:\repo\sample")),
        "Augit.Shell.076FA82BD6CFA5BAE49AC664287640E0"
    );
    assert_eq!(
        registry_name(Path::new("D:\\repo\\说明")),
        "Augit.Shell.95A5F64E4D665FA743ECCABFBD984403"
    );
    let temp = tempdir().unwrap();
    let root = temp.path().join("Workspace");
    fs::create_dir_all(&root).unwrap();
    let full = path_util::full_path(&root).unwrap();
    let digest = Sha256::digest(full.to_string_lossy().to_lowercase().as_bytes());
    let expected = format!("Augit.Shell.{}", hex::encode_upper(&digest[..16]));
    assert_eq!(registry_name(&root), expected);
    assert_eq!(
        registry_name(Path::new(&root.to_string_lossy().to_uppercase())),
        expected
    );
    let other = temp.path().join("Other");
    assert_ne!(registry_name(&other), expected);

    let _registration = WorkspaceWindowRegistry::register(0, &root).expect("share memory");
    assert!(
        !WorkspaceWindowRegistry::try_activate(&root),
        "零句柄不得激活"
    );
    let registration = WorkspaceWindowRegistry::register(0x1234, &root);
    assert!(registration.is_some());
    assert!(
        !WorkspaceInstanceCoordinator::try_activate(&root),
        "无效窗口句柄不得激活"
    );
    assert!(!augit_infrastructure::interop::try_activate(&root));
    drop(registration);
    assert!(!WorkspaceWindowRegistry::try_activate(&root));
}
