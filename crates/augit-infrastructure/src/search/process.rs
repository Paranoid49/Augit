//! 启动并管理 ripgrep 子进程：流式读行、有界 stderr、15 秒超时、取消与进程树结束。

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// 与 C# `MaximumErrorCharacters` 对应的 stderr 上限（字节近似字符数）。
pub const PROCESS_ERROR_LIMIT: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRunResult {
    pub exit_code: i32,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessRunError {
    Cancelled,
    TimedOut,
    Failed(String),
}

#[cfg(windows)]
struct JobGuard {
    job: Option<windows::Win32::Foundation::HANDLE>,
}

#[cfg(windows)]
impl JobGuard {
    fn attach(child: &Child) -> Self {
        use std::os::windows::io::AsRawHandle;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok();
        let Some(job) = job else {
            return Self { job: None };
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .is_ok();
        let process_handle = HANDLE(child.as_raw_handle() as *mut std::ffi::c_void);
        let assigned =
            configured && unsafe { AssignProcessToJobObject(job, process_handle) }.is_ok();
        if !assigned {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(job);
            }
            return Self { job: None };
        }
        Self { job: Some(job) }
    }

    fn terminate(&self, child: &mut Child) {
        if let Some(job) = self.job {
            unsafe {
                let _ = windows::Win32::System::JobObjects::TerminateJobObject(job, 1);
            }
        }
        let _ = child.kill();
    }
}

#[cfg(windows)]
impl Drop for JobGuard {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(job);
            }
        }
    }
}

#[cfg(not(windows))]
struct JobGuard;

#[cfg(not(windows))]
impl JobGuard {
    fn attach(_child: &Child) -> Self {
        Self
    }

    fn terminate(&self, child: &mut Child) {
        let _ = child.kill();
    }
}

/// 启动已完整配置的外部命令，逐行交给 `handle_line`；返回 `false` 时提早有界停止并结束整棵进程树。
///
/// 取消与超时同样结束 rg 及其子进程并等待退出；`started` 仅用于测试观察真实 PID。
pub fn run_configured_process<F>(
    program: &Path,
    arguments: &[String],
    working_directory: Option<&Path>,
    mut handle_line: F,
    cancel: &dyn Fn() -> bool,
    timeout: Duration,
    started: Option<&dyn Fn(u32)>,
) -> Result<ProcessRunResult, ProcessRunError>
where
    F: FnMut(&str) -> bool,
{
    if cancel() {
        return Err(ProcessRunError::Cancelled);
    }
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(directory) = working_directory {
        command.current_dir(directory);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|_| ProcessRunError::Failed("搜索进程执行失败。".to_owned()))?;
    if let Some(callback) = started {
        callback(child.id());
    }
    let job = JobGuard::attach(&child);
    let Some(stdout) = child.stdout.take() else {
        job.terminate(&mut child);
        let _ = child.wait();
        return Err(ProcessRunError::Failed("搜索进程执行失败。".to_owned()));
    };
    let Some(stderr) = child.stderr.take() else {
        drop(stdout);
        job.terminate(&mut child);
        let _ = child.wait();
        return Err(ProcessRunError::Failed("搜索进程执行失败。".to_owned()));
    };

    let (line_sender, line_receiver) = mpsc::channel::<String>();
    let stdout_thread = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buffer: Vec<u8> = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while buffer
                        .last()
                        .is_some_and(|byte| *byte == b'\n' || *byte == b'\r')
                    {
                        buffer.pop();
                    }
                    let line = String::from_utf8_lossy(&buffer).into_owned();
                    if line_sender.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let stderr_thread = thread::spawn(move || {
        let mut reader = stderr;
        let mut collected: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    let remaining = PROCESS_ERROR_LIMIT.saturating_sub(collected.len());
                    if remaining > 0 {
                        collected.extend_from_slice(&chunk[..count.min(remaining)]);
                    }
                }
            }
        }
        String::from_utf8_lossy(&collected).trim().to_owned()
    });

    let deadline = Instant::now() + timeout;
    let mut stopped_early = false;
    let mut interruption: Option<ProcessRunError> = None;
    loop {
        if cancel() {
            interruption = Some(ProcessRunError::Cancelled);
            job.terminate(&mut child);
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            interruption = Some(ProcessRunError::TimedOut);
            job.terminate(&mut child);
            break;
        }
        let wait = (deadline - now).min(Duration::from_millis(10));
        match line_receiver.recv_timeout(wait) {
            Ok(line) => {
                if !handle_line(&line) {
                    stopped_early = true;
                    job.terminate(&mut child);
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    let status = if interruption.is_some() || stopped_early {
        child.wait().ok()
    } else {
        loop {
            match child.try_wait() {
                Ok(Some(exit)) => break Some(exit),
                Ok(None) => {
                    if cancel() {
                        interruption = Some(ProcessRunError::Cancelled);
                        job.terminate(&mut child);
                        break child.wait().ok();
                    }
                    if Instant::now() >= deadline {
                        interruption = Some(ProcessRunError::TimedOut);
                        job.terminate(&mut child);
                        break child.wait().ok();
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    job.terminate(&mut child);
                    break child.wait().ok();
                }
            }
        }
    };
    drop(job);
    let _ = stdout_thread.join();
    let error = stderr_thread.join().unwrap_or_default();
    if let Some(reason) = interruption {
        return Err(reason);
    }
    if cancel() {
        return Err(ProcessRunError::Cancelled);
    }
    let exit_code = if stopped_early {
        0
    } else {
        status.and_then(|value| value.code()).unwrap_or(-1)
    };
    Ok(ProcessRunResult { exit_code, error })
}
