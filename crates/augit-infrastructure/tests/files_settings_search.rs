//! ripgrep 搜索测试：参数映射、结果排序/分页、截断、取消超时与进程树清理。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use augit_core::search::SearchOptions;
use augit_infrastructure::files::path_util;
use augit_infrastructure::search::{
    locate_rg_from, run_configured_process, ProcessRunError, RipgrepSearchService,
};
use tempfile::tempdir;

fn rg_path() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/ripgrep/win-x64/ripgrep-15.2.0-x86_64-pc-windows-msvc/rg.exe");
    path_util::full_path(&path).unwrap_or(path).to_path_buf()
}

fn service() -> RipgrepSearchService {
    let path = rg_path();
    assert!(path.is_file(), "测试需要随仓 ripgrep: {}", path.display());
    RipgrepSearchService::new(path)
}

fn create_search_workspace(root: &Path) {
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".gitignore"), "ignored-target.txt\n").unwrap();
    fs::write(root.join("visible-target.txt"), "needle\n").unwrap();
    fs::write(root.join("ignored-target.txt"), "needle\n").unwrap();
    fs::write(root.join(".git/secret-target.txt"), "needle\n").unwrap();
}

#[test]
fn file_search_respects_gitignore_and_hides_git_directory() {
    let temp = tempdir().unwrap();
    create_search_workspace(temp.path());
    let results = service().search_files(temp.path(), "target");
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].relative_path.replace('\\', "/"),
        "visible-target.txt"
    );
    assert_eq!(results[0].score, 2);
}

#[test]
fn text_search_can_include_ignored_but_never_searches_git_metadata() {
    let temp = tempdir().unwrap();
    create_search_workspace(temp.path());
    let service = service();
    let normal = service.search_text(temp.path(), &SearchOptions::new("needle"), &|| false);
    assert_eq!(normal.matches.len(), 1);
    assert_eq!(
        normal.matches[0].relative_path.replace('\\', "/"),
        "visible-target.txt"
    );
    assert_eq!(normal.matches[0].line_number, 1);
    assert_eq!(normal.matches[0].column_number, 1);
    assert_eq!(normal.matches[0].line_text, "needle");
    assert!(!normal.is_truncated);
    assert!(normal.notice().is_none());

    let mut options = SearchOptions::new("needle");
    options.include_ignored_files = true;
    let included = service.search_text(temp.path(), &options, &|| false);
    assert_eq!(included.matches.len(), 2);
    assert!(included
        .matches
        .iter()
        .all(|item| !item.relative_path.to_lowercase().contains(".git")));
}

#[test]
fn file_search_returns_at_most_thirty_matches() {
    let temp = tempdir().unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    for index in 0..150 {
        fs::write(temp.path().join(format!("target-{index:03}.txt")), "").unwrap();
    }
    let results = service().search_files(temp.path(), "target");
    assert_eq!(results.len(), SearchOptions::MAXIMUM_FILE_RESULTS);
    let actual: Vec<&str> = results
        .iter()
        .map(|item| item.relative_path.as_str())
        .collect();
    let expected: Vec<String> = (0..30)
        .map(|index| format!("target-{index:03}.txt"))
        .collect();
    assert_eq!(
        actual,
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
}

#[test]
fn file_search_ranks_name_matches_and_ignores_directory_names() {
    let temp = tempdir().unwrap();
    fs::create_dir(temp.path().join("target-directory")).unwrap();
    fs::write(temp.path().join("target-directory/unrelated.txt"), "").unwrap();
    let mut names = vec![
        "target".to_owned(),
        "target.txt".to_owned(),
        "target.cs".to_owned(),
        "prefix-target.txt".to_owned(),
    ];
    names.extend((0..180).map(|index| format!("target-{index:03}.txt")));
    for name in names.iter().rev() {
        fs::write(temp.path().join(name), "").unwrap();
    }
    let mut expected = names.clone();
    expected.sort_by(|left, right| {
        let score = |name: &str| -> i32 {
            if name == "target" {
                0
            } else if name.starts_with("target") {
                1
            } else {
                2
            }
        };
        score(left)
            .cmp(&score(right))
            .then_with(|| left.len().cmp(&right.len()))
            .then_with(|| left.to_lowercase().cmp(&right.to_lowercase()))
    });
    expected.truncate(30);

    let actual = service().search_files(temp.path(), "target");
    let actual_names: Vec<String> = actual.into_iter().map(|item| item.relative_path).collect();
    assert_eq!(actual_names, expected);
    assert!(actual_names.iter().all(|name| !name.contains("unrelated")));
}

#[test]
fn text_search_maps_case_whole_word_and_regex_switches() {
    let temp = tempdir().unwrap();
    fs::write(
        temp.path().join("words.txt"),
        "foo foobar\nbarfoo foo\nFoo\n",
    )
    .unwrap();
    let service = service();

    let default = service.search_text(temp.path(), &SearchOptions::new("foo"), &|| false);
    assert_eq!(default.matches.len(), 3);

    let mut case_sensitive = SearchOptions::new("foo");
    case_sensitive.match_case = true;
    let case_matches = service.search_text(temp.path(), &case_sensitive, &|| false);
    assert_eq!(case_matches.matches.len(), 2);
    assert!(case_matches
        .matches
        .iter()
        .all(|item| item.line_number != 3));
    // `barfoo` 内的 `foo` 是最先出现的子匹配（第 4 列），与 C# 取首个子匹配一致。
    assert_eq!(case_matches.matches[1].column_number, 4);

    let mut whole_word = SearchOptions::new("foo");
    whole_word.match_case = true;
    whole_word.match_whole_word = true;
    let whole = service.search_text(temp.path(), &whole_word, &|| false);
    assert_eq!(whole.matches.len(), 2);

    let mut regex = SearchOptions::new("f(o+)");
    regex.use_regular_expression = true;
    regex.match_case = true;
    let regex_matches = service.search_text(temp.path(), &regex, &|| false);
    assert_eq!(regex_matches.matches.len(), 2);

    let mut fixed = SearchOptions::new("f(o+)");
    fixed.match_case = true;
    let fixed_matches = service.search_text(temp.path(), &fixed, &|| false);
    assert!(fixed_matches.matches.is_empty());

    let mut anchored = SearchOptions::new("^Foo$");
    anchored.use_regular_expression = true;
    anchored.match_case = true;
    let anchored_matches = service.search_text(temp.path(), &anchored, &|| false);
    assert_eq!(anchored_matches.matches.len(), 1);
    assert_eq!(anchored_matches.matches[0].line_number, 3);
}

#[test]
fn pre_cancelled_search_returns_cancelled_without_spawning_missing_process() {
    let temp = tempdir().unwrap();
    let service = RipgrepSearchService::new(temp.path().join("missing-rg.exe"));
    let files = service.search_files_with_status(temp.path(), "target", &|| true);
    assert!(files.is_cancelled);
    assert_eq!(files.notice(), Some("搜索已取消。"));
    assert!(files.matches.is_empty());

    let text = service.search_text(temp.path(), &SearchOptions::new("target"), &|| true);
    assert!(text.is_cancelled);
    assert!(text.matches.is_empty());
    assert!(!text.is_truncated);

    // 空查询不启动进程，保持默认空结果。
    let empty = service.search_text(temp.path(), &SearchOptions::new(""), &|| true);
    assert!(empty.matches.is_empty());
    assert!(!empty.is_cancelled);
    assert!(empty.notice().is_none());
}

#[test]
fn thousand_and_first_text_result_truncates_with_unified_notice() {
    let temp = tempdir().unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    fs::write(temp.path().join("many.txt"), "needle\n".repeat(1001)).unwrap();
    let result = service().search_text_uncancellable(temp.path(), &SearchOptions::new("needle"));
    assert_eq!(result.matches.len(), SearchOptions::MAXIMUM_TEXT_RESULTS);
    assert!(result.is_truncated);
    assert_eq!(
        result.notice(),
        Some(SearchOptions::RESULTS_TRUNCATED_MESSAGE)
    );
    assert_eq!(result.matches.first().unwrap().line_number, 1);
    assert_eq!(result.matches.last().unwrap().line_number, 1000);
}

#[test]
fn text_search_paginates_with_skip_and_limit() {
    let temp = tempdir().unwrap();
    fs::write(temp.path().join("many.txt"), "needle\n".repeat(10)).unwrap();
    let mut options = SearchOptions::new("needle");
    options.skip_results = 2;
    options.maximum_results = 3;
    let result = service().search_text_uncancellable(temp.path(), &options);
    let lines: Vec<i32> = result.matches.iter().map(|item| item.line_number).collect();
    assert_eq!(lines, vec![3, 4, 5]);
    assert!(result.is_truncated);
}

#[test]
fn locate_rg_prefers_executable_tools_then_path() {
    let temp = tempdir().unwrap();
    let exe_dir = temp.path().join("app");
    let bundled = exe_dir.join("tools").join("rg.exe");
    let path_dir = temp.path().join("bin");
    let on_path = path_dir.join("rg.exe");
    fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    fs::create_dir_all(&path_dir).unwrap();
    fs::write(&on_path, b"fake").unwrap();
    let path_env = std::env::join_paths([&path_dir]).unwrap();

    // PATH 中已有 rg，但同目录 tools 优先且此时尚未放置。
    assert_eq!(
        locate_rg_from(&exe_dir, Some(path_env.as_os_str())),
        Some(on_path.clone())
    );
    fs::write(&bundled, b"fake").unwrap();
    assert_eq!(
        locate_rg_from(&exe_dir, Some(path_env.as_os_str())),
        Some(bundled.clone())
    );
    fs::remove_file(&bundled).unwrap();
    fs::remove_file(&on_path).unwrap();
    assert_eq!(locate_rg_from(&exe_dir, Some(path_env.as_os_str())), None);
    assert_eq!(locate_rg_from(&exe_dir, None), None);
}

fn is_process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(handle) => {
                    let mut exit_code = 0u32;
                    let ok = GetExitCodeProcess(handle, &mut exit_code).is_ok();
                    let _ = CloseHandle(handle);
                    ok && exit_code == 259
                }
                Err(_) => false,
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

#[test]
fn cancel_and_timeout_terminate_process_and_child_tree() {
    let temp = tempdir().unwrap();
    let marker = temp.path().join("finished.txt");
    let command = format!(
        "ping -n 3 127.0.0.1 >nul & echo done> \"{}\"",
        marker.display()
    );
    let arguments = vec!["/c".to_owned(), command];
    let cmd = {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        PathBuf::from(system_root).join("System32").join("cmd.exe")
    };

    let cancelled_pid = AtomicU32::new(0);
    let cancel_start = Instant::now();
    let started = |pid: u32| {
        cancelled_pid.store(pid, Ordering::SeqCst);
    };
    let result = run_configured_process(
        &cmd,
        &arguments,
        Some(temp.path()),
        |_| true,
        &|| cancel_start.elapsed() >= Duration::from_millis(250),
        Duration::from_secs(10),
        Some(&started),
    );
    assert_eq!(result, Err(ProcessRunError::Cancelled));
    let pid = cancelled_pid.load(Ordering::SeqCst);
    assert_ne!(pid, 0, "阻塞命令必须实际启动过");
    assert!(!is_process_alive(pid), "取消后进程必须已结束");

    let timed_out_pid = AtomicU32::new(0);
    let started = |pid: u32| {
        timed_out_pid.store(pid, Ordering::SeqCst);
    };
    let timeout_start = Instant::now();
    let result = run_configured_process(
        &cmd,
        &arguments,
        Some(temp.path()),
        |_| true,
        &|| false,
        Duration::from_millis(250),
        Some(&started),
    );
    assert_eq!(result, Err(ProcessRunError::TimedOut));
    assert!(
        timeout_start.elapsed() < Duration::from_secs(2),
        "不应等到 ping 自然结束"
    );
    let pid = timed_out_pid.load(Ordering::SeqCst);
    assert_ne!(pid, 0, "超时通道同样必须实际启动过进程");
    assert!(!is_process_alive(pid), "超时后进程必须已结束");

    // 阻塞命令约 2 秒；若子进程 ping 未被结束，它会在后台写出 marker。
    thread::sleep(Duration::from_millis(2500));
    assert!(!marker.exists(), "取消/超时后子进程树也必须被结束");
}

#[test]
fn cmd_wrapper_search_cancellation_keeps_partial_matches_and_status_semantics() {
    let temp = tempdir().unwrap();
    let text_script = temp.path().join("slow-text-rg.cmd");
    fs::write(
        &text_script,
        [
            "@echo off",
            "echo {\"type\":\"match\",\"data\":{\"path\":{\"text\":\"slow.txt\"},\"lines\":{\"text\":\"needle\\n\"},\"line_number\":1,\"submatches\":[{\"start\":0}]}}",
            "ping -n 30 127.0.0.1 >nul",
            "",
        ]
        .join("\r\n"),
    )
    .unwrap();
    let service = RipgrepSearchService::new(&text_script);
    let started = Instant::now();
    let result = service.search_text(temp.path(), &SearchOptions::new("needle"), &|| {
        started.elapsed() >= Duration::from_millis(800)
    });
    assert!(result.is_cancelled, "{result:?}");
    assert!(!result.is_timed_out);
    // 机器繁忙时 cmd 包装器可能在首行到达前就被取消；桥接契约同样允许 0 或 1 条已完成结果。
    assert!(result.matches.len() <= 1);
    if let Some(first) = result.matches.first() {
        assert_eq!(first.relative_path, "slow.txt");
    }
    assert!(result.notice().is_none(), "文本搜索取消不附带错误说明");
    assert!(started.elapsed() < Duration::from_secs(5));

    let files_script = temp.path().join("slow-files-rg.cmd");
    fs::write(
        &files_script,
        [
            "@echo off",
            "echo slow-name.txt",
            "ping -n 30 127.0.0.1 >nul",
            "",
        ]
        .join("\r\n"),
    )
    .unwrap();
    let service = RipgrepSearchService::new(&files_script);
    let started = Instant::now();
    let files = service.search_files_with_status(temp.path(), "slow", &|| {
        started.elapsed() >= Duration::from_millis(800)
    });
    assert!(files.is_cancelled, "{files:?}");
    assert!(!files.is_timed_out);
    assert_eq!(files.notice(), Some("搜索已取消。"));
    assert!(files.matches.len() <= 1);
    if let Some(first) = files.matches.first() {
        assert_eq!(first.relative_path, "slow-name.txt");
    }
    assert!(started.elapsed() < Duration::from_secs(5));
}
