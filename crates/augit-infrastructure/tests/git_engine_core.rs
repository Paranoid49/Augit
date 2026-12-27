//! Git 基础设施基础契约：运行器、定位、仓库、状态、监听、Diff 与提交。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use augit_core::git::{
    GitChangeGroup, GitChangeKind, GitChangedFile, GitCommitMessageSource, GitCommitRequest,
    GitDiffContentStatus, GitDiffOptions, GitLineEndings, GitOperationFailureKind,
    GitOperationKind, GitRepositoryKind, GitRepositorySnapshot, GitRuntimeInfo, GitRuntimeStatus,
    GitStatusSnapshot,
};
use augit_infrastructure::git::{
    parse_status, sanitize_output, GitCancelToken, GitCommandMode, GitCommandRunner,
    GitCommitService, GitDiffService, GitExecutableLocator, GitMetadataWatcher,
    GitRepositoryService, GitStatusService, NoCancellation,
};
use tempfile::TempDir;

fn runtime() -> GitRuntimeInfo {
    let runtime = GitExecutableLocator::new().resolve(None, &NoCancellation);
    assert!(runtime.is_available(), "{:?}", runtime.unavailable_reason);
    runtime
}

fn executable() -> String {
    runtime().executable().unwrap().to_owned()
}

fn run_git(root: &Path, arguments: &[&str]) -> augit_infrastructure::git::GitCommandResult {
    let runner = GitCommandRunner::new();
    runner.run(
        &executable(),
        &root.to_string_lossy(),
        arguments,
        GitCommandMode::LocalWrite,
        &NoCancellation,
    )
}

fn git_ok(root: &Path, arguments: &[&str]) -> String {
    let result = run_git(root, arguments);
    assert!(
        result.is_success(),
        "git {:?} 失败: {}",
        arguments,
        result.error_message
    );
    result.standard_output
}

struct Repo {
    _directory: TempDir,
    root: String,
    runtime: GitRuntimeInfo,
    snapshot: GitRepositorySnapshot,
}

fn new_repo() -> Repo {
    let directory = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let root = directory.path().to_string_lossy().into_owned();
    let initialized = GitRepositoryService::new(runtime.clone())
        .unwrap()
        .initialize(&root, &NoCancellation);
    assert!(initialized.is_success, "{:?}", initialized.error_message);
    let repo_root = Path::new(&root);
    git_ok(repo_root, &["config", "user.name", "Augit Tests"]);
    git_ok(
        repo_root,
        &["config", "user.email", "augit-tests@example.invalid"],
    );
    Repo {
        _directory: directory,
        root,
        runtime,
        snapshot: initialized.repository.unwrap(),
    }
}

fn write_file(root: &Path, relative_path: &str, content: &str) {
    let path = root.join(relative_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_file(root: &Path, relative_path: &str, content: &str, message: &str) -> String {
    write_file(root, relative_path, content);
    git_ok(root, &["add", "--", relative_path]);
    git_ok(root, &["commit", "-m", message]);
    git_ok(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

#[test]
fn git_runner_bounds_output_keeps_draining_and_sanitizes_failed_stdout() {
    let runtime = runtime();
    let directory = tempfile::tempdir().unwrap();
    let runner = GitCommandRunner::with_limits(Duration::from_secs(30), 8);
    let result = runner.run(
        runtime.executable().unwrap(),
        &directory.path().to_string_lossy(),
        &["--version"],
        GitCommandMode::LocalQuery,
        &NoCancellation,
    );
    assert!(result.is_success(), "{}", result.error_message);
    assert_eq!(result.standard_output.len(), 8);
    assert!(result.is_output_truncated);

    let failed = GitCommandRunner::new().run(
        "cmd.exe",
        &directory.path().to_string_lossy(),
        &[
            "/d",
            "/c",
            "echo https://alice:secret@example.invalid/repo.git & exit /b 1",
        ],
        GitCommandMode::Network,
        &NoCancellation,
    );
    assert!(!failed.is_success());
    assert!(!failed.error_message.contains("secret"));
    assert!(
        failed.error_message.contains("https://***@example.invalid"),
        "{}",
        failed.error_message
    );
}

#[test]
fn git_runner_local_query_timeout_and_write_cancellation_stop_processes() {
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path().to_string_lossy().into_owned();
    let runner = GitCommandRunner::with_limits(Duration::from_millis(120), 1024);
    let timed_out = runner.run(
        "cmd.exe",
        &cwd,
        &["/d", "/c", "ping 127.0.0.1 -n 10 >nul"],
        GitCommandMode::LocalQuery,
        &NoCancellation,
    );
    assert_eq!(timed_out.failure_kind, GitOperationFailureKind::TimedOut);
    assert!(!timed_out.is_success());

    let token = GitCancelToken::new();
    let cancel = token.clone();
    let write_runner = GitCommandRunner::new();
    let cwd_for_thread = cwd.clone();
    let handle = thread::spawn(move || {
        write_runner.run(
            "cmd.exe",
            &cwd_for_thread,
            &["/d", "/c", "ping 127.0.0.1 -n 30 >nul"],
            GitCommandMode::LocalWrite,
            &cancel,
        )
    });
    thread::sleep(Duration::from_millis(250));
    token.cancel();
    let cancelled = handle.join().unwrap();
    assert_eq!(cancelled.failure_kind, GitOperationFailureKind::Cancelled);
    assert_eq!(cancelled.error_message, "Git 操作已取消。");
}

#[test]
fn git_runner_classifies_interactive_input_without_leaking_command() {
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path().to_string_lossy().into_owned();
    let runner = GitCommandRunner::new();
    let credentials = runner.run(
        "cmd.exe",
        &cwd,
        &[
            "/d",
            "/c",
            "echo fatal: could not read Username because terminal prompts disabled 1>&2 & exit /b 1",
        ],
        GitCommandMode::Network,
        &NoCancellation,
    );
    assert_eq!(
        credentials.failure_kind,
        GitOperationFailureKind::InteractiveInputRequired
    );
    assert_eq!(
        credentials.error_message,
        "Git 需要认证凭据，图形操作已停止。"
    );
    let generic = runner.run(
        "cmd.exe",
        &cwd,
        &[
            "/d",
            "/c",
            "echo fatal: terminal prompts disabled 1>&2 & exit /b 1",
        ],
        GitCommandMode::Network,
        &NoCancellation,
    );
    assert_eq!(
        generic.failure_kind,
        GitOperationFailureKind::InteractiveInputRequired
    );
    assert_eq!(generic.error_message, "Git 需要交互输入，图形操作已停止。");
    assert!(!generic.error_message.to_lowercase().contains("cmd.exe"));
}

#[test]
fn git_runner_cancellation_kills_reparented_msys_hook_descendants() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    commit_file(root, "base.txt", "base\n", "test: base");
    let hooks = root.join(".git").join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    fs::write(
        hooks.join("pre-commit"),
        "#!/bin/sh\necho started > hook-started.txt\nsleep 20\n",
    )
    .unwrap();
    write_file(root, "hooked.txt", "hooked\n");
    let token = GitCancelToken::new();
    let cancel = token.clone();
    let snapshot = repo.snapshot.clone();
    let runtime = repo.runtime.clone();
    let handle = thread::spawn(move || {
        GitCommitService::new(runtime).unwrap().commit(
            &snapshot,
            &GitCommitRequest::new(vec!["hooked.txt".to_owned()], "test: hooked"),
            &cancel,
        )
    });
    let marker = root.join("hook-started.txt");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !marker.exists() && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(marker.exists(), "hook 应实际开始执行");
    thread::sleep(Duration::from_millis(100));
    let started = std::time::Instant::now();
    token.cancel();
    let result = handle.join().unwrap();
    assert_eq!(result.failure_kind, GitOperationFailureKind::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "取消应立即终止含 MSYS sleep 后代的整棵进程树，实际耗时 {:?}",
        started.elapsed()
    );
}

#[test]
fn git_sanitizer_hides_url_and_named_secrets() {
    let output = "https://alice:secret@example.com/repo.git access_token=abc Authorization: Bearer xyz password: pass";
    assert_eq!(
        sanitize_output(Some(output)),
        "https://***@example.com/repo.git access_token=*** Authorization: *** password: ***"
    );
    assert_eq!(sanitize_output(Some("   ")), "");
    assert_eq!(sanitize_output(None), "");
}

#[test]
fn git_locator_prefers_configured_path_and_rejects_missing_without_fallback() {
    let locator = GitExecutableLocator::new();
    let system = locator.resolve(None, &NoCancellation);
    assert!(system.is_available());
    assert!(Path::new(system.executable_path.as_deref().unwrap()).is_absolute());
    assert!(system.version.unwrap() >= augit_core::git::GitVersion::MINIMUM_SUPPORTED);

    let configured = locator.resolve(system.executable_path.as_deref(), &NoCancellation);
    assert!(configured.is_available());
    assert_eq!(configured.executable_path, system.executable_path);

    let directory = tempfile::tempdir().unwrap();
    let missing = directory
        .path()
        .join("missing-git.exe")
        .to_string_lossy()
        .into_owned();
    let invalid = locator.resolve(Some(&missing), &NoCancellation);
    assert_eq!(invalid.status, GitRuntimeStatus::InvalidConfiguredPath);
    assert!(!invalid.is_available());
    assert_eq!(invalid.executable_path.as_deref(), Some(missing.as_str()));
    // 配置变化后下一次解析不能返回旧的成功缓存。
    let restored = locator.resolve(None, &NoCancellation);
    assert!(restored.is_available());
}

#[test]
fn git_repository_inspect_handles_nested_separate_git_dir_bare_and_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let service = GitRepositoryService::new(runtime.clone()).unwrap();
    let base = directory.path();

    let root = base.join("工作区 空格");
    let metadata = base.join("独立 元数据");
    fs::create_dir_all(&root).unwrap();
    git_ok(
        &root,
        &["init", "--separate-git-dir", &metadata.to_string_lossy()],
    );
    let nested = root.join("子目录");
    fs::create_dir_all(&nested).unwrap();
    let inspected = service.inspect(&nested.to_string_lossy(), &NoCancellation);
    assert!(inspected.is_success, "{:?}", inspected.error_message);
    let snapshot = inspected.repository.unwrap();
    assert_eq!(snapshot.kind, GitRepositoryKind::WorkingTree);
    // Windows 可能把临时目录的 8.3 短名与 Git 返回的账户长名视为同一路径；比较真实路径。
    assert_eq!(
        fs::canonicalize(snapshot.repository_root.as_deref().unwrap()).unwrap(),
        fs::canonicalize(&root).unwrap()
    );
    assert_eq!(snapshot.workspace_path, nested.to_string_lossy());
    assert!(snapshot
        .git_directory
        .as_deref()
        .unwrap()
        .ends_with("独立 元数据"));
    assert_eq!(snapshot.git_directory, snapshot.git_common_directory);

    let bare = base.join("bare.git");
    fs::create_dir_all(&bare).unwrap();
    git_ok(&bare, &["init", "--bare"]);
    let bare_result = service.inspect(&bare.to_string_lossy(), &NoCancellation);
    assert!(bare_result.is_success, "{:?}", bare_result.error_message);
    let bare_snapshot = bare_result.repository.unwrap();
    assert_eq!(bare_snapshot.kind, GitRepositoryKind::BareRepository);
    assert!(bare_snapshot.repository_root.is_none());

    let primary = base.join("primary");
    fs::create_dir_all(&primary).unwrap();
    assert!(
        service
            .initialize(&primary.to_string_lossy(), &NoCancellation)
            .is_success
    );
    git_ok(&primary, &["config", "user.name", "Augit Tests"]);
    git_ok(
        &primary,
        &["config", "user.email", "augit-tests@example.invalid"],
    );
    commit_file(&primary, "readme.txt", "内容\n", "test: initial");
    let linked = base.join("linked");
    git_ok(
        &primary,
        &["worktree", "add", "-b", "linked", &linked.to_string_lossy()],
    );
    let linked_result = service.inspect(&linked.to_string_lossy(), &NoCancellation);
    assert!(
        linked_result.is_success,
        "{:?}",
        linked_result.error_message
    );
    let linked_snapshot = linked_result.repository.unwrap();
    // Windows 可能把临时目录的 8.3 短名与 Git 返回的账户长名视为同一路径；比较真实路径。
    assert_eq!(
        fs::canonicalize(linked_snapshot.repository_root.as_deref().unwrap()).unwrap(),
        fs::canonicalize(&linked).unwrap()
    );
    assert_ne!(
        linked_snapshot.git_directory,
        linked_snapshot.git_common_directory
    );
    assert!(linked_snapshot
        .git_common_directory
        .as_deref()
        .unwrap()
        .ends_with("primary\\.git"));
}

#[test]
fn git_repository_plain_init_clone_shallow_and_cancellation() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let service = GitRepositoryService::new(runtime.clone()).unwrap();
    let base = directory.path();
    let plain = base.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let before = service.inspect(&plain.to_string_lossy(), &NoCancellation);
    assert_eq!(
        before.repository.unwrap().kind,
        GitRepositoryKind::PlainDirectory
    );
    let initialized = service.initialize(&plain.to_string_lossy(), &NoCancellation);
    assert_eq!(
        initialized.repository.unwrap().kind,
        GitRepositoryKind::WorkingTree
    );
    let already = service.initialize(&plain.to_string_lossy(), &NoCancellation);
    assert!(!already.is_success);
    assert_eq!(
        already.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );

    let token = GitCancelToken::new();
    token.cancel();
    let cancelled = service.inspect(&plain.to_string_lossy(), &token);
    assert!(!cancelled.is_success);
    assert_eq!(cancelled.failure_kind, GitOperationFailureKind::Cancelled);

    git_ok(&plain, &["config", "user.name", "Augit Tests"]);
    git_ok(
        &plain,
        &["config", "user.email", "augit-tests@example.invalid"],
    );
    commit_file(&plain, "history.txt", "一\n", "test: first");
    commit_file(&plain, "history.txt", "二\n", "test: second");
    commit_file(&plain, "history.txt", "三\n", "test: third");

    let destination = base.join("destination");
    let cloned = service.clone(
        &plain.to_string_lossy(),
        &destination.to_string_lossy(),
        None,
        &NoCancellation,
    );
    assert!(cloned.is_success, "{:?}", cloned.error_message);
    assert_eq!(
        cloned.repository.unwrap().kind,
        GitRepositoryKind::WorkingTree
    );
    assert_eq!(
        fs::read_to_string(destination.join("history.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "三\n"
    );

    let shallow = base.join("shallow");
    let uri = format!("file:///{}", plain.to_string_lossy().replace('\\', "/")).replace(' ', "%20");
    let shallow_result = service.clone(&uri, &shallow.to_string_lossy(), Some(1), &NoCancellation);
    assert!(
        shallow_result.is_success,
        "{:?}",
        shallow_result.error_message
    );
    assert_eq!(
        git_ok(&shallow, &["rev-list", "--count", "HEAD"]).trim(),
        "1"
    );

    let invalid_depth_destination = base.join("invalid-depth");
    let invalid_depth = service.clone(
        "https://example.invalid/repository.git",
        &invalid_depth_destination.to_string_lossy(),
        Some(0),
        &NoCancellation,
    );
    assert_eq!(
        invalid_depth.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        invalid_depth.error_message.as_deref(),
        Some("浅克隆深度必须是正整数。")
    );
    assert!(!invalid_depth_destination.exists());
}

#[test]
fn git_status_parser_handles_rename_merge_composite_and_display_order() {
    let parsed =
        parse_status("R  renamed.txt\0rename-me.txt\0 M tracked-mod.txt\0?? loose.txt\0").unwrap();
    assert_eq!(parsed.len(), 3);
    let renamed = parsed
        .iter()
        .find(|file| file.kind == GitChangeKind::Renamed)
        .unwrap();
    assert_eq!(renamed.relative_path, "renamed.txt");
    assert_eq!(
        renamed.original_relative_path.as_deref(),
        Some("rename-me.txt")
    );
    assert!(parsed
        .iter()
        .any(|file| file.relative_path == "tracked-mod.txt"));
    assert!(parsed.iter().any(|file| file.relative_path == "loose.txt"));

    let unmerged = parse_status(
        "UU both-mod.txt\0AA both-add.txt\0DU mod-del.txt\0UD del-mod.txt\0DD del-del.txt\0AU added-by-us.txt\0UA added-by-them.txt\0",
    )
    .unwrap();
    assert_eq!(unmerged.len(), 7);
    for file in &unmerged {
        assert_eq!(file.kind, GitChangeKind::Unmerged, "{}", file.relative_path);
        assert_eq!(file.group, GitChangeGroup::Changes);
        assert!(file.has_staged_changes && file.has_working_tree_changes);
    }
    assert!(parse_status("M malformed\0").is_none());
    assert!(parse_status("").unwrap().is_empty());

    let matrix = parse_status(
        " M work-modified.txt\0M  staged-modified.txt\0 D work-deleted.txt\0D  staged-deleted.txt\0A  staged-added.txt\0 T work-typechanged.txt\0T  staged-typechanged.txt\0RM renamed-and-modified.txt\0renamed-old.txt\0?? untracked.txt\0",
    )
    .unwrap();
    assert_eq!(matrix.len(), 9);
    let status = |path: &str| {
        matrix
            .iter()
            .find(|file| file.relative_path == path)
            .unwrap()
    };
    assert_eq!(status("work-modified.txt").kind, GitChangeKind::Modified);
    assert!(!status("work-modified.txt").has_staged_changes);
    assert!(status("work-modified.txt").has_working_tree_changes);
    assert!(status("staged-modified.txt").has_staged_changes);
    assert!(!status("staged-modified.txt").has_working_tree_changes);
    assert_eq!(status("staged-added.txt").kind, GitChangeKind::Added);
    let rm = status("renamed-and-modified.txt");
    assert_eq!((rm.index_status, rm.work_tree_status), ('R', 'M'));
    assert_eq!(
        rm.original_relative_path.as_deref(),
        Some("renamed-old.txt")
    );
    assert_eq!(
        status("untracked.txt").group,
        GitChangeGroup::UnversionedFiles
    );

    let natural = parse_status(
        " M src/Augit.App/z10.cs\0 M src/Augit.App/z2.cs\0 M docs/a10.cs\0 M docs/a2.cs\0 M z2.cs\0 M src/z2.cs\0",
    )
    .unwrap();
    let paths: Vec<&str> = natural
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    assert_eq!(
        paths,
        vec![
            "docs/a2.cs",
            "docs/a10.cs",
            "src/Augit.App/z2.cs",
            "src/z2.cs",
            "z2.cs",
            "src/Augit.App/z10.cs"
        ]
    );
}

#[test]
fn git_status_service_reads_unborn_detached_combined_and_recreated_states() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let service = GitStatusService::new(repo.runtime.clone()).unwrap();
    let unborn = service.read(&repo.snapshot, &NoCancellation);
    assert!(unborn.is_success, "{:?}", unborn.error_message);
    let unborn_snapshot = unborn.snapshot.unwrap();
    assert!(!unborn_snapshot.is_detached);
    assert!(unborn_snapshot.head_commit.is_none());
    assert!(unborn_snapshot
        .current_branch
        .as_deref()
        .is_some_and(|b| !b.is_empty()));

    let first = commit_file(root, "tracked.txt", "base\n", "test: base");
    write_file(root, "tracked.txt", "staged\n");
    git_ok(root, &["add", "--", "tracked.txt"]);
    write_file(root, "tracked.txt", "working\n");
    write_file(root, "untracked.txt", "new\n");
    let result = service
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    assert_eq!(result.head_commit.as_deref(), Some(first.as_str()));
    assert_eq!(result.files.len(), 2);
    let tracked = result
        .files
        .iter()
        .find(|f| f.relative_path == "tracked.txt")
        .unwrap();
    assert!(tracked.has_staged_changes && tracked.has_working_tree_changes);
    assert_eq!((tracked.index_status, tracked.work_tree_status), ('M', 'M'));
    let untracked = result
        .files
        .iter()
        .find(|f| f.relative_path == "untracked.txt")
        .unwrap();
    assert_eq!(untracked.group, GitChangeGroup::UnversionedFiles);
    assert_eq!(untracked.kind, GitChangeKind::Untracked);

    git_ok(root, &["checkout", "--detach", &first]);
    let detached = service
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    assert!(detached.is_detached);
    assert_eq!(detached.head_commit.as_deref(), Some(first.as_str()));
    assert_eq!(detached.current_branch.as_deref(), Some(&first[..12]));
    git_ok(root, &["checkout", "--", "tracked.txt"]);
    git_ok(root, &["checkout", "-"]);
    git_ok(root, &["reset", "--hard", "HEAD"]);
    fs::remove_file(root.join("untracked.txt")).unwrap();

    git_ok(root, &["rm", "--cached", "--", "tracked.txt"]);
    write_file(root, "tracked.txt", "recreated\n");
    let recreated = service
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    let file = recreated
        .files
        .iter()
        .find(|f| f.relative_path == "tracked.txt")
        .unwrap();
    assert_eq!(file.group, GitChangeGroup::Changes);
    assert_eq!(file.kind, GitChangeKind::Deleted);
    assert!(file.has_staged_changes && file.has_working_tree_changes);
    assert_eq!((file.index_status, file.work_tree_status), ('D', '?'));

    let status_runner = GitCommandRunner::with_limits(Duration::from_secs(30), 8);
    let truncated_service =
        GitStatusService::with_runner(repo.runtime.clone(), status_runner).unwrap();
    let truncated = truncated_service.read(&repo.snapshot, &NoCancellation);
    assert!(!truncated.is_success);
    assert!(truncated.error_message.unwrap().contains("状态输出"));
}

#[test]
fn git_repository_and_status_detect_conflicting_merge_operation() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let base_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "conflict.txt", "base\n", "test: base");
    git_ok(root, &["checkout", "-b", "other"]);
    commit_file(root, "conflict.txt", "other\n", "test: other");
    git_ok(root, &["checkout", &base_branch]);
    commit_file(root, "conflict.txt", "main\n", "test: main");
    let merge = run_git(root, &["merge", "other"]);
    assert!(!merge.is_success());
    let state = GitRepositoryService::new(repo.runtime.clone())
        .unwrap()
        .inspect(&repo.root, &NoCancellation);
    assert!(state.repository.as_ref().unwrap().has_conflicts);
    assert_eq!(state.repository.unwrap().operation, GitOperationKind::Merge);
    let status = GitStatusService::new(repo.runtime.clone())
        .unwrap()
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    let conflict = status
        .files
        .iter()
        .find(|f| f.relative_path == "conflict.txt")
        .unwrap();
    assert_eq!(conflict.kind, GitChangeKind::Unmerged);
}

#[test]
fn git_metadata_watcher_debounces_rapid_git_changes() {
    let repo = new_repo();
    let head_path = Path::new(repo.snapshot.git_directory.as_deref().unwrap()).join("HEAD");
    let (sender, receiver) = mpsc::channel();
    let _watcher = GitMetadataWatcher::start(&repo.snapshot, move || {
        let _ = sender.send(());
    })
    .unwrap();
    thread::sleep(Duration::from_millis(120));
    let started = std::time::Instant::now();
    {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&head_path)
            .unwrap();
        writeln!(file).unwrap();
    }
    receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("应收到合并且去抖后的通知");
    assert!(started.elapsed() <= Duration::from_millis(400));
    drop(_watcher);

    let (sender, receiver) = mpsc::channel();
    let _watcher = GitMetadataWatcher::start(&repo.snapshot, move || {
        let _ = sender.send(());
    })
    .unwrap();
    thread::sleep(Duration::from_millis(120));
    for _ in 0..5 {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&head_path)
            .unwrap();
        writeln!(file).unwrap();
        drop(file);
    }
    thread::sleep(Duration::from_millis(450));
    let mut notifications = 0usize;
    while receiver.try_recv().is_ok() {
        notifications += 1;
    }
    assert!(
        (1..5).contains(&notifications),
        "5 次快速改动应合并，实际 {notifications}"
    );
}

#[test]
fn git_diff_service_uses_latest_disk_content_full_context_and_line_endings() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    git_ok(root, &["config", "core.autocrlf", "false"]);
    commit_file(root, "a.txt", "first\r\nsecond\r\n", "test: base");
    write_file(root, "a.txt", "first\r\nstaged\r\n");
    git_ok(root, &["add", "--", "a.txt"]);
    write_file(root, "a.txt", "first\nworking tree\n");
    let service = GitDiffService::new(repo.runtime.clone()).unwrap();
    let changed = GitChangedFile::new(
        "a.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        true,
        true,
    );
    let result = service.create(
        &repo.snapshot,
        &changed,
        &GitDiffOptions::default(),
        &NoCancellation,
    );
    assert!(result.is_success, "{:?}", result.error_message);
    let document = result.document.unwrap();
    assert_eq!(document.status, GitDiffContentStatus::Ready);
    let patch = document.unified_patch.as_ref().unwrap();
    assert!(patch.contains("+working tree"), "{patch:?}");
    assert!(!patch.contains("+staged"), "{patch:?}");
    assert_eq!(document.old_line_endings, GitLineEndings::CrLf);
    assert_eq!(document.new_line_endings, GitLineEndings::Lf);

    let lines: Vec<String> = (1..=100).map(|index| format!("line {index:03}")).collect();
    commit_file(
        root,
        "complete.txt",
        &(lines.join("\n") + "\n"),
        "test: complete base",
    );
    let mut modified = lines.clone();
    modified[49] = "line 050 changed".to_owned();
    write_file(root, "complete.txt", &(modified.join("\n") + "\n"));
    let complete_changed = GitChangedFile::new(
        "complete.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        false,
    );
    let complete = service
        .create(
            &repo.snapshot,
            &complete_changed,
            &GitDiffOptions::default(),
            &NoCancellation,
        )
        .document
        .unwrap();
    let complete_patch = complete.unified_patch.unwrap();
    assert!(complete_patch.contains(" line 001"));
    assert!(complete_patch.contains(" line 100"));
    assert!(complete_patch.contains("+line 050 changed"));

    write_file(root, "blank.txt", "alpha beta\n");
    git_ok(root, &["add", "--", "blank.txt"]);
    git_ok(root, &["commit", "-m", "test: blank base"]);
    write_file(root, "blank.txt", "alpha    beta\n");
    let blank_changed = GitChangedFile::new(
        "blank.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        true,
    );
    let ignored = service
        .create(
            &repo.snapshot,
            &blank_changed,
            &GitDiffOptions {
                ignore_whitespace: true,
                ..GitDiffOptions::default()
            },
            &NoCancellation,
        )
        .document
        .unwrap();
    assert!(ignored.unified_patch.as_deref().unwrap_or("").is_empty());
}

#[test]
fn git_diff_service_handles_added_untracked_binary_large_and_revision_comparisons() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let service = GitDiffService::new(repo.runtime.clone()).unwrap();
    write_file(root, "new.txt", "你好\n");
    let untracked = GitChangedFile::new(
        "new.txt",
        None,
        GitChangeGroup::UnversionedFiles,
        GitChangeKind::Untracked,
        false,
        true,
    );
    let added = service
        .create(
            &repo.snapshot,
            &untracked,
            &GitDiffOptions::default(),
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(added.status, GitDiffContentStatus::Ready);
    assert!(added.unified_patch.unwrap().contains("+你好"));

    fs::write(root.join("binary.bin"), [0u8, 1, 2, 3, 4]).unwrap();
    let binary = GitChangedFile::new(
        "binary.bin",
        None,
        GitChangeGroup::UnversionedFiles,
        GitChangeKind::Untracked,
        false,
        true,
    );
    let binary_doc = service
        .create(
            &repo.snapshot,
            &binary,
            &GitDiffOptions::default(),
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(binary_doc.status, GitDiffContentStatus::Binary);

    let first = commit_file(root, "history.txt", "first\n", "test: first");
    let second = commit_file(root, "history.txt", "second\n", "test: second");
    let history_file = GitChangedFile::new(
        "history.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        false,
    );
    let compare = service
        .create(
            &repo.snapshot,
            &history_file,
            &GitDiffOptions {
                base_revision: "HEAD~1".to_owned(),
                target_revision: Some("HEAD".to_owned()),
                ignore_whitespace: false,
            },
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(compare.status, GitDiffContentStatus::Ready);
    assert!(compare.unified_patch.unwrap().contains("+second"));
    let root_compare = service
        .create(
            &repo.snapshot,
            &history_file,
            &GitDiffOptions {
                base_revision: first.clone(),
                target_revision: Some(second.clone()),
                ..GitDiffOptions::default()
            },
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(root_compare.status, GitDiffContentStatus::Ready);
    let bad_revision = service.create(
        &repo.snapshot,
        &history_file,
        &GitDiffOptions {
            base_revision: "does-not-exist".to_owned(),
            target_revision: Some("HEAD".to_owned()),
            ..GitDiffOptions::default()
        },
        &NoCancellation,
    );
    assert_eq!(
        bad_revision.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        bad_revision.error_message.as_deref(),
        Some("无法解析比较的起始版本。")
    );

    write_file(root, "large.txt", &"x".repeat(10 * 1024 * 1024 + 1));
    let large = GitChangedFile::new(
        "large.txt",
        None,
        GitChangeGroup::UnversionedFiles,
        GitChangeKind::Untracked,
        false,
        true,
    );
    let large_doc = service
        .create(
            &repo.snapshot,
            &large,
            &GitDiffOptions::default(),
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(large_doc.status, GitDiffContentStatus::SideTooLarge);
    assert!(large_doc.unified_patch.is_none());
    assert_eq!(large_doc.new_size, 10 * 1024 * 1024 + 1);

    let capped_diff_runner = GitCommandRunner::with_limits(Duration::from_secs(30), 32);
    let capped = GitDiffService::with_runners(
        repo.runtime.clone(),
        GitCommandRunner::new(),
        capped_diff_runner,
    )
    .unwrap();
    write_file(
        root,
        "bigp.txt",
        &(1..=20).map(|i| format!("line {i}\n")).collect::<String>(),
    );
    git_ok(root, &["add", "--", "bigp.txt"]);
    git_ok(root, &["commit", "-m", "test: bigp"]);
    write_file(
        root,
        "bigp.txt",
        &(1..=20)
            .map(|i| format!("changed {i}\n"))
            .collect::<String>(),
    );
    let bigp = GitChangedFile::new(
        "bigp.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        true,
    );
    let capped_doc = capped
        .create(
            &repo.snapshot,
            &bigp,
            &GitDiffOptions::default(),
            &NoCancellation,
        )
        .document
        .unwrap();
    assert_eq!(capped_doc.status, GitDiffContentStatus::OutputTooLarge);
    assert!(capped_doc.unified_patch.is_none());

    let escaped = GitChangedFile::new(
        "../outside.txt",
        None,
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        true,
    );
    let escaped_result = service.create(
        &repo.snapshot,
        &escaped,
        &GitDiffOptions::default(),
        &NoCancellation,
    );
    assert_eq!(
        escaped_result.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
}

fn find_changed(status: &GitStatusSnapshot, path: &str) -> GitChangedFile {
    status
        .files
        .iter()
        .find(|file| file.relative_path == path)
        .cloned()
        .unwrap_or_else(|| panic!("缺少改动文件 {path}"))
}

#[test]
fn git_commit_service_only_commits_selected_files_and_preserves_external_stage() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    commit_file(root, "first.txt", "one\n", "test: base");
    commit_file(root, "second.txt", "two\n", "test: base second");
    write_file(root, "first.txt", "one selected\n");
    write_file(root, "second.txt", "two staged externally\n");
    git_ok(root, &["add", "--", "second.txt"]);
    let service = GitCommitService::new(repo.runtime.clone()).unwrap();
    let request = GitCommitRequest::new(vec!["first.txt".to_owned()], "feat: first selected");
    let result = service.commit(&repo.snapshot, &request, &NoCancellation);
    assert!(result.is_success, "{:?}", result.error_message);
    let committed_tree = git_ok(root, &["show", "--format=", "--name-only", "HEAD"]);
    assert!(committed_tree.contains("first.txt"));
    assert!(!committed_tree.contains("second.txt"));
    let status = result.actual_status.unwrap();
    let second = find_changed(&status, "second.txt");
    assert!(second.has_staged_changes, "外部暂存必须保留");
    assert_eq!(
        fs::read_to_string(root.join("second.txt")).unwrap(),
        "two staged externally\n"
    );
    let message = git_ok(root, &["log", "-1", "--format=%s"]);
    assert_eq!(message.trim(), "feat: first selected");

    write_file(root, "third.txt", "three\n");
    write_file(root, "fourth.txt", "four\n");
    git_ok(root, &["add", "--", "fourth.txt"]);
    let status_before = GitStatusService::new(repo.runtime.clone())
        .unwrap()
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    let third_changed = find_changed(&status_before, "third.txt");
    let request = GitCommitRequest {
        selected_relative_paths: vec![third_changed.relative_path],
        message: "feat: add third".to_owned(),
        amend: false,
        message_source: GitCommitMessageSource::UserInput,
    };
    let second_commit = service.commit(&repo.snapshot, &request, &NoCancellation);
    assert!(
        second_commit.is_success,
        "{:?}",
        second_commit.error_message
    );
    let tree = git_ok(root, &["show", "--format=", "--name-only", "HEAD"]);
    assert!(tree.contains("third.txt"));
    assert!(!tree.contains("fourth.txt"));
    assert!(!tree.contains("second.txt"));
    let status = second_commit.actual_status.unwrap();
    assert!(find_changed(&status, "fourth.txt").has_staged_changes);
}

#[test]
fn git_commit_service_amend_policy_hooks_and_message_validation() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let service = GitCommitService::new(repo.runtime.clone()).unwrap();
    let no_head = service.read_last_commit_message(&repo.snapshot, &NoCancellation);
    assert!(!no_head.is_success);
    let amend_without_head = service.commit(
        &repo.snapshot,
        &GitCommitRequest {
            selected_relative_paths: Vec::new(),
            message: "feat: amend".to_owned(),
            amend: true,
            message_source: GitCommitMessageSource::UserInput,
        },
        &NoCancellation,
    );
    assert_eq!(
        amend_without_head.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        amend_without_head.error_message.as_deref(),
        Some("当前仓库还没有可 Amend 的提交。")
    );
    let first = commit_file(root, "readme.txt", "one\n", "feat: initial\n\nBody line");
    let last = service.read_last_commit_message(&repo.snapshot, &NoCancellation);
    assert_eq!(last.message.as_deref(), Some("feat: initial\n\nBody line"));
    write_file(root, "staged.txt", "should not be amended in\n");
    git_ok(root, &["add", "--", "staged.txt"]);
    let amend = service.commit(
        &repo.snapshot,
        &GitCommitRequest {
            selected_relative_paths: Vec::new(),
            message: "fix: amend only message".to_owned(),
            amend: true,
            message_source: GitCommitMessageSource::UserInput,
        },
        &NoCancellation,
    );
    assert!(amend.is_success, "{:?}", amend.error_message);
    assert_ne!(amend.commit_hash.unwrap(), first);
    assert_eq!(
        git_ok(root, &["log", "-1", "--format=%s"]).trim(),
        "fix: amend only message"
    );
    assert_eq!(
        git_ok(root, &["show", "--format=", "--name-only", "HEAD"]).trim(),
        "readme.txt"
    );
    assert!(find_changed(&amend.actual_status.unwrap(), "staged.txt").has_staged_changes);

    write_file(root, "bad.txt", "x\n");
    let invalid = service.commit(
        &repo.snapshot,
        &GitCommitRequest::new(vec!["bad.txt".to_owned()], "not conventional"),
        &NoCancellation,
    );
    assert_eq!(
        invalid.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(invalid.error_message.unwrap().contains("提交标题"));

    // commitlint 配置存在时绕过兜底标题校验，但仍由 Git hook/工具执行仓库规则。
    write_file(root, "commitlint.config.js", "module.exports = {};\n");
    let policy = service.read_policy(&repo.snapshot, &NoCancellation);
    assert!(policy.policy.unwrap().has_commitlint_configuration);
    write_file(root, "bad.txt", "x2\n");
    let accepted = service.commit(
        &repo.snapshot,
        &GitCommitRequest::new(vec!["bad.txt".to_owned()], "repository rule owns message"),
        &NoCancellation,
    );
    assert!(accepted.is_success, "{:?}", accepted.error_message);
    fs::remove_file(root.join("commitlint.config.js")).unwrap();

    let custom_hooks = root.join(".custom-hooks");
    fs::create_dir_all(&custom_hooks).unwrap();
    fs::write(
        custom_hooks.join("commit-msg"),
        "#!/bin/sh\necho hook-blocked >&2\nexit 1\n",
    )
    .unwrap();
    git_ok(root, &["config", "core.hooksPath", ".custom-hooks"]);
    write_file(root, "hooked.txt", "hook\n");
    let failed = service.commit(
        &repo.snapshot,
        &GitCommitRequest::new(vec!["hooked.txt".to_owned()], "repo rule message"),
        &NoCancellation,
    );
    assert!(!failed.is_success);
    assert!(failed.actual_status.is_some());
    assert!(failed.error_message.unwrap().contains("hook-blocked"));
    let policy = service.read_policy(&repo.snapshot, &NoCancellation);
    assert!(policy.policy.unwrap().has_commit_message_hook);
}

#[test]
fn git_commit_service_commits_recreated_staged_deletion_with_full_workspace_content() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    commit_file(root, "recreated.txt", "base\n", "test: base");
    git_ok(root, &["rm", "--cached", "--", "recreated.txt"]);
    write_file(root, "recreated.txt", "recreated full content\n");
    let service = GitCommitService::new(repo.runtime.clone()).unwrap();
    let request = GitCommitRequest::new(
        vec!["recreated.txt".to_owned()],
        "feat: commit recreated file",
    );
    let result = service.commit(&repo.snapshot, &request, &NoCancellation);
    assert!(result.is_success, "{:?}", result.error_message);
    let committed = git_ok(root, &["show", "HEAD:recreated.txt"]);
    assert_eq!(committed, "recreated full content\n");
    let status = GitStatusService::new(repo.runtime.clone())
        .unwrap()
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    assert!(status.files.is_empty(), "{:?}", status.files);
}
