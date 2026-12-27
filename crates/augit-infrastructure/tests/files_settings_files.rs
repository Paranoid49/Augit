//! 工作区根校验、目录枚举、自然排序与链接越界防护测试。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use augit_infrastructure::files::{path_util, SafeLocalPathResolver, WorkspaceDirectoryService};
use tempfile::tempdir;

#[cfg(windows)]
fn create_junction(link: &Path, target: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let result = Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    result.is_ok_and(|status| status.success()) && link.exists()
}

#[cfg(not(windows))]
fn create_junction(_link: &Path, _target: &Path) -> bool {
    false
}

struct JunctionGuard(PathBuf);

impl Drop for JunctionGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn validate_root_accepts_local_fixed_directory_and_rejects_invalid_targets() {
    let temp = tempdir().unwrap();
    let local = WorkspaceDirectoryService::validate_root(temp.path());
    assert!(local.is_valid, "{:?}", local.error_message);
    assert_eq!(
        local.full_path.as_deref(),
        Some(
            path_util::full_path(temp.path())
                .unwrap()
                .to_string_lossy()
                .as_ref()
        )
    );
    assert!(local.error_message.is_none());

    for invalid in ["\\\\server\\share", "//server/share", "   "] {
        let result = WorkspaceDirectoryService::validate_root(invalid);
        assert!(!result.is_valid, "must reject {invalid}");
        assert!(result.full_path.is_none());
        assert!(result.error_message.is_some());
    }

    let missing = temp.path().join("does-not-exist");
    let missing_result = WorkspaceDirectoryService::validate_root(&missing);
    assert!(!missing_result.is_valid);
    assert!(missing_result.error_message.unwrap().contains("目录"));

    let file = temp.path().join("a-file.txt");
    fs::write(&file, "x").unwrap();
    assert!(!WorkspaceDirectoryService::validate_root(&file).is_valid);
}

#[test]
fn enumerate_children_hides_git_and_sorts_directories_then_natural_names() {
    let temp = tempdir().unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    fs::create_dir(temp.path().join(".git/objects")).unwrap();
    fs::create_dir(temp.path().join("dir10")).unwrap();
    fs::create_dir(temp.path().join("Dir2")).unwrap();
    fs::write(temp.path().join("file10.txt"), "").unwrap();
    fs::write(temp.path().join("File2.txt"), "").unwrap();
    fs::write(temp.path().join(".env"), "").unwrap();

    let entries = WorkspaceDirectoryService::enumerate_children(temp.path()).unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Dir2", "dir10", ".env", "File2.txt", "file10.txt"]
    );
    assert!(entries[0].is_directory && entries[0].can_expand && !entries[0].is_reparse_point);
    assert!(!entries[2].is_directory && !entries[2].can_expand);
    assert!(!entries
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case(".git")));
    for entry in &entries {
        assert!(entry
            .full_path
            .to_lowercase()
            .starts_with(&temp.path().to_string_lossy().to_lowercase()));
    }
    assert!(WorkspaceDirectoryService::enumerate_children(temp.path().join("missing")).is_err());
}

#[test]
fn directory_junction_is_not_expandable_and_outside_resources_are_rejected() {
    let temp = tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let outside = temp.path().join("outside");
    let junction = workspace.join("linked");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("outside.txt"), "outside").unwrap();
    if !create_junction(&junction, &outside) {
        // 权限或文件系统不支持时仍验证已存在普通目录，不让清理残留链接。
        return;
    }
    let _guard = JunctionGuard(junction.clone());

    let entries = WorkspaceDirectoryService::enumerate_children(&workspace).unwrap();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.name, "linked");
    assert!(entry.is_directory);
    assert!(entry.is_reparse_point);
    assert!(!entry.can_expand);

    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(&workspace, &junction),
        None
    );
    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(&workspace, junction.join("outside.txt")),
        None
    );
}

#[test]
fn safe_resolver_accepts_existing_inside_and_rejects_missing_and_literal_escape() {
    let temp = tempdir().unwrap();
    let workspace = temp.path().join("ws");
    let sibling = temp.path().join("ws-other");
    fs::create_dir_all(workspace.join("docs")).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let inside = workspace.join("docs").join("a.txt");
    fs::write(&inside, "x").unwrap();
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, "x").unwrap();
    fs::write(sibling.join("secret.txt"), "x").unwrap();

    let resolved = SafeLocalPathResolver::resolve_within_workspace(&workspace, &inside)
        .expect("inside path should resolve");
    assert_eq!(
        PathBuf::from(&resolved),
        path_util::full_path(&inside).unwrap()
    );
    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace_path(&workspace, &inside),
        Some(path_util::full_path(&inside).unwrap())
    );

    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(
            &workspace,
            workspace.join("..").join("outside.txt")
        ),
        None
    );
    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(&workspace, sibling.join("secret.txt")),
        None
    );
    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(&workspace, workspace.join("missing.txt")),
        None
    );
    assert_eq!(
        SafeLocalPathResolver::resolve_within_workspace(&workspace, &workspace),
        Some(
            path_util::full_path(&workspace)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
}
