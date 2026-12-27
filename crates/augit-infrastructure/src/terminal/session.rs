//! Windows ConPTY 会话：伪控制台、作业对象、管道线程与增量输出缓冲。
//!
//! 进程以挂起方式创建，先加入带有 `KILL_ON_JOB_CLOSE` 的 Job Object，再恢复主线程；
//! 关闭会话会终止整个作业，确保 shell 派生的子进程树一并回收。

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;
use std::ptr::{null, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::{TerminalLaunchInfo, TerminalPromptTracker};

/// 默认保留的终端输出上限（UTF-16 码元，与网页字符串长度及旧 C# StringBuilder 一致）。
pub const DEFAULT_OUTPUT_MAX_UNITS: usize = 4 * 1024 * 1024;
/// 摊销裁剪成本的缓冲余量。
pub const DEFAULT_OUTPUT_TRIM_SLACK_UNITS: usize = 512 * 1024;
const MAXIMUM_READ_CHUNK_UNITS: usize = 128 * 1024;
const MAXIMUM_WRITE_CHUNK_BYTES: usize = 8 * 1024;

/// 终端启动、读写和生命周期错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalError {
    InvalidArgument(String),
    Launch(String),
    Io(String),
    Windows { operation: String, code: u32 },
    Stopped,
    Cancelled,
}

impl fmt::Display for TerminalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(message) | Self::Launch(message) | Self::Io(message) => {
                f.write_str(message)
            }
            Self::Windows { operation, code } => {
                write!(f, "{operation}失败（Windows 错误码 {code}）。")
            }
            Self::Stopped => f.write_str("终端会话已停止。"),
            Self::Cancelled => f.write_str("操作已取消。"),
        }
    }
}

impl std::error::Error for TerminalError {}

/// 会话状态快照，供 `terminal/status` 与诊断使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalStatus {
    pub pid: u32,
    pub running: bool,
    /// 作业中活跃进程超过一个，或输入过命令后尚未出现可识别提示符。
    pub foreground: bool,
    pub active_processes: u32,
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub output_ended: bool,
}

/// 一次增量输出读取的结果。
///
/// `offset` 是下一次读取应传入的绝对游标，`pending` 是本次返回后仍未读取的码元数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRead {
    pub data: String,
    pub offset: u64,
    pub pending: u64,
    pub running: bool,
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub output_ended: bool,
    pub notify_error: Option<String>,
}

#[link(name = "kernel32")]
extern "system" {
    // windows crate 的 Win32_System_Pipes 特性未在共享清单启用，直接声明该稳定导出。
    fn CreatePipe(
        hreadpipe: *mut HANDLE,
        hwritepipe: *mut HANDLE,
        lppipeattributes: *const c_void,
        nsize: u32,
    ) -> i32;
}

struct KernelHandle(HANDLE);

// HANDLE 是内核对象引用；本模块只把复制后的引用传给 Win32，不会并发关闭同一句柄。
unsafe impl Send for KernelHandle {}
unsafe impl Sync for KernelHandle {}

impl KernelHandle {
    fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_invalid()).then_some(Self(handle))
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl fmt::Debug for KernelHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KernelHandle({:p})", self.0 .0)
    }
}

impl Drop for KernelHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct PseudoConsoleHandle(HPCON);

// HPCON 是伪控制台句柄，可在线程间传递值；释放统一由本包装器负责一次。
unsafe impl Send for PseudoConsoleHandle {}
unsafe impl Sync for PseudoConsoleHandle {}

impl PseudoConsoleHandle {
    fn raw(&self) -> HPCON {
        self.0
    }
}

impl Drop for PseudoConsoleHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                ClosePseudoConsole(self.0);
            }
        }
    }
}

struct ProcThreadAttributeList {
    pointer: NonNull<c_void>,
    layout: Layout,
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST(self.pointer.as_ptr()));
            dealloc(self.pointer.as_ptr().cast::<u8>(), self.layout);
        }
    }
}

fn last_error(operation: &str) -> TerminalError {
    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
    TerminalError::Windows {
        operation: operation.to_owned(),
        code,
    }
}

fn windows_error(operation: &str, error: windows::core::Error) -> TerminalError {
    TerminalError::Windows {
        operation: operation.to_owned(),
        code: error.code().0 as u32,
    }
}

fn create_pipe(operation: &str) -> Result<(KernelHandle, KernelHandle), TerminalError> {
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    let success = unsafe { CreatePipe(&mut read, &mut write, null(), 0) };
    if success == 0 {
        return Err(last_error(operation));
    }
    let read = KernelHandle::new(read).ok_or_else(|| last_error(operation))?;
    let write = KernelHandle::new(write).ok_or_else(|| last_error(operation))?;
    Ok((read, write))
}

fn create_kill_on_close_job() -> Result<KernelHandle, TerminalError> {
    let job = unsafe { CreateJobObjectW(None, None) }
        .map_err(|error| windows_error("创建终端进程回收作业", error))?;
    let job = KernelHandle::new(job)
        .ok_or_else(|| TerminalError::Io("创建终端进程回收作业返回了无效句柄。".to_owned()))?;
    let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .map_err(|error| windows_error("配置终端进程树回收策略", error))?;
    Ok(job)
}

fn create_startup_info(
    pseudo_console: &PseudoConsoleHandle,
) -> Result<(STARTUPINFOEXW, ProcThreadAttributeList), TerminalError> {
    let mut size = 0usize;
    // 首次调用按契约返回失败并写入所需字节数。
    let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
    if size == 0 {
        return Err(last_error("计算终端进程启动属性大小"));
    }
    let layout = Layout::from_size_align(size, std::mem::align_of::<usize>())
        .map_err(|error| TerminalError::Io(format!("终端启动属性布局无效：{error}")))?;
    let raw = unsafe { alloc_zeroed(layout) };
    let Some(pointer) = NonNull::new(raw.cast::<c_void>()) else {
        return Err(TerminalError::Io(
            "分配终端进程启动属性内存失败。".to_owned(),
        ));
    };
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(pointer.as_ptr());
    if let Err(error) = unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut size) }
    {
        unsafe {
            dealloc(pointer.as_ptr().cast::<u8>(), layout);
        }
        return Err(windows_error("初始化终端进程启动属性", error));
    }
    let attributes = ProcThreadAttributeList { pointer, layout };
    let value = pseudo_console.raw().0 as *const c_void;
    unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            Some(value),
            size_of::<HPCON>(),
            None,
            None,
        )
    }
    .map_err(|error| windows_error("附加终端伪控制台", error))?;

    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // 显式清空标准句柄，由伪控制台而不是宿主重定向的句柄提供标准输入输出。
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = list;
    Ok((startup, attributes))
}

fn create_size(columns: i32, rows: i32) -> COORD {
    COORD {
        X: columns.clamp(2, 500) as i16,
        Y: rows.clamp(1, 300) as i16,
    }
}

struct TerminalOutputBuffer {
    units: VecDeque<u16>,
    base_offset: u64,
    next_offset: u64,
    maximum_units: usize,
    trim_slack_units: usize,
}

impl TerminalOutputBuffer {
    fn new(maximum_units: usize, trim_slack_units: usize) -> Self {
        Self {
            units: VecDeque::new(),
            base_offset: 0,
            next_offset: 0,
            maximum_units: maximum_units.max(1),
            trim_slack_units,
        }
    }

    fn append(&mut self, text: &str) {
        let mut added = 0u64;
        for unit in text.encode_utf16() {
            self.units.push_back(unit);
            added += 1;
        }
        self.next_offset = self.next_offset.saturating_add(added);
        let limit = self.maximum_units.saturating_add(self.trim_slack_units);
        if self.units.len() > limit {
            let mut remove = self.units.len() - self.maximum_units;
            if remove > 0
                && remove < self.units.len()
                && is_low_surrogate(self.units[remove])
                && is_high_surrogate(self.units[remove - 1])
            {
                // 不把代理对拆到被丢弃的一侧，保证剩余缓冲区开头可解码。
                remove += 1;
            }
            let remove = remove.min(self.units.len());
            self.units.drain(..remove);
            self.base_offset = self.base_offset.saturating_add(remove as u64);
        }
    }

    fn read(&mut self, requested_offset: u64, maximum_length: usize) -> (String, u64, u64) {
        let end_offset = self.next_offset;
        let mut start_offset = requested_offset.clamp(self.base_offset, end_offset);
        let mut start_index = (start_offset - self.base_offset) as usize;
        if start_index > 0
            && start_index < self.units.len()
            && is_low_surrogate(self.units[start_index])
            && is_high_surrogate(self.units[start_index - 1])
        {
            // 异常游标落在代理对中间时回到高代理，避免两次替换字符破坏输出。
            start_index -= 1;
            start_offset -= 1;
        }
        let maximum = maximum_length.min(MAXIMUM_READ_CHUNK_UNITS);
        let remaining = self.units.len().saturating_sub(start_index);
        let mut take = maximum.min(remaining);
        if take > 0 && start_index + take < self.units.len() {
            let last = self.units[start_index + take - 1];
            let following = self.units[start_index + take];
            if is_high_surrogate(last) && is_low_surrogate(following) {
                if take > 1 {
                    take -= 1;
                } else {
                    // 极小分片上限也不能把一对代理拆开。
                    take += 1;
                }
            }
        }
        let selected: Vec<u16> = self
            .units
            .iter()
            .skip(start_index)
            .take(take)
            .copied()
            .collect();
        let data = String::from_utf16_lossy(&selected);
        let next = start_offset.saturating_add(take as u64);
        (data, next, end_offset.saturating_sub(next))
    }
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

/// 增量 UTF-8 解码器：只有确认不完整的多字节序列才留到下一块。
struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    fn new() -> Self {
        Self {
            pending: Vec::with_capacity(8),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut output = String::new();
        loop {
            let (valid_up_to, error_length, all_valid) = match std::str::from_utf8(&self.pending) {
                Ok(_) => (self.pending.len(), None, true),
                Err(error) => (error.valid_up_to(), error.error_len(), false),
            };
            if valid_up_to > 0 {
                if let Ok(valid) = std::str::from_utf8(&self.pending[..valid_up_to]) {
                    output.push_str(valid);
                }
            }
            if all_valid {
                self.pending.clear();
                break;
            }
            match error_length {
                Some(invalid_length) => {
                    output.push('\u{FFFD}');
                    let consumed = valid_up_to.saturating_add(invalid_length);
                    self.pending.drain(..consumed);
                }
                None => {
                    self.pending.drain(..valid_up_to);
                    break;
                }
            }
        }
        output
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let tail = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&tail).into_owned()
    }
}

struct SessionExit {
    code: Mutex<Option<i32>>,
    ready: Condvar,
}

impl SessionExit {
    fn new() -> Self {
        Self {
            code: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn get(&self) -> Option<i32> {
        *lock(&self.code)
    }

    fn set(&self, code: i32) -> bool {
        let mut current = lock(&self.code);
        if current.is_some() {
            return false;
        }
        *current = Some(code);
        self.ready.notify_all();
        true
    }
}

struct StopState {
    stopping: bool,
    finished: bool,
}

struct SessionShared {
    pid: u32,
    process: Arc<KernelHandle>,
    job: Mutex<Option<KernelHandle>>,
    pseudo_console: Mutex<Option<PseudoConsoleHandle>>,
    pseudo_input: Mutex<Option<KernelHandle>>,
    pseudo_output: Mutex<Option<KernelHandle>>,
    input: Mutex<Option<Arc<KernelHandle>>>,
    write_gate: Mutex<()>,
    exit: SessionExit,
    output: Mutex<TerminalOutputBuffer>,
    output_ended: AtomicBool,
    last_notify_error: Mutex<Option<String>>,
    prompt_tracker: Mutex<TerminalPromptTracker>,
    stop_state: Mutex<StopState>,
    stop_signal: Condvar,
    stopping: AtomicBool,
}

// 所有字段均由同步原语或线程安全的内核句柄包装器组成。
unsafe impl Send for SessionShared {}
unsafe impl Sync for SessionShared {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl SessionShared {
    fn record_exit(&self, code: i32) {
        self.exit.set(code);
    }

    fn sync_exit_if_signaled(&self) -> Option<i32> {
        if let Some(code) = self.exit.get() {
            return Some(code);
        }
        let wait = unsafe { WaitForSingleObject(self.process.raw(), 0) };
        if wait != WAIT_OBJECT_0 {
            return None;
        }
        let mut raw_code = 0u32;
        if unsafe { GetExitCodeProcess(self.process.raw(), &mut raw_code) }.is_ok() {
            let code = raw_code as i32;
            self.record_exit(code);
            Some(code)
        } else {
            None
        }
    }

    fn is_running(&self) -> bool {
        if self.exit.get().is_some() {
            return false;
        }
        unsafe { WaitForSingleObject(self.process.raw(), 0) == WAIT_TIMEOUT }
    }

    fn active_process_count(&self) -> u32 {
        let job = lock(&self.job);
        let Some(job) = job.as_ref() else {
            return 0;
        };
        let mut information = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let result = unsafe {
            QueryInformationJobObject(
                Some(job.raw()),
                JobObjectBasicAccountingInformation,
                (&mut information as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        if result.is_ok() {
            information.ActiveProcesses
        } else {
            0
        }
    }

    fn has_foreground_process(&self) -> bool {
        self.is_running()
            && (self.active_process_count() > 1 || lock(&self.prompt_tracker).may_be_running())
    }

    fn output_ended(&self) -> bool {
        self.output_ended.load(Ordering::SeqCst)
    }

    fn last_notify_error(&self) -> Option<String> {
        lock(&self.last_notify_error).clone()
    }

    fn append_output(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        lock(&self.output).append(text);
    }

    fn read_output(&self, offset: u64, maximum_length: usize) -> TerminalRead {
        let (data, next_offset, pending) = lock(&self.output).read(offset, maximum_length);
        let running = self.is_running();
        let exit_code = self.sync_exit_if_signaled();
        TerminalRead {
            data,
            offset: next_offset,
            pending,
            running,
            exited: exit_code.is_some() || !running,
            exit_code,
            output_ended: self.output_ended(),
            notify_error: self.last_notify_error(),
        }
    }

    fn status(&self) -> TerminalStatus {
        let running = self.is_running();
        let active_processes = self.active_process_count();
        let exit_code = self.sync_exit_if_signaled();
        let prompt_may_run = lock(&self.prompt_tracker).may_be_running();
        TerminalStatus {
            pid: self.pid,
            running,
            foreground: running && (active_processes > 1 || prompt_may_run),
            active_processes,
            exited: exit_code.is_some() || !running,
            exit_code,
            output_ended: self.output_ended(),
        }
    }

    fn wait_exit<F: FnMut() -> bool>(
        &self,
        timeout: Option<Duration>,
        mut cancelled: F,
    ) -> Result<Option<i32>, TerminalError> {
        let started = Instant::now();
        let mut code = lock(&self.exit.code);
        loop {
            if let Some(value) = *code {
                return Ok(Some(value));
            }
            if cancelled() {
                return Err(TerminalError::Cancelled);
            }
            let wait_for = if let Some(limit) = timeout {
                let elapsed = started.elapsed();
                if elapsed >= limit {
                    return Ok(None);
                }
                (limit - elapsed).min(Duration::from_millis(25))
            } else {
                Duration::from_millis(25)
            };
            let (next, _) = self
                .exit
                .ready
                .wait_timeout(code, wait_for)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            code = next;
        }
    }

    fn terminate_job(&self) {
        let job = lock(&self.job).take();
        if let Some(job) = job {
            unsafe {
                let _ = TerminateJobObject(job.raw(), 1);
            }
            // 即使显式终止失败，关闭最后一个 Job 句柄仍触发 KILL_ON_JOB_CLOSE。
            drop(job);
        }
    }
}

struct Workers {
    output: Option<JoinHandle<()>>,
    waiter: Option<JoinHandle<()>>,
}

/// 一个运行中的 ConPTY shell 会话。
pub struct ConPtyTerminalSession {
    launch_info: TerminalLaunchInfo,
    shared: Arc<SessionShared>,
    workers: Mutex<Workers>,
}

impl fmt::Debug for ConPtyTerminalSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConPtyTerminalSession")
            .field("launch_info", &self.launch_info)
            .field("pid", &self.shared.pid)
            .finish_non_exhaustive()
    }
}

impl ConPtyTerminalSession {
    /// 启动一个会话。`columns` / `rows` 按旧实现夹取到 2..=500 与 1..=300。
    pub fn start(
        launch_info: &TerminalLaunchInfo,
        working_directory: &std::path::Path,
        columns: i32,
        rows: i32,
    ) -> Result<Self, TerminalError> {
        launch_info
            .validate_for_start(working_directory)
            .map_err(TerminalError::Launch)?;
        let current_directory = std::path::absolute(working_directory)
            .map_err(|error| TerminalError::Io(format!("无法规范化终端工作目录：{error}")))?;
        let size = create_size(columns, rows);

        let (pseudo_input, terminal_input) = create_pipe("创建终端输入管道")?;
        let (terminal_output, pseudo_output) = create_pipe("创建终端输出管道")?;
        let pseudo_console =
            unsafe { CreatePseudoConsole(size, pseudo_input.raw(), pseudo_output.raw(), 0) }
                .map_err(|error| windows_error("创建终端伪控制台", error))?;
        let pseudo_console = PseudoConsoleHandle(pseudo_console);
        let job = create_kill_on_close_job()?;
        let (startup_info, _attributes) = create_startup_info(&pseudo_console)?;

        let mut command_line: Vec<u16> = launch_info
            .command_line()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let current_directory_wide: Vec<u16> = current_directory
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // 伪控制台通过属性列表接管标准句柄；不要附加 CREATE_NO_WINDOW，
        // 该标志会移除新进程的控制台句柄，使 ConPTY 收不到子进程输出。
        let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED;
        let mut process_information = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR::from_raw(command_line.as_mut_ptr())),
                None,
                None,
                false,
                PROCESS_CREATION_FLAGS(flags.0),
                None,
                PCWSTR::from_raw(current_directory_wide.as_ptr()),
                &startup_info.StartupInfo as *const _,
                &mut process_information,
            )
        }
        .map_err(|error| windows_error(&format!("启动 {}", launch_info.display_name), error))?;
        // 从此刻起两个句柄由 RAII 包装器管理。
        let process = KernelHandle::new(process_information.hProcess)
            .ok_or_else(|| last_error("打开终端进程句柄"))?;
        let thread = KernelHandle::new(process_information.hThread)
            .ok_or_else(|| last_error("打开终端主线程句柄"))?;
        unsafe { AssignProcessToJobObject(job.raw(), process.raw()) }
            .map_err(|error| windows_error("把终端进程加入资源回收作业", error))?;

        let process = Arc::new(process);
        let shared = Arc::new(SessionShared {
            pid: process_information.dwProcessId,
            process: Arc::clone(&process),
            job: Mutex::new(Some(job)),
            pseudo_console: Mutex::new(Some(pseudo_console)),
            pseudo_input: Mutex::new(Some(pseudo_input)),
            pseudo_output: Mutex::new(Some(pseudo_output)),
            input: Mutex::new(Some(Arc::new(terminal_input))),
            write_gate: Mutex::new(()),
            exit: SessionExit::new(),
            output: Mutex::new(TerminalOutputBuffer::new(
                DEFAULT_OUTPUT_MAX_UNITS,
                DEFAULT_OUTPUT_TRIM_SLACK_UNITS,
            )),
            output_ended: AtomicBool::new(false),
            last_notify_error: Mutex::new(None),
            prompt_tracker: Mutex::new(TerminalPromptTracker::new(&launch_info.shell_id)),
            stop_state: Mutex::new(StopState {
                stopping: false,
                finished: false,
            }),
            stop_signal: Condvar::new(),
            stopping: AtomicBool::new(false),
        });

        let output_shared = Arc::clone(&shared);
        let output_worker = thread::Builder::new()
            .name("augit-terminal-output".to_owned())
            .spawn(move || read_output_loop(&output_shared, terminal_output));
        let output_worker = match output_worker {
            Ok(handle) => handle,
            Err(error) => {
                shared.terminate_job();
                return Err(TerminalError::Io(format!("创建终端输出线程失败：{error}")));
            }
        };
        let waiter_shared = Arc::clone(&shared);
        let waiter_worker = thread::Builder::new()
            .name("augit-terminal-waiter".to_owned())
            .spawn(move || wait_process_loop(&waiter_shared));
        let waiter_worker = match waiter_worker {
            Ok(handle) => handle,
            Err(error) => {
                let session = Self {
                    launch_info: launch_info.clone(),
                    shared,
                    workers: Mutex::new(Workers {
                        output: Some(output_worker),
                        waiter: None,
                    }),
                };
                session.stop();
                return Err(TerminalError::Io(format!("创建终端等待线程失败：{error}")));
            }
        };

        let session = Self {
            launch_info: launch_info.clone(),
            shared,
            workers: Mutex::new(Workers {
                output: Some(output_worker),
                waiter: Some(waiter_worker),
            }),
        };
        let resumed = unsafe { ResumeThread(thread.raw()) };
        if resumed == u32::MAX {
            let error = last_error("恢复终端 Shell 进程");
            session.stop();
            return Err(error);
        }
        Ok(session)
    }

    pub fn launch_info(&self) -> &TerminalLaunchInfo {
        &self.launch_info
    }

    pub fn process_id(&self) -> u32 {
        self.shared.pid
    }

    pub fn is_running(&self) -> bool {
        self.shared.is_running()
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.shared.sync_exit_if_signaled()
    }

    /// 尚未被回收的进程数（含 shell 本身），来自作业对象基本计数信息。
    pub fn active_process_count(&self) -> u32 {
        self.shared.active_process_count()
    }

    pub fn has_foreground_process(&self) -> bool {
        self.shared.has_foreground_process()
    }

    pub fn output_ended(&self) -> bool {
        self.shared.output_ended()
    }

    pub fn last_notify_error(&self) -> Option<String> {
        self.shared.last_notify_error()
    }

    pub fn status(&self) -> TerminalStatus {
        self.shared.status()
    }

    /// 读取并返回状态快照；读取不会消费缓冲区，游标可重复投递。
    pub fn read_output(&self, offset: u64, maximum_length: usize) -> TerminalRead {
        self.shared.read_output(offset, maximum_length)
    }

    /// 向伪控制台输入发送 UTF-8 数据（终端控制序列按原样保留）。
    pub fn write(&self, data: &str) -> Result<(), TerminalError> {
        self.write_cancellable(data, || false)
    }

    /// 可分片检查取消标志的写入；取消发生在分片之间，已写入的前缀不会回滚。
    pub fn write_cancellable<F: Fn() -> bool>(
        &self,
        data: &str,
        cancelled: F,
    ) -> Result<(), TerminalError> {
        if data.is_empty() {
            return Ok(());
        }
        if self.shared.stopping.load(Ordering::SeqCst) {
            return Err(TerminalError::Stopped);
        }
        if cancelled() {
            return Err(TerminalError::Cancelled);
        }
        let _write_guard = loop {
            if cancelled() {
                return Err(TerminalError::Cancelled);
            }
            match self.shared.write_gate.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    break poisoned.into_inner();
                }
            }
        };
        if self.shared.stopping.load(Ordering::SeqCst) {
            return Err(TerminalError::Stopped);
        }
        let input = lock(&self.shared.input)
            .as_ref()
            .map(Arc::clone)
            .ok_or(TerminalError::Stopped)?;
        lock(&self.shared.prompt_tracker).on_input(data);

        let bytes = data.as_bytes();
        let mut position = 0usize;
        while position < bytes.len() {
            if cancelled() {
                return Err(TerminalError::Cancelled);
            }
            let end = (position + MAXIMUM_WRITE_CHUNK_BYTES).min(bytes.len());
            let mut written = 0u32;
            let result = unsafe {
                WriteFile(
                    input.raw(),
                    Some(&bytes[position..end]),
                    Some(&mut written),
                    None,
                )
            };
            if let Err(error) = result {
                if self.shared.stopping.load(Ordering::SeqCst) {
                    return Err(TerminalError::Stopped);
                }
                return Err(windows_error("写入终端输入", error));
            }
            if written == 0 {
                return Err(TerminalError::Io(
                    "写入终端输入时没有写出任何字节。".to_owned(),
                ));
            }
            position += written as usize;
            if end >= bytes.len() && position < bytes.len() {
                // 极少数部分写入且未推进到当前分片末尾时继续循环，不丢失剩余数据。
                continue;
            }
        }
        Ok(())
    }

    /// 调整伪控制台尺寸；窗口尺寸与旧实现一致地夹取到 2..=500 / 1..=300。
    pub fn resize(&self, columns: i32, rows: i32) -> Result<(), TerminalError> {
        if self.shared.stopping.load(Ordering::SeqCst) {
            return Err(TerminalError::Stopped);
        }
        let pseudo_console = lock(&self.shared.pseudo_console);
        let Some(pseudo_console) = pseudo_console.as_ref() else {
            return Err(TerminalError::Stopped);
        };
        unsafe { ResizePseudoConsole(pseudo_console.raw(), create_size(columns, rows)) }
            .map_err(|error| windows_error("调整终端尺寸", error))
    }

    /// 等待退出码；超时返回 `None`，进程退出后再次调用会立即返回已缓存退出码。
    pub fn wait_for_exit(&self, timeout: Duration) -> Option<i32> {
        self.shared
            .wait_exit(Some(timeout), || false)
            .ok()
            .flatten()
    }

    /// 等待退出码并周期性检查协作取消标志；`timeout=None` 表示一直等。
    pub fn wait_for_exit_cancellable<F: FnMut() -> bool>(
        &self,
        timeout: Option<Duration>,
        cancelled: F,
    ) -> Result<Option<i32>, TerminalError> {
        self.shared.wait_exit(timeout, cancelled)
    }

    /// 终止 Job 中的 shell 与所有子进程，释放伪控制台并等待读取线程收尾。
    ///
    /// 此方法幂等；停止后仍可通过 `read_output` 读取已缓冲的输出和退出码。
    pub fn stop(&self) {
        {
            let mut state = lock(&self.shared.stop_state);
            loop {
                if state.finished {
                    return;
                }
                if !state.stopping {
                    state.stopping = true;
                    break;
                }
                state = self
                    .shared
                    .stop_signal
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
        self.shared.stopping.store(true, Ordering::SeqCst);
        // 先终止整个 Job，子进程不能借 shell 退出而脱离生命周期管理。
        self.shared.terminate_job();
        // 丢弃写入端和伪控制台持有的句柄，使输出管道读到 EOF。
        let input = lock(&self.shared.input).take();
        drop(input);
        let pseudo_console = lock(&self.shared.pseudo_console).take();
        drop(pseudo_console);
        let pseudo_input = lock(&self.shared.pseudo_input).take();
        drop(pseudo_input);
        let pseudo_output = lock(&self.shared.pseudo_output).take();
        drop(pseudo_output);

        let _ = self
            .shared
            .wait_exit(Some(Duration::from_secs(5)), || false);

        let (output_worker, waiter_worker) = {
            let mut workers = lock(&self.workers);
            (workers.output.take(), workers.waiter.take())
        };
        let _ = join_with_timeout(output_worker, Duration::from_secs(2));
        let _ = join_with_timeout(waiter_worker, Duration::from_secs(2));

        let mut state = lock(&self.shared.stop_state);
        state.finished = true;
        self.shared.stop_signal.notify_all();
    }
}

impl Drop for ConPtyTerminalSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn join_with_timeout(worker: Option<JoinHandle<()>>, timeout: Duration) -> bool {
    let Some(worker) = worker else {
        return true;
    };
    let deadline = Instant::now() + timeout;
    while !worker.is_finished() {
        if Instant::now() >= deadline {
            // 不阻塞宿主退出；作业已强制终止，脱离的线程会在管道 EOF 后自行结束。
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let _ = worker.join();
    true
}

fn wait_process_loop(shared: &SessionShared) {
    let wait = unsafe { WaitForSingleObject(shared.process.raw(), u32::MAX) };
    if wait != WAIT_OBJECT_0 {
        return;
    }
    let mut raw_code = 0u32;
    if unsafe { GetExitCodeProcess(shared.process.raw(), &mut raw_code) }.is_ok() {
        shared.record_exit(raw_code as i32);
    }
}

fn read_output_loop(shared: &SessionShared, output_handle: KernelHandle) {
    let mut buffer = [0u8; 16 * 1024];
    let mut decoder = Utf8StreamDecoder::new();
    loop {
        let mut read = 0u32;
        let result = unsafe {
            ReadFile(
                output_handle.raw(),
                Some(&mut buffer),
                Some(&mut read),
                None,
            )
        };
        match result {
            Ok(()) if read == 0 => {
                shared.output_ended.store(true, Ordering::SeqCst);
                break;
            }
            Ok(()) => {
                let text = decoder.push(&buffer[..read as usize]);
                if !text.is_empty() {
                    lock(&shared.prompt_tracker).on_output(&text);
                    shared.append_output(&text);
                }
            }
            Err(error) => {
                let code = error.code().0 as u32;
                let low_word = code & 0xFFFF;
                if shared.stopping.load(Ordering::SeqCst) || low_word == 109 || low_word == 995 {
                    shared.output_ended.store(true, Ordering::SeqCst);
                } else {
                    *lock(&shared.last_notify_error) =
                        Some(format!("读取终端输出失败（Windows 错误码 {code}）。"));
                }
                break;
            }
        }
    }
    let tail = decoder.finish();
    if !tail.is_empty() {
        lock(&shared.prompt_tracker).on_output(&tail);
        shared.append_output(&tail);
    }
}

#[cfg(test)]
mod tests {
    use super::{TerminalOutputBuffer, Utf8StreamDecoder};

    #[test]
    fn terminal_output_buffer_keeps_surrogate_pairs_at_chunk_boundaries() {
        let mut buffer = TerminalOutputBuffer::new(4, 1);
        buffer.append("A😀B");
        let (first, offset, pending) = buffer.read(0, 1);
        assert_eq!((first.as_str(), offset, pending), ("A", 1, 3));
        // 单码元上限也不能拆开代理对：必须一次返回完整的两个 UTF-16 码元。
        let (emoji, offset, pending) = buffer.read(offset, 1);
        assert_eq!((emoji.as_str(), offset, pending), ("😀", 3, 1));
        let (last, offset, pending) = buffer.read(offset, 1);
        assert_eq!((last.as_str(), offset, pending), ("B", 4, 0));
        // 游标落在低代理上时回到高代理，避免重复或替换字符。
        let (recovered, offset, _) = buffer.read(2, 8);
        assert_eq!((recovered.as_str(), offset), ("😀B", 4));
    }

    #[test]
    fn terminal_output_buffer_trim_never_splits_surrogates_and_clamps_old_cursor() {
        let mut buffer = TerminalOutputBuffer::new(2, 1);
        buffer.append("A😀B");
        // 上限 2、余量 1：追加前长度 4 超过 3，需移除 2 个单元；第二单元是低代理，
        // 因此连同高代理一起移除，剩余 "B"。
        let (data, offset, pending) = buffer.read(0, 16);
        assert_eq!((data.as_str(), offset, pending), ("B", 4, 0));
        assert_eq!(buffer.read(1, 16).0, "B");
        buffer.append("C");
        assert_eq!(buffer.read(0, 16).0, "BC");
        assert_eq!(buffer.read(999, 16).0, "");
        assert_eq!(buffer.read(0, 0).0, "");
    }

    #[test]
    fn terminal_utf8_decoder_preserves_multibyte_sequences_across_pipe_reads() {
        let source = "中文✓😀é";
        let bytes = source.as_bytes();
        let mut decoder = Utf8StreamDecoder::new();
        let mut output = String::new();
        for chunk in bytes.chunks(2) {
            output.push_str(&decoder.push(chunk));
        }
        output.push_str(&decoder.finish());
        assert_eq!(output, source);

        let mut invalid = Utf8StreamDecoder::new();
        let mut decoded = invalid.push(b"ok\xFFtail");
        decoded.push_str(&invalid.finish());
        assert!(decoded.starts_with("ok\u{FFFD}"), "{decoded:?}");
        assert!(decoded.ends_with("tail"), "{decoded:?}");

        let mut incomplete = Utf8StreamDecoder::new();
        assert_eq!(incomplete.push(b"start\xE4\xB8"), "start");
        assert_eq!(incomplete.finish(), "\u{FFFD}");
    }
}

// STARTUPINFOW 的宽字符数组由 OsStrExt 提供。
use std::os::windows::ffi::OsStrExt;
