//! Git 子进程运行器：无 shell 参数注入、输出边界、只读超时、取消杀进程树与脱敏。

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use augit_core::git::GitOperationFailureKind;

use super::cancel::GitCancellation;
use super::command_result::{GitCommandMode, GitCommandResult};
use super::sanitizer::sanitize_output;

const DEFAULT_MAXIMUM_OUTPUT_BYTES: usize = 1024 * 1024;
const DEFAULT_QUERY_TIMEOUT_SECONDS: u64 = 30;
const NEWLINE: &str = "\r\n";

#[derive(Debug, Clone)]
struct RunOptions {
    additional_success_exit_codes: Vec<i32>,
    standard_input: Option<String>,
    capture_raw_output: bool,
    timeout_override: Option<Duration>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            additional_success_exit_codes: Vec::new(),
            standard_input: None,
            capture_raw_output: false,
            timeout_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitCommandRunner {
    query_timeout: Duration,
    maximum_output_bytes: usize,
}

impl Default for GitCommandRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl GitCommandRunner {
    pub fn new() -> Self {
        Self {
            query_timeout: Duration::from_secs(DEFAULT_QUERY_TIMEOUT_SECONDS),
            maximum_output_bytes: DEFAULT_MAXIMUM_OUTPUT_BYTES,
        }
    }

    pub fn with_limits(query_timeout: Duration, maximum_output_bytes: usize) -> Self {
        assert!(!query_timeout.is_zero(), "查询超时必须大于零");
        assert!(maximum_output_bytes > 0, "输出上限必须大于零");
        Self {
            query_timeout,
            maximum_output_bytes,
        }
    }

    /// 普通执行：只读查询套用默认 30 秒超时，本地写与网络操作仅响应协作取消。
    pub fn run<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        self.run_core(
            executable_path,
            working_directory,
            arguments,
            mode,
            RunOptions::default(),
            cancel,
        )
    }

    pub fn run_with_additional_success_exit_codes<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        additional_success_exit_codes: &[i32],
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        self.run_core(
            executable_path,
            working_directory,
            arguments,
            mode,
            RunOptions {
                additional_success_exit_codes: additional_success_exit_codes.to_vec(),
                ..RunOptions::default()
            },
            cancel,
        )
    }

    pub fn run_with_standard_input<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        standard_input: &str,
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        self.run_core(
            executable_path,
            working_directory,
            arguments,
            mode,
            RunOptions {
                standard_input: Some(standard_input.to_owned()),
                ..RunOptions::default()
            },
            cancel,
        )
    }

    pub fn run_with_raw_output<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        self.run_core(
            executable_path,
            working_directory,
            arguments,
            mode,
            RunOptions {
                capture_raw_output: true,
                ..RunOptions::default()
            },
            cancel,
        )
    }

    /// 为必须有限返回的单次写操作（如 `git init`）显式指定超时。
    pub fn run_with_timeout<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        timeout: Duration,
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        assert!(!timeout.is_zero(), "显式超时必须大于零");
        self.run_core(
            executable_path,
            working_directory,
            arguments,
            mode,
            RunOptions {
                timeout_override: Some(timeout),
                ..RunOptions::default()
            },
            cancel,
        )
    }

    fn run_core<C, S>(
        &self,
        executable_path: &str,
        working_directory: &str,
        arguments: &[S],
        mode: GitCommandMode,
        options: RunOptions,
        cancel: &C,
    ) -> GitCommandResult
    where
        C: GitCancellation + ?Sized,
        S: AsRef<OsStr>,
    {
        if cancel.is_cancelled() {
            return GitCommandResult::cancelled("Git 操作已取消。", false);
        }

        let mut command = Command::new(executable_path);
        command
            .current_dir(working_directory)
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if options.standard_input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .env("SSH_ASKPASS_REQUIRE", "never");
        if mode == GitCommandMode::LocalQuery {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                return GitCommandResult::failed_to_start(
                    "无法启动 Git，请检查可执行文件路径和权限。",
                );
            }
        };
        #[cfg(windows)]
        let process_job = ProcessJob::attach(&child);

        let stdout = match child.stdout.take() {
            Some(stream) => stream,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return GitCommandResult::failed_to_start("系统未能启动 Git。");
            }
        };
        let stderr = match child.stderr.take() {
            Some(stream) => stream,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return GitCommandResult::failed_to_start("系统未能启动 Git。");
            }
        };

        let maximum = self.maximum_output_bytes;
        let capture_raw_output = options.capture_raw_output;
        let stdout_reader =
            thread::spawn(move || read_bounded(stdout, maximum, capture_raw_output));
        let stderr_reader = thread::spawn(move || read_bounded(stderr, maximum, false));

        if let Some(mut input) = child.stdin.take() {
            if let Some(text) = options.standard_input.as_ref() {
                let _ = input.write_all(text.as_bytes());
            }
            drop(input);
        }

        let timeout_duration = if mode == GitCommandMode::LocalQuery {
            Some(self.query_timeout)
        } else {
            options.timeout_override
        };
        let started = Instant::now();
        let mut timed_out = false;
        let mut was_cancelled = false;
        let mut exit_status = None;

        loop {
            // 取消优先于正常退出，确保预取消和临界取消不被包装成成功。
            if cancel.is_cancelled() {
                was_cancelled = true;
                #[cfg(windows)]
                kill_process_tree(&mut child, process_job.as_ref());
                #[cfg(not(windows))]
                kill_process_tree(&mut child);
                let _ = child.wait();
                break;
            }
            if let Some(duration) = timeout_duration {
                if started.elapsed() >= duration {
                    timed_out = true;
                    #[cfg(windows)]
                    kill_process_tree(&mut child, process_job.as_ref());
                    #[cfg(not(windows))]
                    kill_process_tree(&mut child);
                    let _ = child.wait();
                    break;
                }
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    #[cfg(windows)]
                    kill_process_tree(&mut child, process_job.as_ref());
                    #[cfg(not(windows))]
                    kill_process_tree(&mut child);
                    let _ = child.wait();
                    break;
                }
            }
            let sleep_for = Duration::from_millis(10);
            thread::sleep(sleep_for);
        }

        // 取消或超时后进程树已被强制结束；读取线程应在极短时间内随管道关闭退出。
        // 仍给一个有限等待，避免任何外部逃逸的管道持有者让取消请求无限挂起。
        let (raw_output, raw_error) = if was_cancelled || timed_out {
            (
                join_reader_bounded(stdout_reader, Duration::from_millis(500)),
                join_reader_bounded(stderr_reader, Duration::from_millis(500)),
            )
        } else {
            (
                stdout_reader
                    .join()
                    .unwrap_or_else(|_| BoundedOutput::empty()),
                stderr_reader
                    .join()
                    .unwrap_or_else(|_| BoundedOutput::empty()),
            )
        };

        if was_cancelled || timed_out {
            let timeout = timeout_duration.unwrap_or(self.query_timeout);
            let message = if timed_out && !was_cancelled {
                format!("Git 查询超过 {:.0} 秒，已停止。", timeout.as_secs_f64())
            } else {
                "Git 操作已取消。".to_owned()
            };
            return GitCommandResult {
                exit_code: None,
                standard_output: raw_output.text,
                error_message: message,
                failure_kind: if timed_out && !was_cancelled {
                    GitOperationFailureKind::TimedOut
                } else {
                    GitOperationFailureKind::Cancelled
                },
                is_output_truncated: raw_output.is_truncated,
                is_error_truncated: raw_error.is_truncated,
                raw_standard_output: raw_output.bytes,
            };
        }

        let output = raw_output.text.clone();
        let mut error = sanitize_output(Some(&raw_error.text));
        let stderr_is_empty = error.trim().is_empty();
        if raw_error.is_truncated {
            error = format!("{error}{NEWLINE}Git 错误输出超过上限，已截断。")
                .trim()
                .to_owned();
        }
        let code = exit_status.and_then(|status| status.code());
        if code == Some(0)
            || code.is_some_and(|value| options.additional_success_exit_codes.contains(&value))
        {
            return GitCommandResult {
                exit_code: code,
                standard_output: output,
                error_message: String::new(),
                failure_kind: GitOperationFailureKind::None,
                is_output_truncated: raw_output.is_truncated,
                is_error_truncated: raw_error.is_truncated,
                raw_standard_output: raw_output.bytes,
            };
        }

        let mut failure_output = if error.trim().is_empty() {
            sanitize_output(Some(&output))
        } else {
            error
        };
        if raw_output.is_truncated && stderr_is_empty {
            failure_output = format!("{failure_output}{NEWLINE}Git 输出超过上限，已截断。")
                .trim()
                .to_owned();
        }
        let interactive = requires_interactive_input(&failure_output);
        let failure_kind = if interactive {
            GitOperationFailureKind::InteractiveInputRequired
        } else {
            GitOperationFailureKind::CommandFailed
        };
        let message = if interactive {
            if requires_authentication(&failure_output) {
                "Git 需要认证凭据，图形操作已停止。".to_owned()
            } else {
                "Git 需要交互输入，图形操作已停止。".to_owned()
            }
        } else if failure_output.trim().is_empty() {
            "Git 命令执行失败。".to_owned()
        } else {
            failure_output
        };
        GitCommandResult {
            exit_code: code,
            standard_output: output,
            error_message: message,
            failure_kind,
            is_output_truncated: raw_output.is_truncated,
            is_error_truncated: raw_error.is_truncated,
            raw_standard_output: raw_output.bytes,
        }
    }
}

struct BoundedOutput {
    text: String,
    is_truncated: bool,
    bytes: Option<Vec<u8>>,
}

impl BoundedOutput {
    fn empty() -> Self {
        Self {
            text: String::new(),
            is_truncated: false,
            bytes: None,
        }
    }
}

/// 持续排空管道，只保留前 `maximum` 字节；剩余内容丢弃以防子进程写阻塞。
fn read_bounded<R: Read>(mut stream: R, maximum: usize, capture_bytes: bool) -> BoundedOutput {
    let mut stored: Vec<u8> = Vec::with_capacity(maximum.min(16 * 1024));
    let mut buffer = [0u8; 8192];
    let mut is_truncated = false;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let remaining = maximum.saturating_sub(stored.len());
                if remaining > 0 {
                    let to_store = read.min(remaining);
                    stored.extend_from_slice(&buffer[..to_store]);
                    if to_store < read {
                        is_truncated = true;
                    }
                } else {
                    is_truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&stored).into_owned();
    let bytes = if capture_bytes { Some(stored) } else { None };
    BoundedOutput {
        text,
        is_truncated,
        bytes,
    }
}

fn requires_interactive_input(output: &str) -> bool {
    let lower = output.to_lowercase();
    lower.contains("terminal prompts disabled")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("user interactivity has been disabled")
        || lower.contains("authentication prompts disabled")
}

fn requires_authentication(output: &str) -> bool {
    let lower = output.to_lowercase();
    lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("authentication prompts disabled")
}

fn join_reader_bounded(
    handle: thread::JoinHandle<BoundedOutput>,
    timeout: Duration,
) -> BoundedOutput {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            // 丢弃 JoinHandle 只分离线程；不会阻塞取消结果返回。
            return BoundedOutput::empty();
        }
        thread::sleep(Duration::from_millis(5));
    }
    handle.join().unwrap_or_else(|_| BoundedOutput::empty())
}

#[cfg(windows)]
struct ProcessJob {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl ProcessJob {
    /// 创建关闭即杀死成员的 Job Object，并把刚启动的 Git 子进程加入其中。
    /// 即使 MSYS 中间进程退出导致 `sleep.exe` 被重新挂到其它父进程，它仍留在 Job 内。
    fn attach(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok()?;
        let job = Self { handle };
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured.is_err() {
            return None;
        }
        let process = HANDLE(child.as_raw_handle());
        if unsafe { AssignProcessToJobObject(job.handle, process) }.is_err() {
            return None;
        }
        Some(job)
    }

    fn terminate(&self) {
        unsafe {
            let _ = windows::Win32::System::JobObjects::TerminateJobObject(self.handle, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// 结束整个进程树。Windows 优先终止 Job Object（覆盖被重新挂父的 MSYS 后代），
/// 没有可用 Job 时退回系统 `taskkill /T /F`，并终止直接子进程。
#[cfg(windows)]
fn kill_process_tree(child: &mut Child, job: Option<&ProcessJob>) {
    if let Some(job) = job {
        job.terminate();
    } else {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let pid = child.id().to_string();
        let _ = Command::new("taskkill")
            .args(["/PID", &pid, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
}

#[cfg(not(windows))]
fn kill_process_tree(child: &mut Child) {
    let _ = child.kill();
}
