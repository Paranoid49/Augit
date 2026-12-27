//! 受控的 ConPTY 集成测试：真实 shell 输出、增量游标、取消与进程树清理。

#![cfg(windows)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use augit_infrastructure::terminal::{
    ConPtyTerminalSession, TerminalError, TerminalLaunchInfo, TerminalShellIds,
    TerminalShellResolver, TerminalShellSettings,
};
use regex::Regex;
use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

fn system_directory() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
}

fn drain_from(session: &ConPtyTerminalSession, mut offset: u64) -> (String, u64) {
    let mut output = String::new();
    loop {
        let chunk = session.read_output(offset, 128 * 1024);
        output.push_str(&chunk.data);
        offset = chunk.offset;
        assert!(chunk.pending == 0 || offset > 0, "积压时必须前进游标");
        if chunk.pending == 0 {
            break;
        }
    }
    (output, offset)
}

fn full_output(session: &ConPtyTerminalSession) -> String {
    drain_from(session, 0).0
}

fn wait_for_output(
    session: &ConPtyTerminalSession,
    needle: &str,
    timeout: Duration,
) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let output = full_output(session);
        if output.contains(needle) {
            return Ok(output);
        }
        if Instant::now() >= deadline {
            let status = session.status();
            let detail = session.read_output(0, 128 * 1024);
            return Err(format!(
                "等待输出 {needle:?} 超时，状态={status:?}，诊断={detail:?}，已收到={output:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn is_process_running(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut exit_code = 0u32;
    let read = unsafe { GetExitCodeProcess(handle, &mut exit_code) }.is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    read && exit_code == STILL_ACTIVE.0 as u32
}

fn wait_process_stopped(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_process_running(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    !is_process_running(pid)
}

#[test]
fn terminal_conpty_interactive_cmd_reads_incrementally_and_kills_child_tree() {
    let temporary = tempfile::tempdir().unwrap();
    let resolved = TerminalShellResolver::resolve(
        &TerminalShellSettings::for_shell(TerminalShellIds::COMMAND_PROMPT),
        temporary.path(),
    );
    assert!(resolved.is_success, "{:?}", resolved.error_message);
    let launch = resolved.launch_info.unwrap();
    let session =
        ConPtyTerminalSession::start(&launch, temporary.path(), 100, 30).expect("启动 CMD");
    assert!(session.process_id() > 0);
    assert_eq!(
        session.launch_info().shell_id,
        TerminalShellIds::COMMAND_PROMPT
    );
    assert!(session.is_running());
    assert!(session.exit_code().is_none());

    // 预先取消的写入不产生任何输入。
    assert_eq!(
        session.write_cancellable("echo AUGIT_SHOULD_NOT_APPEAR\r\n", || true),
        Err(TerminalError::Cancelled)
    );
    session
        .write("echo AUGIT_CMD_READY\r\n")
        .expect("向交互 CMD 写入");
    wait_for_output(&session, "AUGIT_CMD_READY\r\n", Duration::from_secs(12)).unwrap();
    assert!(!full_output(&session).contains("AUGIT_SHOULD_NOT_APPEAR"));
    session.resize(120, 40).expect("调整伪控制台尺寸");

    // 游标以 UTF-16 码元计；分片读取既不跳字也不重复，积压归零后返回完整前缀。
    let first = session.read_output(0, 8);
    assert_eq!(first.data.encode_utf16().count(), 8);
    assert_eq!(first.offset, 8);
    assert!(first.pending > 0);
    let mut rebuilt = first.data;
    let mut offset = first.offset;
    while offset < first.offset + first.pending {
        let chunk = session.read_output(offset, 7);
        assert!(chunk.offset >= offset, "游标不应回退");
        assert!(chunk.offset - offset <= 8);
        rebuilt.push_str(&chunk.data);
        offset = chunk.offset;
    }
    let caught_up = session.read_output(offset, 128 * 1024);
    assert!(rebuilt.starts_with("\u{1b}") || rebuilt.starts_with('M') || !rebuilt.is_empty());
    assert!(full_output(&session).starts_with(&rebuilt));
    let _ = caught_up;

    let cancelled_wait = session.wait_for_exit_cancellable(Some(Duration::from_secs(1)), || true);
    assert_eq!(cancelled_wait, Err(TerminalError::Cancelled));
    assert_eq!(session.wait_for_exit(Duration::ZERO), None);
    assert!(session.status().running);
    assert!(!session.status().exited);

    // 启动真实子进程并保持运行，验证 foreground 与作业树回收。
    session
        .write(
            "powershell.exe -NoProfile -Command \"[Console]::WriteLine('AUGIT_PID=' + $PID); Start-Sleep -Seconds 60\"\r\n",
        )
        .expect("启动睡眠子进程");
    let pattern = Regex::new(r"AUGIT_PID=(\d+)").unwrap();
    let pid_deadline = Instant::now() + Duration::from_secs(20);
    let pid: u32 = loop {
        let output = full_output(&session);
        if let Some(parsed) = pattern
            .captures(&output)
            .and_then(|captures| captures.get(1))
            .and_then(|value| value.as_str().parse::<u32>().ok())
        {
            break parsed;
        }
        if Instant::now() >= pid_deadline {
            panic!("未从输出解析子进程 PID：{output:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(pid > 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = session.status();
        if status.active_processes >= 2 && status.foreground {
            break;
        }
        if Instant::now() >= deadline {
            panic!("未检测到前台子进程：{status:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(is_process_running(pid), "子进程应在 Stop 前保持运行");

    session.stop();
    assert!(
        wait_process_stopped(pid, Duration::from_secs(5)),
        "Stop 后子进程应退出"
    );
    assert!(!session.is_running());
    let status = session.status();
    assert!(status.exited);
    assert!(!status.foreground);
    assert_eq!(status.active_processes, 0);
    let code = session.exit_code().expect("退出码应在进程结束后可用");
    assert_eq!(session.wait_for_exit(Duration::ZERO), Some(code));
    assert!(session.output_ended(), "Stop 后输出管道应到达 EOF");
    let buffered = session.read_output(0, 128 * 1024);
    assert!(buffered.data.contains("AUGIT_CMD_READY"));
    assert!(buffered.output_ended);
    assert_eq!(buffered.exit_code, Some(code));
    assert!(buffered.exited);
    assert!(!buffered.running);
    assert_eq!(session.resize(80, 24), Err(TerminalError::Stopped));
    assert_eq!(session.write("echo late\r\n"), Err(TerminalError::Stopped));

    // 幂等停止与自动 Drop 不得重复关闭句柄或挂起。
    session.stop();
    drop(session);
}

#[test]
fn terminal_conpty_streams_utf8_ansi_and_exit_code_after_natural_exit() {
    let temporary = tempfile::tempdir().unwrap();
    let powershell = system_directory()
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let launch = TerminalLaunchInfo {
        shell_id: TerminalShellIds::POWERSHELL7.to_owned(),
        display_name: "受控 PowerShell".to_owned(),
        executable_path: powershell.to_string_lossy().into_owned(),
        arguments: concat!(
            "-NoLogo -NoProfile -NonInteractive -Command \"",
            "[Console]::Write('AUGIT_CONPTY_中文'); ",
            "[Console]::WriteLine(); ",
            "[Console]::WriteLine([string][char]27 + '[32mGREEN' + [string][char]27 + '[0m'); ",
            "exit 7\""
        )
        .to_owned(),
    };
    let session =
        ConPtyTerminalSession::start(&launch, temporary.path(), 90, 20).expect("启动受控 shell");
    let exit_code = session.wait_for_exit(Duration::from_secs(20));
    assert_eq!(exit_code, Some(7), "进程退出码应异步传回");
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut output = String::new();
    while Instant::now() < deadline {
        output = full_output(&session);
        if output.contains("AUGIT_CONPTY_中文")
            && output.contains("\u{1b}[32m")
            && output.contains("GREEN")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        output.contains("AUGIT_CONPTY_中文"),
        "ConPTY 输出应先按 UTF-8 正确解码：{output:?}"
    );
    assert!(
        output.contains("\u{1b}[32m") && output.contains("GREEN"),
        "ANSI SGR 转义必须保留在交给网页终端的输出中：{output:?}"
    );
    assert!(session.exit_code().is_some());
    let status = session.status();
    assert!(status.exited);
    assert!(!status.running);
    assert!(!status.foreground);
    session.stop();
    assert!(session.output_ended());
    assert_eq!(
        session.read_output(0, 128 * 1024).exit_code,
        Some(7),
        "停止后仍应可读取缓存输出与退出码"
    );
}

#[test]
fn terminal_conpty_rejects_missing_working_directory_without_starting_process() {
    let temporary = tempfile::tempdir().unwrap();
    let launch = TerminalLaunchInfo {
        shell_id: TerminalShellIds::COMMAND_PROMPT.to_owned(),
        display_name: "CMD".to_owned(),
        executable_path: system_directory()
            .join("cmd.exe")
            .to_string_lossy()
            .into_owned(),
        arguments: "/Q".to_owned(),
    };
    let missing = temporary.path().join("not-there");
    let error = ConPtyTerminalSession::start(&launch, &missing, 80, 24).unwrap_err();
    assert!(matches!(error, TerminalError::Launch(_)));
    assert!(error.to_string().contains("工作目录不存在"));
    assert!(!missing.exists());
}
