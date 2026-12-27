//! Git 桥接处理器的公开契约测试（真实临时仓库，不依赖本机开发仓库）。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use augit_shell::bridge::BridgeHandler;
use augit_shell::context::{CancelToken, ServiceContext};
use augit_shell::handlers::git::GitHandler;
use serde_json::{json, Value};
use tempfile::TempDir;

struct Fixture {
    root: PathBuf,
    handler: Arc<GitHandler>,
    events: Arc<Mutex<Vec<(String, Value)>>>,
    _temp: TempDir,
}

impl Fixture {
    fn new(repository: bool) -> Self {
        let temp = tempfile::tempdir().expect("创建临时目录");
        let root = temp.path().join("workspace");
        std::fs::create_dir_all(&root).expect("创建工作区");
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let context = ServiceContext {
            workspace_root: root.clone(),
            settings_file: Some(temp.path().join("settings.json")),
            events: Arc::new(move |name, payload| {
                sink.lock()
                    .expect("事件锁")
                    .push((name.to_owned(), payload));
            }),
            updates_enabled: false,
            refresh_trace_enabled: false,
            web_root: temp.path().join("web"),
        };
        if repository {
            git(&root, &["init", "-b", "main"]);
            git(&root, &["config", "user.name", "Augit Tests"]);
            git(
                &root,
                &["config", "user.email", "augit-tests@example.invalid"],
            );
            git(&root, &["config", "core.autocrlf", "false"]);
        }
        Self {
            root,
            handler: Arc::new(GitHandler::new(context)),
            events,
            _temp: temp,
        }
    }

    fn with_repository() -> Self {
        Self::new(true)
    }

    fn plain() -> Self {
        Self::new(false)
    }

    fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params).expect("宿主方法应成功返回")
    }

    fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.handler
            .handle(method, &params, &CancelToken::new())
            .unwrap_or_else(|| panic!("GitHandler 未覆盖 {method}"))
            .map_err(|error| error.message)
    }

    fn commit_file(&self, relative: &str, content: &str, message: &str) -> String {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("创建文件父目录");
        }
        std::fs::write(&path, content).expect("写入测试文件");
        git(&self.root, &["add", "--", relative]);
        git(&self.root, &["commit", "-m", message]);
        git_text(&self.root, &["rev-parse", "HEAD"])
    }

    fn write_settings(&self, settings: Value) {
        std::fs::write(
            self._temp.path().join("settings.json"),
            settings.to_string(),
        )
        .expect("写入测试设置");
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap_or_else(|error| panic!("启动 git {args:?} 失败：{error}"));
    assert!(
        output.status.success(),
        "git {args:?} 失败：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn git_text(root: &Path, args: &[&str]) -> String {
    git(root, args).trim().to_owned()
}

fn has_time_format(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let bytes = text.as_bytes();
    bytes.len() == 16
        && bytes[4] == b'/'
        && bytes[7] == b'/'
        && bytes[10] == b' '
        && bytes[13] == b':'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7 | 10 | 13) || byte.is_ascii_digit())
}

fn wait_for_file(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    path.exists()
}

fn unix_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Git for Windows 带有 MSYS `sh`；用它给 shell hook 设置可执行位。
fn try_make_hook_executable(hook: &Path) {
    let output = Command::new("git").args(["--exec-path"]).output();
    let Ok(output) = output else {
        return;
    };
    let exec_path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let Some(install_root) = exec_path.ancestors().nth(3) else {
        return;
    };
    for relative in ["bin/sh.exe", "usr/bin/sh.exe"] {
        let shell = install_root.join(relative);
        if shell.is_file() {
            let _ = Command::new(shell)
                .args(["-c", &format!("chmod +x '{}'", unix_path(hook))])
                .status();
            break;
        }
    }
}

#[test]
fn bridge_git_status_projects_repository_and_file_fields() {
    let fixture = Fixture::with_repository();
    let head = fixture.commit_file("base.txt", "base\n", "test: base");
    std::fs::write(fixture.root.join("base.txt"), "changed\n").expect("修改文件");
    std::fs::write(fixture.root.join("new.txt"), "new\n").expect("新增未跟踪文件");

    let status = fixture.call("git/status", json!({}));
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["isRepository"], true, "{status}");
    assert_eq!(status["operation"], "None", "{status}");
    assert_eq!(status["hasConflicts"], false, "{status}");
    assert_eq!(status["branch"], "main", "{status}");
    assert_eq!(status["isDetached"], false, "{status}");
    assert_eq!(status["headCommit"], head, "{status}");
    assert!(status["repositoryRoot"].as_str().is_some(), "{status}");
    assert!(
        status.get("reason").is_none(),
        "成功态不返回 reason：{status}"
    );

    let files = status["files"].as_array().expect("files 数组");
    let modified = files
        .iter()
        .find(|file| file["path"] == "base.txt")
        .unwrap_or_else(|| panic!("缺少 base.txt：{status}"));
    assert_eq!(modified["name"], "base.txt");
    assert_eq!(modified["directory"], "");
    assert_eq!(modified["group"], "Changes");
    assert_eq!(modified["kind"], "Modified");
    assert_eq!(modified["staged"], false);
    assert_eq!(modified["workingTree"], true);
    assert_eq!(modified["indexStatus"], " ");
    assert_eq!(modified["workTreeStatus"], "M");
    assert!(
        modified.get("original").is_none(),
        "无重命名原路径：{modified}"
    );

    let added = files
        .iter()
        .find(|file| file["path"] == "new.txt")
        .unwrap_or_else(|| panic!("缺少 new.txt：{status}"));
    assert_eq!(added["group"], "UnversionedFiles");
    assert_eq!(added["kind"], "Untracked");
    assert_eq!(added["staged"], false);
    assert_eq!(added["workingTree"], true);
    assert_eq!(added["indexStatus"], "?");
    assert_eq!(added["workTreeStatus"], "?");
}

#[test]
fn bridge_git_non_repository_and_runtime_detection_shapes() {
    let fixture = Fixture::plain();
    let detection = fixture.call("git/detect", json!({}));
    assert!(detection["available"].is_boolean(), "{detection}");
    assert_eq!(detection["minimumVersion"], "2.40", "{detection}");
    assert!(detection["path"].as_str().is_some(), "{detection}");
    assert!(detection["version"].as_str().is_some(), "{detection}");
    assert!(detection.get("reason").is_none(), "{detection}");

    let status = fixture.call("git/status", json!({}));
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["isRepository"], false, "{status}");
    assert!(status["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("不是带工作区的 Git 仓库")));

    let history = fixture.call("git/history", json!({}));
    assert_eq!(history["available"], false, "{history}");
    assert!(history["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("不是带工作区的 Git 仓库")));
}

#[test]
fn bridge_git_init_confirmation_and_cache_invalidation() {
    let fixture = Fixture::plain();
    let target = fixture.root.to_string_lossy().into_owned();

    let first = fixture.call("git/init", json!({ "path": target }));
    assert_eq!(first["available"], true, "{first}");
    assert_eq!(first["initialized"], true, "{first}");
    assert_eq!(first["alreadyUnderGit"], false, "{first}");
    assert!(first.get("requiresConfirmation").is_none(), "{first}");
    assert!(fixture.root.join(".git").is_dir(), "应创建 .git");

    let status = fixture.call("git/status", json!({}));
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["isRepository"], true, "{status}");

    let ask = fixture.call("git/init", json!({ "path": target }));
    assert_eq!(ask["available"], true, "{ask}");
    assert_eq!(ask["initialized"], false, "{ask}");
    assert_eq!(ask["requiresConfirmation"], true, "{ask}");
    assert!(ask.get("alreadyUnderGit").is_none(), "{ask}");

    let confirmed = fixture.call("git/init", json!({ "path": target, "confirm": true }));
    assert_eq!(confirmed["initialized"], true, "{confirmed}");
    assert_eq!(confirmed["alreadyUnderGit"], true, "{confirmed}");
    assert!(
        confirmed.get("requiresConfirmation").is_none(),
        "{confirmed}"
    );

    let missing = fixture.root.join("does-not-exist");
    let failed = fixture.call("git/init", json!({ "path": missing.to_string_lossy() }));
    assert_eq!(failed["available"], false, "{failed}");
    assert!(failed["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("不存在")));

    let empty = fixture.try_call("git/init", json!({ "path": "   " }));
    assert!(empty
        .err()
        .is_some_and(|error| error.contains("git/init 的 path 不能为空")));
}

#[test]
fn bridge_git_history_filter_paging_and_invalid_time() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    fixture.commit_file("search.txt", "searchable\n", "feat: 可检索");
    fixture.commit_file("latest.txt", "latest\n", "fix: 最新");

    let all = fixture.call("git/history", json!({}));
    assert_eq!(all["available"], true, "{all}");
    assert_eq!(all["isRepository"], true, "{all}");
    assert_eq!(all["hasNextPage"], false, "{all}");
    let commits = all["commits"].as_array().expect("commits");
    assert_eq!(commits.len(), 3, "{all}");
    assert_eq!(commits[0]["subject"], "fix: 最新");
    assert_eq!(
        commits[0]["fullHash"],
        fixture.call("git/status", json!({}))["headCommit"]
    );
    assert_eq!(all["head"], commits[0]["fullHash"]);
    for commit in commits {
        assert_eq!(commit["hash"].as_str().map(str::len), Some(7), "{commit}");
        assert_eq!(
            commit["fullHash"].as_str().map(str::len),
            Some(40),
            "{commit}"
        );
        assert_eq!(commit["author"], "Augit Tests", "{commit}");
        assert_eq!(
            commit["authorEmail"], "augit-tests@example.invalid",
            "{commit}"
        );
        assert_eq!(commit["committerName"], "Augit Tests", "{commit}");
        assert_eq!(
            commit["committerEmail"], "augit-tests@example.invalid",
            "{commit}"
        );
        assert!(has_time_format(&commit["date"]), "{commit}");
        assert!(commit["graph"].is_string(), "{commit}");
        assert!(commit["parents"].is_array(), "{commit}");
        assert!(commit["references"].is_array(), "{commit}");
    }
    assert!(
        commits[0]["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reference| reference == "main"),
        "{all}"
    );

    let by_message = fixture.call("git/history", json!({ "message": "可检索" }));
    let filtered = by_message["commits"].as_array().expect("筛选 commits");
    assert_eq!(filtered.len(), 1, "{by_message}");
    assert_eq!(filtered[0]["subject"], "feat: 可检索");

    let second_page = fixture.call("git/history", json!({ "page": 1 }));
    assert_eq!(second_page["available"], true, "{second_page}");
    assert_eq!(second_page["commits"], json!([]), "{second_page}");
    assert_eq!(second_page["hasNextPage"], false, "{second_page}");

    let negative_page = fixture.call("git/history", json!({ "page": -5 }));
    assert_eq!(negative_page["commits"].as_array().map(Vec::len), Some(3));

    let error = fixture
        .try_call("git/history", json!({ "since": "不是时间" }))
        .expect_err("非法时间应走顶层校验错误");
    assert!(error.contains("since"), "{error}");
}

#[test]
fn bridge_git_diff_commit_and_last_message_shapes() {
    let fixture = Fixture::with_repository();
    let first = fixture.commit_file("file.txt", "first\nsecond\n", "test: 初版");
    let second = fixture.commit_file("file.txt", "first\nchanged\n", "test: 修改\n\n正文第二段");
    std::fs::write(fixture.root.join("file.txt"), "first\nworkspace\n").expect("工作区修改");

    let working = fixture.call("git/diff", json!({ "path": "file.txt" }));
    assert_eq!(working["available"], true, "{working}");
    assert_eq!(working["path"], "file.txt", "{working}");
    assert_eq!(working["status"], "Ready", "{working}");
    assert!(working["oldSize"].is_number(), "{working}");
    assert!(working["newSize"].is_number(), "{working}");
    assert_eq!(working["oldLineEndings"], "LF", "{working}");
    assert_eq!(working["newLineEndings"], "LF", "{working}");
    assert_eq!(working["truncated"], false, "{working}");
    let rows = working["rows"].as_array().expect("rows");
    assert!(!rows.is_empty(), "{working}");
    let changed = rows
        .iter()
        .find(|row| row["newText"] == "workspace" || row["oldText"] == "changed")
        .unwrap_or_else(|| panic!("找不到修改行：{working}"));
    assert!(changed["oldChanges"].is_array(), "{changed}");
    assert!(changed["newChanges"].is_array(), "{changed}");
    assert!(changed["kind"].is_string(), "{changed}");
    let lines = working["lines"].as_array().expect("lines");
    assert!(
        lines.iter().any(|line| line["kind"] == "Added"),
        "{working}"
    );
    assert!(
        lines.iter().any(|line| line["kind"] == "Removed"),
        "{working}"
    );

    let none = fixture.call("git/diff", json!({ "path": "missing.txt" }));
    assert_eq!(none["available"], false, "{none}");
    assert_eq!(none["rows"], json!([]), "{none}");
    assert_eq!(none["lines"], json!([]), "{none}");
    assert!(none["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("没有改动")));

    let missing_param = fixture
        .try_call("git/diff", json!({}))
        .expect_err("缺 path 应走顶层校验错误");
    assert!(
        missing_param.contains("git/diff 需要 path 参数"),
        "{missing_param}"
    );

    let commit = fixture.call("git/commit", json!({ "revision": second }));
    assert_eq!(commit["available"], true, "{commit}");
    assert_eq!(commit["fullHash"], second, "{commit}");
    assert_eq!(commit["hash"].as_str().map(str::len), Some(7), "{commit}");
    assert_eq!(commit["subject"], "test: 修改", "{commit}");
    assert_eq!(commit["author"], "Augit Tests", "{commit}");
    assert!(has_time_format(&commit["date"]), "{commit}");
    assert_eq!(commit["body"], "test: 修改\n\n正文第二段", "{commit}");
    let changed_files = commit["files"].as_array().expect("files");
    assert_eq!(changed_files[0]["path"], "file.txt", "{commit}");
    assert_eq!(changed_files[0]["name"], "file.txt", "{commit}");
    assert_eq!(changed_files[0]["directory"], "", "{commit}");
    assert_eq!(changed_files[0]["kind"], "Modified", "{commit}");

    let historical_diff = fixture.call("git/diff", json!({ "path": "file.txt", "commit": second }));
    assert_eq!(historical_diff["available"], true, "{historical_diff}");
    assert!(
        historical_diff["rows"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "{historical_diff}"
    );

    let revision_diff = fixture.call("git/diff", json!({ "path": "file.txt", "revision": first }));
    assert_eq!(revision_diff["available"], true, "{revision_diff}");
    assert!(
        revision_diff["rows"].as_array().is_some_and(|rows| rows
            .iter()
            .any(|row| row["oldText"] == "second" && row["newText"] == "workspace")),
        "{revision_diff}"
    );

    let last = fixture.call("git/last-commit-message", json!({}));
    assert_eq!(last["available"], true, "{last}");
    assert_eq!(last["isRepository"], true, "{last}");
    assert_eq!(last["message"], "test: 修改\n\n正文第二段", "{last}");
    assert!(last.get("reason").is_none(), "{last}");
}

#[test]
fn bridge_git_commit_create_branch_tag_checkout_and_refs() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    std::fs::write(fixture.root.join("base.txt"), "next\n").expect("修改");
    std::fs::write(fixture.root.join("added.txt"), "added\n").expect("新增未跟踪文件");

    let created = fixture.call(
        "git/commit-create",
        json!({ "message": "feat: 只提交选中项", "paths": ["base.txt", "added.txt"] }),
    );
    assert_eq!(created["available"], true, "{created}");
    assert_eq!(created["committed"], true, "{created}");
    assert_eq!(created["branch"], "main", "{created}");
    assert_eq!(created["remaining"], 0, "{created}");
    assert_eq!(
        created["commitHash"].as_str().map(str::len),
        Some(40),
        "{created}"
    );

    let branch = fixture.call(
        "git/branch",
        json!({ "action": "create", "name": "feature/x" }),
    );
    assert_eq!(branch["available"], true, "{branch}");
    assert_eq!(branch["changed"], true, "{branch}");
    assert_eq!(branch["branch"], "main", "{branch}");

    let refs = fixture.call("git/references", json!({}));
    assert_eq!(refs["available"], true, "{refs}");
    let branches = refs["branches"].as_array().expect("branches");
    let feature = branches
        .iter()
        .find(|branch| branch["name"] == "feature/x")
        .unwrap_or_else(|| panic!("缺少 feature/x：{refs}"));
    assert_eq!(feature["isRemote"], false, "{feature}");
    assert_eq!(feature["isCurrent"], false, "{feature}");
    assert_eq!(
        feature["commitHash"].as_str().map(str::len),
        Some(40),
        "{feature}"
    );
    assert_eq!(feature["subject"], "feat: 只提交选中项", "{feature}");

    let switched = fixture.call(
        "git/checkout",
        json!({ "name": "feature/x", "kind": "branch" }),
    );
    assert_eq!(switched["available"], true, "{switched}");
    assert_eq!(switched["switched"], true, "{switched}");
    assert_eq!(switched["detached"], false, "{switched}");
    assert_eq!(switched["branch"], "feature/x", "{switched}");

    let renamed = fixture.call(
        "git/branch",
        json!({ "action": "rename", "from": "feature/x", "name": "feature/y" }),
    );
    assert_eq!(renamed["changed"], true, "{renamed}");
    assert_eq!(renamed["branch"], "feature/y", "{renamed}");

    let tag = fixture.call(
        "git/tag",
        json!({ "action": "create", "name": "v1.0", "message": "版本一" }),
    );
    assert_eq!(tag["changed"], true, "{tag}");
    let refs = fixture.call("git/references", json!({}));
    let tag_item = refs["tags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tag| tag["name"] == "v1.0")
        .unwrap_or_else(|| panic!("缺少 v1.0：{refs}"));
    assert_eq!(tag_item["isAnnotated"], true, "{tag_item}");
    assert_eq!(
        tag_item["commitHash"].as_str().map(str::len),
        Some(40),
        "{tag_item}"
    );

    let last = fixture.call("git/last-commit-message", json!({}));
    assert_eq!(last["available"], true, "{last}");
    assert_eq!(last["message"], "feat: 只提交选中项", "{last}");
}

#[test]
fn bridge_git_unpushed_authors_remotes_my_branches_and_last_commit() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    std::fs::write(fixture.root.join("base.txt"), "local\n").expect("修改");
    fixture.commit_file("base.txt", "local\n", "test: local");

    let remotes = fixture.call("git/remotes", json!({}));
    assert_eq!(remotes["available"], true, "{remotes}");
    assert_eq!(remotes["remotes"], json!([]), "{remotes}");

    let unpushed = fixture.call("git/unpushed", json!({}));
    assert_eq!(unpushed["available"], true, "{unpushed}");
    assert_eq!(unpushed["ready"], false, "{unpushed}");
    assert_eq!(unpushed["commits"], json!([]), "{unpushed}");
    assert!(unpushed.get("upstream").is_none(), "{unpushed}");
    assert!(unpushed["reason"].as_str().is_some(), "{unpushed}");

    let authors = fixture.call("git/authors", json!({}));
    assert_eq!(authors["available"], true, "{authors}");
    let list = authors["authors"].as_array().expect("authors");
    assert_eq!(list[0]["name"], "Augit Tests", "{authors}");
    assert_eq!(list[0]["email"], "augit-tests@example.invalid", "{authors}");

    let mine = fixture.call("git/branches-mine", json!({}));
    assert_eq!(mine["available"], true, "{mine}");
    assert_eq!(mine["author"], "augit-tests@example.invalid", "{mine}");
    assert!(mine["mine"].as_array().is_some(), "{mine}");

    let last = fixture.call("git/last-commit-message", json!({}));
    assert_eq!(last["available"], true, "{last}");
    assert_eq!(last["message"], "test: local", "{last}");
}

#[test]
fn bridge_git_blame_file_history_and_missing_arguments() {
    let fixture = Fixture::with_repository();
    let first = fixture.commit_file("lines.txt", "第一行\n第二行\n", "test: 初版");
    fixture.commit_file("lines.txt", "第一行\n第二行改了\n", "test: 改第二行");

    let blame = fixture.call("git/blame", json!({ "path": "lines.txt" }));
    assert_eq!(blame["available"], true, "{blame}");
    assert_eq!(blame["path"], "lines.txt", "{blame}");
    assert!(
        blame.get("revision").is_none(),
        "未指定 revision 时省略：{blame}"
    );
    let lines = blame["lines"].as_array().expect("blame lines");
    assert_eq!(lines.len(), 2, "{blame}");
    assert_eq!(lines[0]["number"], 1);
    assert_eq!(lines[0]["content"], "第一行");
    assert_eq!(lines[0]["previousRevision"], "");
    assert_eq!(lines[1]["content"], "第二行改了");
    assert_eq!(lines[1]["previousRevision"], first);
    assert_eq!(lines[0]["hash"].as_str().map(str::len), Some(7), "{blame}");
    assert_eq!(
        lines[0]["fullHash"].as_str().map(str::len),
        Some(40),
        "{blame}"
    );
    assert!(lines[0]["timestamp"].is_i64(), "{blame}");
    assert!(lines[0]["committerTimestamp"].is_i64(), "{blame}");
    let short_date = lines[0]["date"].as_str().expect("date");
    let date_time = lines[0]["dateTime"].as_str().expect("dateTime");
    assert!(
        short_date.split('/').count() == 3 && !short_date.contains(':'),
        "{blame}"
    );
    assert!(date_time.starts_with(short_date), "{blame}");

    let older = fixture.call(
        "git/blame",
        json!({ "path": "lines.txt", "revision": first }),
    );
    assert_eq!(older["revision"], first, "{older}");
    assert!(
        older["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["fullHash"] == first),
        "{older}"
    );

    let file_history = fixture.call("git/file-history", json!({ "path": "lines.txt" }));
    assert_eq!(file_history["available"], true, "{file_history}");
    assert_eq!(file_history["path"], "lines.txt", "{file_history}");
    let commits = file_history["commits"].as_array().expect("file commits");
    assert_eq!(commits.len(), 2, "{file_history}");
    assert_eq!(commits[0]["subject"], "test: 改第二行", "{file_history}");
    assert_eq!(
        commits[0]["authorEmail"], "augit-tests@example.invalid",
        "{file_history}"
    );
    assert_eq!(commits[0]["committerName"], "Augit Tests", "{file_history}");
    assert_eq!(
        commits[0]["committerEmail"], "augit-tests@example.invalid",
        "{file_history}"
    );
    assert!(commits[0]["date"].is_string(), "{file_history}");
    assert!(commits[0]["dateTime"].is_string(), "{file_history}");
    assert_eq!(commits[1]["fullHash"], first, "{file_history}");

    for (method, expected) in [
        ("git/blame", "git/blame 需要 path 参数"),
        ("git/file-history", "git/file-history 需要 path 参数"),
        ("git/commit", "git/commit 需要 revision 参数"),
        ("git/checkout", "git/checkout 需要 name 参数"),
        ("git/checkout-smart", "git/checkout-smart 需要 name 参数"),
        (
            "git/operation-action",
            "git/operation-action 需要 action 参数",
        ),
        ("git/stash-content", "git/stash-content 需要 reference 参数"),
        (
            "git/worktree-removal",
            "git/worktree-removal 需要 path 参数",
        ),
        ("git/worktree-remove", "git/worktree-remove 需要 path 参数"),
    ] {
        let error = fixture.try_call(method, json!({})).expect_err(method);
        assert!(error.contains(expected), "{method}: {error}");
    }
}

#[test]
fn bridge_git_stash_lifecycle_and_invalid_reference() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    let empty = fixture.call("git/stash", json!({ "message": "空仓库" }));
    assert_eq!(empty["available"], true, "{empty}");
    assert_eq!(empty["ok"], false, "{empty}");
    assert!(empty["reason"].as_str().is_some(), "{empty}");
    assert_eq!(empty["stashes"]["stashes"], json!([]), "{empty}");

    std::fs::write(fixture.root.join("base.txt"), "stashed change\n").expect("修改");
    std::fs::write(fixture.root.join("untracked.txt"), "untracked\n").expect("新增未跟踪");
    let created = fixture.call(
        "git/stash",
        json!({ "message": "准备切换", "includeUntracked": true, "keepIndex": true }),
    );
    assert_eq!(created["available"], true, "{created}");
    assert_eq!(created["ok"], true, "{created}");
    assert!(created.get("reason").is_none(), "{created}");
    let stashes = created["stashes"]["stashes"].as_array().expect("stashes");
    assert_eq!(stashes.len(), 1, "{created}");
    assert_eq!(stashes[0]["reference"], "stash@{0}", "{created}");
    assert_eq!(stashes[0]["message"], "准备切换", "{created}");
    assert_eq!(stashes[0]["branch"], "main", "{created}");
    assert_eq!(stashes[0]["subject"], "On main: 准备切换", "{created}");
    assert!(has_time_format(&stashes[0]["date"]), "{created}");
    assert!(
        stashes[0].get("commitHash").is_none(),
        "桥接不投影 commitHash：{stashes:?}"
    );
    assert!(
        stashes[0].get("parentHash").is_none(),
        "桥接不投影 parentHash：{stashes:?}"
    );

    let content = fixture.call("git/stash-content", json!({ "reference": "stash@{0}" }));
    assert_eq!(content["available"], true, "{content}");
    let files = content["files"].as_array().expect("stash files");
    assert!(
        files.iter().any(|file| file["path"] == "base.txt"),
        "{content}"
    );
    assert!(
        files.iter().all(|file| file["status"].is_string()),
        "{content}"
    );

    let injected = fixture.call(
        "git/stash-write",
        json!({ "action": "drop", "reference": "--all" }),
    );
    assert_eq!(injected["available"], true, "{injected}");
    assert_eq!(injected["ok"], false, "{injected}");
    assert!(injected["reason"].as_str().is_some(), "{injected}");
    assert_eq!(
        injected["stashes"]["stashes"].as_array().map(Vec::len),
        Some(1),
        "{injected}"
    );

    let unknown = fixture
        .try_call(
            "git/stash-write",
            json!({ "action": "delete-all", "reference": "stash@{0}" }),
        )
        .expect_err("未知动作应走顶层校验错误");
    assert!(unknown.contains("delete-all"), "{unknown}");

    let dropped = fixture.call(
        "git/stash-write",
        json!({ "action": "drop", "reference": "stash@{0}" }),
    );
    assert_eq!(dropped["ok"], true, "{dropped}");
    assert_eq!(dropped["stashes"]["stashes"], json!([]), "{dropped}");
}

#[test]
fn bridge_git_worktree_list_create_and_remove_guard() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    let linked = fixture.root.parent().unwrap().join("linked");
    let destination = linked.to_string_lossy().into_owned();

    let listed = fixture.call("git/worktrees", json!({}));
    assert_eq!(listed["available"], true, "{listed}");
    let worktrees = listed["worktrees"].as_array().expect("worktrees");
    assert_eq!(worktrees.len(), 1, "{listed}");
    assert_eq!(worktrees[0]["isMain"], true, "{listed}");
    assert!(
        worktrees[0].get("isCurrent").is_none(),
        "桥接不投影 isCurrent：{listed}"
    );

    let created = fixture.call(
        "git/worktree-write",
        json!({ "destination": destination, "branch": "main", "newBranch": "feature/wt" }),
    );
    assert_eq!(created["available"], true, "{created}");
    assert_eq!(created["changed"], true, "{created}");
    assert_eq!(created["branch"], "main", "{created}");
    let listed = fixture.call("git/worktrees", json!({}));
    let worktrees = listed["worktrees"].as_array().expect("worktrees");
    assert_eq!(worktrees.len(), 2, "{listed}");
    let linked_entry = worktrees
        .iter()
        .find(|worktree| !worktree["isMain"].as_bool().unwrap_or(false))
        .unwrap_or_else(|| panic!("缺少链接工作树：{listed}"));
    assert_eq!(linked_entry["branch"], "feature/wt", "{listed}");
    assert_eq!(linked_entry["isDetached"], false, "{listed}");
    assert_eq!(linked_entry["isBare"], false, "{listed}");
    assert_eq!(linked_entry["isLocked"], false, "{listed}");
    assert_eq!(linked_entry["isPrunable"], false, "{listed}");
    assert_eq!(
        linked_entry["commitHash"].as_str().map(str::len),
        Some(40),
        "{listed}"
    );

    let clean = fixture.call("git/worktree-removal", json!({ "path": destination }));
    assert_eq!(clean["available"], true, "{clean}");
    assert_eq!(clean["canRemove"], true, "{clean}");
    assert_eq!(clean["isClean"], true, "{clean}");
    assert_eq!(clean["hasActiveTerminal"], false, "{clean}");
    assert!(clean.get("reason").is_none(), "{clean}");

    std::fs::write(linked.join("dirty.txt"), "dirty\n").expect("写入脏文件");
    let dirty = fixture.call("git/worktree-removal", json!({ "path": destination }));
    assert_eq!(dirty["available"], true, "{dirty}");
    assert_eq!(dirty["canRemove"], false, "{dirty}");
    assert_eq!(dirty["isClean"], false, "{dirty}");
    assert!(dirty["reason"].as_str().is_some(), "{dirty}");

    let refused = fixture.call("git/worktree-remove", json!({ "path": destination }));
    assert_eq!(refused["available"], true, "{refused}");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["reason"].as_str().is_some(), "{refused}");
    assert_eq!(
        refused["worktrees"]["worktrees"].as_array().map(Vec::len),
        Some(2),
        "{refused}"
    );

    std::fs::remove_file(linked.join("dirty.txt")).expect("清理脏文件");
    let removed = fixture.call("git/worktree-remove", json!({ "path": destination }));
    assert_eq!(removed["available"], true, "{removed}");
    assert_eq!(removed["ok"], true, "{removed}");
    assert_eq!(
        removed["worktrees"]["worktrees"].as_array().map(Vec::len),
        Some(1),
        "{removed}"
    );
}

#[test]
fn bridge_git_reset_rollback_operation_and_conflicts_shapes() {
    let fixture = Fixture::with_repository();
    let base = fixture.commit_file("base.txt", "base\n", "test: base");
    fixture.commit_file("base.txt", "second\n", "test: second");
    std::fs::write(fixture.root.join("base.txt"), "workspace dirty\n").expect("修改");
    std::fs::write(fixture.root.join("untracked.txt"), "untracked\n").expect("未跟踪");

    let invalid_target = fixture.call("git/reset", json!({ "target": "  " }));
    assert_eq!(invalid_target["available"], true, "{invalid_target}");
    assert_eq!(invalid_target["reset"], false, "{invalid_target}");
    assert!(
        invalid_target["reason"].as_str().is_some(),
        "{invalid_target}"
    );
    let invalid_mode = fixture.call("git/reset", json!({ "target": "HEAD", "mode": "Sideways" }));
    assert_eq!(invalid_mode["reset"], false, "{invalid_mode}");
    assert!(invalid_mode["reason"].as_str().is_some(), "{invalid_mode}");

    let rollback = fixture.call(
        "git/rollback",
        json!({ "paths": ["base.txt"], "deleteLocallyAddedFiles": false }),
    );
    assert_eq!(rollback["available"], true, "{rollback}");
    assert_eq!(rollback["rolledBack"], true, "{rollback}");
    assert_eq!(rollback["paths"], json!(["base.txt"]), "{rollback}");
    assert_eq!(rollback["deleteLocallyAddedFiles"], false, "{rollback}");
    assert_eq!(rollback["recycled"], false, "{rollback}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("base.txt")).unwrap(),
        "second\n"
    );

    let stale = fixture.call("git/rollback", json!({ "path": "base.txt" }));
    assert_eq!(stale["available"], true, "{stale}");
    assert_eq!(stale["rolledBack"], false, "{stale}");
    assert!(stale["reason"].as_str().is_some(), "{stale}");

    let missing = fixture
        .try_call("git/rollback", json!({}))
        .expect_err("缺路径应走顶层校验错误");
    assert!(missing.contains("path 或 paths"), "{missing}");

    let operation = fixture.call("git/operation", json!({}));
    assert_eq!(operation["available"], true, "{operation}");
    assert_eq!(operation["ok"], true, "{operation}");
    assert!(operation.get("reason").is_none(), "{operation}");
    let session = &operation["session"];
    assert_eq!(session["kind"], "None", "{operation}");
    assert_eq!(session["inProgress"], false, "{operation}");
    assert_eq!(session["hasConflicts"], false, "{operation}");
    assert_eq!(session["branch"], "main", "{operation}");
    assert_eq!(session["canContinue"], false, "{operation}");
    assert_eq!(session["canSkip"], false, "{operation}");
    assert_eq!(session["canAbort"], false, "{operation}");
    assert_eq!(session["supportsContinue"], false, "{operation}");
    assert_eq!(session["conflicts"], json!([]), "{operation}");

    let conflicts = fixture.call("git/conflicts", json!({}));
    assert_eq!(conflicts["available"], true, "{conflicts}");
    assert_eq!(conflicts["operation"], "None", "{conflicts}");
    assert_eq!(conflicts["hasConflicts"], false, "{conflicts}");
    assert_eq!(conflicts["files"], json!([]), "{conflicts}");

    let reset = fixture.call("git/reset", json!({ "target": base, "mode": "hard" }));
    assert_eq!(reset["available"], true, "{reset}");
    assert_eq!(reset["reset"], true, "{reset}");
    assert_eq!(reset["target"], base, "{reset}");
    assert_eq!(reset["mode"], "Hard", "{reset}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("base.txt")).unwrap(),
        "base\n"
    );
}

#[test]
fn bridge_git_clone_and_fetch_parameter_validation() {
    let fixture = Fixture::plain();
    let missing_source = fixture.call("git/clone", json!({ "destination": "ignored" }));
    assert_eq!(missing_source["available"], false, "{missing_source}");
    assert_eq!(missing_source["field"], "source", "{missing_source}");
    assert!(
        missing_source["reason"].as_str().is_some(),
        "{missing_source}"
    );

    let missing_destination = fixture.call("git/clone", json!({ "source": "remote" }));
    assert_eq!(
        missing_destination["field"], "destination",
        "{missing_destination}"
    );

    let bad_depth = fixture.call(
        "git/clone",
        json!({ "source": "remote", "destination": "x", "depth": 0 }),
    );
    assert_eq!(bad_depth["field"], "depth", "{bad_depth}");

    let occupied = fixture.root.join("occupied");
    std::fs::create_dir_all(&occupied).unwrap();
    std::fs::write(occupied.join("inside.txt"), "x").unwrap();
    let non_empty = fixture.call(
        "git/clone",
        json!({ "source": "remote", "destination": occupied.to_string_lossy() }),
    );
    assert_eq!(non_empty["available"], false, "{non_empty}");
    assert_eq!(non_empty["field"], "destination", "{non_empty}");
    assert!(non_empty["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("不为空")));

    let cancel_missing = fixture.call("git/fetch-cancel", json!({ "requestId": 999 }));
    assert_eq!(cancel_missing, json!({ "cancelled": false }));
    let cancel_zero = fixture.call("git/fetch-cancel", json!({}));
    assert_eq!(cancel_zero, json!({ "cancelled": false }));

    let no_repo = fixture.call("git/fetch", json!({ "requestId": 7 }));
    assert_eq!(no_repo["available"], false, "{no_repo}");
    assert!(no_repo["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("不是带工作区的 Git 仓库")));
}

#[test]
fn bridge_git_write_cancel_without_active_operation_is_reported() {
    let fixture = Fixture::plain();
    let result = fixture.call("write/cancel", json!({}));
    assert_eq!(result["available"], true, "{result}");
    assert_eq!(result["cancelled"], false, "{result}");
    assert!(result["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("没有可取消")));
}

#[test]
fn bridge_git_metadata_watcher_emits_git_metadata_event_only_after_repository_is_used() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    assert!(
        fixture.events.lock().unwrap().is_empty(),
        "未使用仓库前不启动监视"
    );
    let status = fixture.call("git/status", json!({}));
    assert_eq!(status["isRepository"], true, "{status}");

    // 外部 Git 改动只动 .git（不写工作区），由按需建立的 GitMetadataWatcher 推送。
    git(&fixture.root, &["tag", "external-tag"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut observed = false;
    while Instant::now() < deadline {
        if fixture
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, payload)| {
                name == "workspace-changed"
                    && payload["gitMetadata"] == true
                    && payload["files"] == json!([])
            })
        {
            observed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        observed,
        "外部 git 元数据变化应触发 workspace-changed/gitMetadata"
    );
}

#[test]
fn bridge_git_write_invalidates_cached_status_immediately() {
    let fixture = Fixture::with_repository();
    let base = fixture.commit_file("base.txt", "base\n", "test: base");
    std::fs::write(fixture.root.join("base.txt"), "next\n").expect("修改");
    let before = fixture.call("git/status", json!({}));
    assert_eq!(before["headCommit"], base, "{before}");
    assert!(before["files"]
        .as_array()
        .is_some_and(|files| files.iter().any(|file| file["path"] == "base.txt")));

    let created = fixture.call(
        "git/commit-create",
        json!({ "message": "feat: 缓存失效", "paths": ["base.txt"] }),
    );
    assert_eq!(created["committed"], true, "{created}");
    let after = fixture.call("git/status", json!({}));
    assert_eq!(after["headCommit"], created["commitHash"], "{after}");
    assert_eq!(
        after["files"],
        json!([]),
        "写后必须立即失效 status 缓存：{after}"
    );
}

#[test]
fn bridge_git_configured_path_change_invalidates_resolution_cache() {
    let fixture = Fixture::plain();
    let detected = fixture.call("git/detect", json!({}));
    assert_eq!(detected["available"], true, "{detected}");
    let valid_path = detected["path"].as_str().expect("Git 路径").to_owned();

    fixture.write_settings(json!({
        "gitExecutablePath": "C:\\augit-does-not-exist\\missing-git.exe",
    }));
    let invalid = fixture.call("git/detect", json!({}));
    assert_eq!(invalid["available"], false, "{invalid}");
    assert!(invalid["reason"].is_string(), "{invalid}");

    fixture.write_settings(json!({ "gitExecutablePath": valid_path }));
    let restored = fixture.call("git/detect", json!({}));
    assert_eq!(restored["available"], true, "{restored}");
    assert_eq!(restored["path"], valid_path, "{restored}");
}

#[test]
fn bridge_git_push_and_fetch_roundtrip_with_local_bare_remote() {
    let fixture = Fixture::with_repository();
    let base = fixture.commit_file("base.txt", "base\n", "test: base");
    let remote = fixture._temp.path().join("roundtrip-remote.git");
    git(
        &fixture.root,
        &["init", "--bare", &remote.to_string_lossy()],
    );
    let added = fixture.call(
        "git/remote-write",
        json!({
            "action": "add",
            "name": "origin",
            "fetchUrl": remote.to_string_lossy(),
        }),
    );
    assert_eq!(added["available"], true, "{added}");
    assert_eq!(added["changed"], true, "{added}");
    let remotes_after_add = added["remotes"].as_array().expect("remotes");
    assert_eq!(remotes_after_add.len(), 1, "{added}");
    assert_eq!(remotes_after_add[0]["name"], "origin", "{added}");
    assert!(remotes_after_add[0]["fetchUrl"]
        .as_str()
        .is_some_and(|url| url.replace('\\', "/").ends_with("roundtrip-remote.git")));

    let listed = fixture.call("git/remotes", json!({}));
    assert_eq!(listed["available"], true, "{listed}");
    assert_eq!(listed["remotes"][0]["name"], "origin", "{listed}");
    assert_eq!(
        listed["remotes"][0]["pushUrl"], remotes_after_add[0]["fetchUrl"],
        "{listed}"
    );

    let pushed = fixture.call("git/push", json!({ "remote": "origin", "branch": "main" }));
    assert_eq!(pushed["available"], true, "{pushed}");
    assert_eq!(pushed["pushed"], true, "{pushed}");
    assert_eq!(pushed["branch"], "main", "{pushed}");
    assert!(pushed["remotes"].is_number(), "{pushed}");
    assert!(pushed.get("reason").is_none(), "{pushed}");
    assert_eq!(git_text(&fixture.root, &["rev-parse", "origin/main"]), base);

    let fetched = fixture.call("git/fetch", json!({ "remote": "origin" }));
    assert_eq!(fetched["available"], true, "{fetched}");
    assert_eq!(fetched["fetched"], true, "{fetched}");
    assert_eq!(fetched["branch"], "main", "{fetched}");
    assert!(fetched.get("reason").is_none(), "{fetched}");

    git(
        &fixture.root,
        &["branch", "--set-upstream-to=origin/main", "main"],
    );
    let unpushed = fixture.call("git/unpushed", json!({}));
    assert_eq!(unpushed["available"], true, "{unpushed}");
    assert_eq!(unpushed["ready"], true, "{unpushed}");
    assert_eq!(unpushed["commits"], json!([]), "{unpushed}");
    assert!(unpushed["upstream"].as_str().is_some(), "{unpushed}");

    let removed = fixture.call(
        "git/remote-write",
        json!({ "action": "delete", "name": "origin" }),
    );
    assert_eq!(removed["changed"], true, "{removed}");
    assert_eq!(removed["remotes"], json!([]), "{removed}");
}

#[test]
fn bridge_git_checkout_failure_reports_overwrite_risk_for_tracked_and_untracked_files() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    git(&fixture.root, &["switch", "-c", "feature"]);
    fixture.commit_file("base.txt", "feature\n", "feat: tracked change");
    fixture.commit_file("untracked.txt", "feature tracked\n", "feat: add file");
    git(&fixture.root, &["switch", "main"]);

    std::fs::write(fixture.root.join("base.txt"), "local\n").expect("修改已跟踪文件");
    let tracked = fixture.call(
        "git/checkout",
        json!({ "name": "feature", "kind": "branch" }),
    );
    assert_eq!(tracked["available"], true, "{tracked}");
    assert_eq!(tracked["switched"], false, "{tracked}");
    assert_eq!(tracked["overwriteRisk"], true, "{tracked}");
    assert_eq!(tracked["overwritePaths"], json!(["base.txt"]), "{tracked}");
    assert!(tracked["reason"].as_str().is_some(), "{tracked}");
    assert_eq!(
        git_text(&fixture.root, &["branch", "--show-current"]),
        "main"
    );

    git(&fixture.root, &["restore", "base.txt"]);
    std::fs::write(fixture.root.join("untracked.txt"), "local untracked\n")
        .expect("写入未跟踪文件");
    let untracked = fixture.call(
        "git/checkout",
        json!({ "name": "feature", "kind": "branch" }),
    );
    assert_eq!(untracked["switched"], false, "{untracked}");
    assert_eq!(untracked["overwriteRisk"], true, "{untracked}");
    assert_eq!(
        untracked["overwritePaths"],
        json!(["untracked.txt"]),
        "{untracked}"
    );

    // 失败不改变 HEAD；清理未跟踪冲突后检出成功并回读真实状态。
    std::fs::remove_file(fixture.root.join("untracked.txt")).expect("清理未跟踪文件");
    let switched = fixture.call(
        "git/checkout",
        json!({ "name": "feature", "kind": "branch" }),
    );
    assert_eq!(switched["switched"], true, "{switched}");
    assert_eq!(switched["branch"], "feature", "{switched}");
    assert_eq!(
        git_text(&fixture.root, &["branch", "--show-current"]),
        "feature"
    );
}

#[test]
fn bridge_git_write_cancel_waits_for_git_process_to_stop_and_releases_queue() {
    let fixture = Fixture::with_repository();
    let base = fixture.commit_file("base.txt", "base\n", "test: base");
    std::fs::write(fixture.root.join("base.txt"), "dirty\n").expect("修改");
    let hook = fixture.root.join(".git/hooks/pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho started > hook-started.txt\nsleep 20\necho finished > hook-finished.txt\n",
    )
    .expect("写入 pre-commit hook");
    try_make_hook_executable(&hook);

    let handler = Arc::clone(&fixture.handler);
    let running = std::thread::spawn(move || {
        handler
            .handle(
                "git/commit-create",
                &json!({ "message": "feat: 取消测试", "paths": ["base.txt"] }),
                &CancelToken::new(),
            )
            .expect("commit-create 应被处理")
            .expect("cancel 通过结构化结果返回")
    });
    assert!(
        wait_for_file(
            &fixture.root.join("hook-started.txt"),
            Duration::from_secs(10)
        ),
        "真实 git commit 未启动 pre-commit hook"
    );
    assert!(!running.is_finished(), "hook 阻塞期间写操作应保持进行中");
    let started = Instant::now();
    let cancelled = fixture.call("write/cancel", json!({}));
    let elapsed = started.elapsed();
    assert_eq!(cancelled["available"], true, "{cancelled}");
    assert_eq!(cancelled["cancelled"], true, "{cancelled}");
    assert!(
        cancelled.get("reason").is_none(),
        "取消成功不返回失败原因：{cancelled}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "取消应等待进程停止后及时返回：{elapsed:?}"
    );

    let result = running.join().expect("提交线程不应 panic");
    assert_eq!(result["available"], true, "{result}");
    assert_eq!(result["cancelled"], true, "{result}");
    assert_eq!(result["reason"], "操作已取消。", "{result}");
    std::thread::sleep(Duration::from_millis(350));
    assert!(
        !fixture.root.join("hook-finished.txt").exists(),
        "write/cancel 返回时 hook 子进程仍在运行"
    );

    let status = fixture.call("git/status", json!({}));
    assert_eq!(
        status["headCommit"], base,
        "取消的提交不得移动 HEAD：{status}"
    );
    assert!(
        status["files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|file| file["path"] == "base.txt")),
        "{status}"
    );
    let no_active = fixture.call("write/cancel", json!({}));
    assert_eq!(no_active["cancelled"], false, "{no_active}");

    std::fs::remove_file(&hook).expect("移除测试 hook");
    let tag = fixture.call(
        "git/tag",
        json!({ "action": "create", "name": "after-cancel" }),
    );
    assert_eq!(tag["changed"], true, "取消后写队列应可继续使用：{tag}");
}

#[test]
fn bridge_git_fetch_cancel_is_scoped_by_request_id_and_stops_upload_pack() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    let remote = fixture._temp.path().join("remote.git");
    git(
        &fixture.root,
        &["init", "--bare", &remote.to_string_lossy()],
    );
    let added = fixture.call(
        "git/remote-write",
        json!({
            "action": "add",
            "name": "origin",
            "fetchUrl": remote.to_string_lossy(),
        }),
    );
    assert_eq!(added["changed"], true, "{added}");
    assert_eq!(added["remotes"][0]["name"], "origin", "{added}");

    let marker = fixture._temp.path().join("upload-started.txt");
    let finished = fixture._temp.path().join("upload-finished.txt");
    let script = fixture._temp.path().join("fake-upload-pack.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho started > '{}'\nsleep 20\necho finished > '{}'\nexit 1\n",
            unix_path(&marker),
            unix_path(&finished)
        ),
    )
    .expect("写入 upload-pack 测试脚本");
    let upload_pack = format!("sh '{}'", unix_path(&script));
    git(
        &fixture.root,
        &["config", "remote.origin.uploadpack", &upload_pack],
    );

    let handler = Arc::clone(&fixture.handler);
    let running = std::thread::spawn(move || {
        handler
            .handle(
                "git/fetch",
                &json!({ "requestId": 4242 }),
                &CancelToken::new(),
            )
            .expect("git/fetch 应被处理")
            .expect("fetch 取消通过结构化结果返回")
    });
    assert!(
        wait_for_file(&marker, Duration::from_secs(10)),
        "git fetch 未启动自定义 upload-pack"
    );
    assert!(
        !running.is_finished(),
        "upload-pack 阻塞期间 fetch 应保持进行中"
    );

    let other = fixture.call("git/fetch-cancel", json!({ "requestId": 4241 }));
    assert_eq!(
        other,
        json!({ "cancelled": false }),
        "不得误取消其他 requestId"
    );
    let cancelled = fixture.call("git/fetch-cancel", json!({ "requestId": 4242 }));
    assert_eq!(cancelled, json!({ "cancelled": true }));
    let result = running.join().expect("fetch 线程不应 panic");
    assert_eq!(result["available"], true, "{result}");
    assert_eq!(result["fetched"], false, "{result}");
    assert!(result["reason"].as_str().is_some(), "{result}");
    let again = fixture.call("git/fetch-cancel", json!({ "requestId": 4242 }));
    assert_eq!(
        again,
        json!({ "cancelled": false }),
        "fetch 结束后应清理登记"
    );
    std::thread::sleep(Duration::from_millis(350));
    assert!(
        !finished.exists(),
        "fetch-cancel 返回后 upload-pack 子进程仍在运行"
    );
}

#[test]
fn bridge_git_conflict_session_fields_and_abort_refresh_repository_snapshot() {
    let fixture = Fixture::with_repository();
    fixture.commit_file("base.txt", "base\n", "test: base");
    git(&fixture.root, &["switch", "-c", "feature"]);
    fixture.commit_file("base.txt", "feature\n", "feat: feature side");
    git(&fixture.root, &["switch", "main"]);
    fixture.commit_file("base.txt", "main\n", "fix: main side");
    let merge = Command::new("git")
        .args(["merge", "feature"])
        .current_dir(&fixture.root)
        .output()
        .expect("运行 git merge");
    assert!(!merge.status.success(), "两个分支修改同一行应产生合并冲突");

    let status = fixture.call("git/status", json!({}));
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["operation"], "Merge", "{status}");
    assert_eq!(status["hasConflicts"], true, "{status}");
    let conflicted = status["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "base.txt")
        .unwrap_or_else(|| panic!("冲突文件缺失：{status}"));
    assert_eq!(conflicted["kind"], "Unmerged", "{conflicted}");
    assert_eq!(conflicted["name"], "base.txt", "{conflicted}");
    assert_eq!(conflicted["directory"], "", "{conflicted}");

    let conflicts = fixture.call("git/conflicts", json!({}));
    assert_eq!(conflicts["available"], true, "{conflicts}");
    assert_eq!(conflicts["operation"], "Merge", "{conflicts}");
    assert_eq!(conflicts["hasConflicts"], true, "{conflicts}");
    assert_eq!(
        conflicts["files"],
        json!([{ "path": "base.txt", "name": "base.txt", "directory": "" }]),
        "{conflicts}"
    );

    let operation = fixture.call("git/operation", json!({}));
    assert_eq!(operation["available"], true, "{operation}");
    assert_eq!(operation["ok"], true, "{operation}");
    let session = &operation["session"];
    assert_eq!(session["kind"], "Merge", "{operation}");
    assert_eq!(session["inProgress"], true, "{operation}");
    assert_eq!(session["hasConflicts"], true, "{operation}");
    assert_eq!(session["branch"], "main", "{operation}");
    assert_eq!(session["canAbort"], true, "{operation}");
    assert_eq!(session["supportsContinue"], true, "{operation}");
    let session_conflicts = session["conflicts"].as_array().expect("session conflicts");
    let conflict_info = session_conflicts
        .iter()
        .find(|file| file["path"] == "base.txt")
        .unwrap_or_else(|| panic!("会话冲突文件缺失：{operation}"));
    assert_eq!(conflict_info["hasAncestor"], true, "{operation}");
    assert_eq!(conflict_info["hasYours"], true, "{operation}");
    assert_eq!(conflict_info["hasTheirs"], true, "{operation}");

    let aborted = fixture.call("git/operation-action", json!({ "action": "abort" }));
    assert_eq!(aborted["available"], true, "{aborted}");
    assert_eq!(aborted["ok"], true, "{aborted}");
    assert!(aborted.get("reason").is_none(), "{aborted}");
    assert_eq!(aborted["session"]["inProgress"], false, "{aborted}");
    assert_eq!(aborted["session"]["kind"], "None", "{aborted}");

    // abort 后必须重新探测仓库快照，而不是复用冲突时的操作类型。
    let status_after = fixture.call("git/status", json!({}));
    assert_eq!(status_after["operation"], "None", "{status_after}");
    assert_eq!(status_after["hasConflicts"], false, "{status_after}");
    assert_eq!(status_after["files"], json!([]), "{status_after}");
    let conflicts_after = fixture.call("git/conflicts", json!({}));
    assert_eq!(conflicts_after["operation"], "None", "{conflicts_after}");
    assert_eq!(conflicts_after["files"], json!([]), "{conflicts_after}");
}
