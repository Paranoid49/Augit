//! Git 能力桥接处理器。
//!
//! 对外保持 C# `ShellBridge` 的 Git 投影契约（字段名、类型、失败形态与中文提示）；
//! 进程、命令超时及 Git 解析由 `augit-infrastructure::git` 提供。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use augit_core::git::*;
use augit_infrastructure::git::{
    GitCommitService, GitDiffService, GitExecutableLocator, GitHistoryService, GitMetadataWatcher,
    GitOperationService, GitReferenceService, GitRemoteService, GitRepositoryService,
    GitStatusService, GitWorkspaceStateService, GitWorktreeService,
};
use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, FixedOffset, Local, NaiveDate, NaiveDateTime,
    TimeZone, Timelike,
};
use serde::Serialize;
use serde_json::{json, Value};

use crate::bridge::{param_bool, param_i64, param_str, BridgeError, BridgeHandler};
use crate::context::{CancelToken, ServiceContext};

const STATUS_CACHE_LIFETIME: Duration = Duration::from_millis(300);
const HISTORY_PAGE_SIZE: i32 = 100;
const DIFF_MAXIMUM_ROWS: usize = 2000;
const NOT_WORKING_TREE: &str = "当前目录不是带工作区的 Git 仓库。";
const NOT_WORKING_TREE_STATUS: &str = "该目录不是带工作区的 Git 仓库。";

/// C# 的 `PayloadOptions.DefaultIgnoreCondition = WhenWritingNull`：对象里的空值不落到 JSON。
/// 数组元素保持原样（并排差异的空行号等是行对象的可空属性，同样被省略）。
fn clean_json(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, clean_json(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(clean_json).collect()),
        other => other,
    }
}

fn string_list(params: &Value, name: &str) -> Vec<String> {
    let Some(value) = params.get(name) else {
        return Vec::new();
    };
    if let Some(single) = value.as_str() {
        return if single.trim().is_empty() {
            Vec::new()
        } else {
            vec![single.to_owned()]
        };
    }
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .filter(|item| !item.trim().is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn enum_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|serialized| serialized.as_str().map(ToOwned::to_owned))
        .unwrap_or_default()
}

fn split_relative(path: &str) -> (String, String) {
    match path.rfind(|character| character == '/' || character == '\\') {
        Some(index) => {
            let directory = path[..index].replace('\\', "/");
            let name = path[index + 1..].to_owned();
            (directory, name)
        }
        None => (String::new(), path.to_owned()),
    }
}

fn parse_git_date(text: &str) -> Option<DateTime<FixedOffset>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(value);
    }
    for format in [
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
    ] {
        if let Ok(value) = DateTime::parse_from_str(trimmed, format) {
            return Some(value);
        }
    }
    let naive = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
    ]
    .iter()
    .find_map(|format| NaiveDateTime::parse_from_str(trimmed, format).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
            .ok()
            .and_then(|date| date.and_hms_opt(0, 0, 0))
    });
    if let Some(naive) = naive {
        return Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|local| local.fixed_offset());
    }
    None
}

fn local_datetime(text: &str) -> Option<NaiveDateTime> {
    parse_git_date(text).map(|date| date.with_timezone(&Local).naive_local())
}

/// `yyyy/MM/dd HH:mm`（历史、提交、未推送、Stash 的本地时间格式）。
fn format_local_minute(text: &str) -> String {
    local_datetime(text)
        .map(|date| {
            format!(
                "{:04}/{:02}/{:02} {:02}:{:02}",
                date.year(),
                date.month(),
                date.day(),
                date.hour(),
                date.minute()
            )
        })
        .unwrap_or_default()
}

/// `yyyy/M/d`（Blame 槽位的短日期）。
fn format_local_short_date(text: &str) -> String {
    local_datetime(text)
        .map(|date| format!("{}/{}/{}", date.year(), date.month(), date.day()))
        .unwrap_or_default()
}

/// `yyyy/M/d H:mm`（Blame tooltip、文件历史）。
fn format_local_short_datetime(text: &str) -> String {
    local_datetime(text)
        .map(|date| {
            format!(
                "{}/{}/{} {}:{:02}",
                date.year(),
                date.month(),
                date.day(),
                date.hour(),
                date.minute()
            )
        })
        .unwrap_or_default()
}

/// 文件历史的近期日期显示；边界与 C# `ShellPrettyDate` 一致（61 分钟内、银行家舍入）。
fn format_pretty_date(text: &str, now: DateTime<FixedOffset>) -> String {
    let Some(value) = parse_git_date(text) else {
        return String::new();
    };
    let age = now.signed_duration_since(value);
    let age_millis = age.num_milliseconds();
    if age_millis >= 0 && age_millis <= 61 * 60 * 1000 {
        // TimeSpan.TotalMinutes 的毫秒精度足够当前 UI；MidpointRounding.ToEven 用 round_ties_even。
        let minutes = (age_millis as f64 / 60_000.0).round_ties_even() as i64;
        return match minutes {
            0 => "Moments ago".to_owned(),
            1 => "A minute ago".to_owned(),
            60.. => "1 hour ago".to_owned(),
            _ => format!("{minutes} minutes ago"),
        };
    }
    let Some(local) = local_datetime(text) else {
        return String::new();
    };
    let today = now.with_timezone(&Local).date_naive();
    let time = format!("{}:{:02}", local.hour(), local.minute());
    if local.date() == today {
        format!("Today {time}")
    } else if local.date() == today - ChronoDuration::days(1) {
        format!("Yesterday {time}")
    } else {
        format!(
            "{}/{}/{} {}:{:02}",
            local.year(),
            local.month(),
            local.day(),
            local.hour(),
            local.minute()
        )
    }
}

fn describe_line_endings(endings: GitLineEndings) -> &'static str {
    match endings {
        GitLineEndings::Unknown => "",
        GitLineEndings::None => "无换行",
        GitLineEndings::Lf => "LF",
        GitLineEndings::CrLf => "CRLF",
        GitLineEndings::Cr => "CR",
        GitLineEndings::Mixed => "混合换行",
    }
}

fn parse_optional_filter_date(params: &Value, name: &str) -> Result<Option<String>, BridgeError> {
    let Some(text) = param_str(params, name) else {
        return Ok(None);
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    parse_git_date(text)
        .map(|date| Some(date.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, false)))
        .ok_or_else(|| {
            BridgeError::validation(format!("git/history 的 {name} 参数不是有效的时间。"))
        })
}

fn was_rollback_file_recycled(file: &GitChangedFile) -> bool {
    file.group == GitChangeGroup::UnversionedFiles
        || matches!(file.kind, GitChangeKind::Untracked | GitChangeKind::Added)
        || file.work_tree_status == '?'
}

fn local_branch_name_for(remote_reference: &str) -> &str {
    match remote_reference.find('/') {
        Some(separator) if separator < remote_reference.len() - 1 => {
            &remote_reference[separator + 1..]
        }
        _ => remote_reference,
    }
}

#[cfg(windows)]
fn is_fixed_local_path(path: &str) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;

    if path.starts_with("\\\\") {
        return false;
    }
    // GetDriveTypeW 只接受驱动器根路径（例如 `C:\`），传完整目录会得到 NO_ROOT_DIR。
    let bytes = path.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    let root = [u16::from(bytes[0]), u16::from(b':'), u16::from(b'\\'), 0];
    // DRIVE_FIXED = 3；项目只面向 Windows，windows crate 的该功能已在本 crate 启用。
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 }
}

#[cfg(not(windows))]
fn is_fixed_local_path(_path: &str) -> bool {
    true
}

/// 解析 Git 的“本地改动/未跟踪文件会被覆盖”错误；与 C# `ParseCheckoutOverwritePaths` 同口径。
fn parse_checkout_overwrite_paths(message: Option<&str>) -> Vec<String> {
    let Some(message) = message.filter(|message| !message.trim().is_empty()) else {
        return Vec::new();
    };
    let normalized = message.replace("\r\n", "\n");
    let mut paths = Vec::new();
    let mut collecting = false;
    for line in normalized.split('\n') {
        if !collecting {
            collecting = line.contains("would be overwritten by")
                && (line.contains("Your local changes to the following files")
                    || line.contains("The following untracked working tree files"));
            continue;
        }
        let indented = line.starts_with('\t') || line.starts_with("  ");
        if !indented {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            if !paths.iter().any(|existing| existing == trimmed) {
                paths.push(trimmed.to_owned());
            }
        } else {
            for item in trimmed.split(' ').filter(|item| !item.is_empty()) {
                if !paths.iter().any(|existing| existing == item) {
                    paths.push(item.to_owned());
                }
            }
        }
    }
    paths
}

#[derive(Clone)]
struct ActiveWrite {
    id: u64,
    token: CancelToken,
}

#[derive(Default)]
struct WriteState {
    active: Option<ActiveWrite>,
}

/// 写操作串行门 + 当前请求取消令牌。
///
/// `queue` 只在写命令执行期间持有，保证写串行（先到先得由操作系统互斥量排队决定）；
/// `state` 只保存极短的登记信息，`write/cancel` 与读命令不会被长命令挡住。
struct WriteControl {
    queue: Mutex<()>,
    state: Mutex<WriteState>,
    finished: Condvar,
    next_id: AtomicU64,
}

impl WriteControl {
    fn new() -> Self {
        Self {
            queue: Mutex::new(()),
            state: Mutex::new(WriteState::default()),
            finished: Condvar::new(),
            next_id: AtomicU64::new(1),
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, WriteState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// 串行执行一个写动作；返回 `None` 表示本次执行的令牌被取消。
    fn run<T>(
        &self,
        external: &CancelToken,
        action: impl FnOnce(&CancelToken) -> Result<T, BridgeError>,
    ) -> Option<Result<T, BridgeError>> {
        let _serial = self
            .queue
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let token = CancelToken::new();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if external.is_cancelled() {
            token.cancel();
        }
        {
            let mut state = self.lock_state();
            state.active = Some(ActiveWrite {
                id,
                token: token.clone(),
            });
        }

        // 把调用方传入的外部取消令牌联动到本次写令牌。写命令自身返回后才结束联动；
        // 不把外部令牌直接作为操作结果判据，仍由命令/runner 的实际返回决定是否已停稳。
        let stop_link = Arc::new(AtomicBool::new(false));
        let link_token = token.clone();
        let link_external = external.clone();
        let link_stop = Arc::clone(&stop_link);
        let linker = thread::spawn(move || {
            while !link_stop.load(Ordering::SeqCst) {
                if link_external.is_cancelled() {
                    link_token.cancel();
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });

        struct Finish<'a> {
            control: &'a WriteControl,
            id: u64,
        }
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                let mut state = self.control.lock_state();
                if state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.id == self.id)
                {
                    state.active = None;
                    self.control.finished.notify_all();
                }
            }
        }
        let _finish = Finish { control: self, id };

        let result = if token.is_cancelled() {
            None
        } else {
            Some(action(&token))
        };
        stop_link.store(true, Ordering::SeqCst);
        let _ = linker.join();
        // Git 服务的取消通过结构化 failure_kind=Cancelled 返回而非抛异常；令牌已取消时
        // 统一映射为 C# RunWriteAsync 的取消应答（而非各方法的 committed:false 等失败形态）。
        if token.is_cancelled() {
            None
        } else {
            result
        }
    }

    /// 请求取消并等待“被取消的那一次写操作”自己返回。
    fn cancel(&self) -> bool {
        let mut state = self.lock_state();
        let Some(active) = state.active.clone() else {
            return false;
        };
        active.token.cancel();
        while state
            .active
            .as_ref()
            .is_some_and(|current| current.id == active.id)
        {
            // 等待期间只持条件变量，绝不持写队列锁。
            state = self
                .finished
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
        true
    }
}

struct FetchControl {
    requests: Mutex<HashMap<i64, Arc<CancelToken>>>,
}

impl FetchControl {
    fn new() -> Self {
        Self {
            requests: Mutex::new(HashMap::new()),
        }
    }

    fn register(&self, request_id: i64, external: &CancelToken) -> Arc<CancelToken> {
        let token = Arc::new(CancelToken::new());
        if external.is_cancelled() {
            token.cancel();
        }
        if request_id > 0 {
            let mut requests = self
                .requests
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let stale = requests.insert(request_id, Arc::clone(&token));
            drop(requests);
            if let Some(stale) = stale {
                stale.cancel();
            }
        }
        token
    }

    fn unregister(&self, request_id: i64, token: &Arc<CancelToken>) {
        if request_id <= 0 {
            return;
        }
        let mut requests = self
            .requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if requests
            .get(&request_id)
            .is_some_and(|current| Arc::ptr_eq(current, token))
        {
            requests.remove(&request_id);
        }
    }

    fn cancel(&self, request_id: i64) -> bool {
        if request_id <= 0 {
            return false;
        }
        let token = self
            .requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(&request_id)
            .map(Arc::clone);
        let Some(token) = token else {
            return false;
        };
        token.cancel();
        true
    }
}

struct CachedResolution {
    configured_path: Option<String>,
    runtime: GitRuntimeInfo,
    repository: Option<GitRepositorySnapshot>,
}

struct CachedStatus {
    at: Instant,
    result: GitStatusResult,
}

pub struct GitHandler {
    context: ServiceContext,
    resolution: Arc<Mutex<Option<CachedResolution>>>,
    status_cache: Arc<Mutex<Option<CachedStatus>>>,
    watcher: Mutex<Option<GitMetadataWatcher>>,
    writes: WriteControl,
    fetches: FetchControl,
}

impl GitHandler {
    pub fn new(context: ServiceContext) -> Self {
        Self {
            context,
            resolution: Arc::new(Mutex::new(None)),
            status_cache: Arc::new(Mutex::new(None)),
            watcher: Mutex::new(None),
            writes: WriteControl::new(),
            fetches: FetchControl::new(),
        }
    }

    fn workspace_root_text(&self) -> String {
        self.context.workspace_root.to_string_lossy().into_owned()
    }

    fn invalidate_status_cache(&self) {
        if let Ok(mut cache) = self.status_cache.lock() {
            *cache = None;
        }
    }

    fn invalidate_resolution(&self) {
        if let Ok(mut resolution) = self.resolution.lock() {
            *resolution = None;
        }
        self.invalidate_status_cache();
    }

    /// 解析 Git 运行时与当前工作区仓库；设置中的 git.exe 路径变化会使缓存失效。
    /// 宽泛的锁只覆盖克隆缓存值的短临界区，Git 命令与文件系统检查都在锁外执行。
    fn resolve_git<F>(
        &self,
        is_cancelled: &F,
    ) -> Result<(GitRuntimeInfo, Option<GitRepositorySnapshot>), BridgeError>
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        let configured_path = self.context.settings_store().load().git_executable_path;
        {
            let cached = self
                .resolution
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(cached) = cached.as_ref() {
                if cached.configured_path == configured_path {
                    return Ok((cached.runtime.clone(), cached.repository.clone()));
                }
            }
        }

        let locator = GitExecutableLocator::new();
        let runtime = locator.resolve(configured_path.as_deref(), is_cancelled);
        let mut repository = None;
        let mut cacheable = true;
        if runtime.is_available() {
            match GitRepositoryService::new(runtime.clone()) {
                Ok(service) => {
                    let root = self.workspace_root_text();
                    let inspection = service.inspect(&root, is_cancelled);
                    if inspection.is_success {
                        repository = inspection.repository;
                    } else if matches!(
                        inspection.failure_kind,
                        GitOperationFailureKind::Cancelled | GitOperationFailureKind::TimedOut
                    ) || is_cancelled()
                    {
                        cacheable = false;
                    }
                }
                Err(_) => {
                    cacheable = false;
                }
            }
        }

        if cacheable && !is_cancelled() {
            let mut cached = self
                .resolution
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let changed = cached
                .as_ref()
                .is_some_and(|previous| previous.configured_path != configured_path);
            *cached = Some(CachedResolution {
                configured_path,
                runtime: runtime.clone(),
                repository: repository.clone(),
            });
            drop(cached);
            if changed {
                self.invalidate_status_cache();
            }
        }
        Ok((runtime, repository))
    }

    fn read_status_cached<F>(
        &self,
        runtime: &GitRuntimeInfo,
        repository: &GitRepositorySnapshot,
        is_cancelled: &F,
    ) -> Result<GitStatusResult, BridgeError>
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        {
            let cache = self
                .status_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(cached) = cache.as_ref() {
                if cached.at.elapsed() < STATUS_CACHE_LIFETIME {
                    return Ok(cached.result.clone());
                }
            }
        }
        let service = GitStatusService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git 状态服务不可用。"))?;
        let result = service.read(repository, is_cancelled);
        if result.is_success {
            let mut cache = self
                .status_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            *cache = Some(CachedStatus {
                at: Instant::now(),
                result: result.clone(),
            });
        }
        Ok(result)
    }

    /// 按需启动 `.git` 元数据监视；重复调用不会创建第二个监视线程。
    fn ensure_git_watcher(&self, repository: &GitRepositorySnapshot) {
        let mut watcher_slot = self
            .watcher
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if watcher_slot.is_some() || repository.git_directory.is_none() {
            return;
        }
        let status_cache = Arc::clone(&self.status_cache);
        let resolution = Arc::clone(&self.resolution);
        let context = self.context.clone();
        let started = GitMetadataWatcher::start(repository, move || {
            if let Ok(mut cache) = status_cache.lock() {
                *cache = None;
            }
            if let Ok(mut cached) = resolution.lock() {
                *cached = None;
            }
            context.emit(
                "workspace-changed",
                json!({ "files": [], "gitMetadata": true }),
            );
        });
        if let Ok(watcher) = started {
            *watcher_slot = Some(watcher);
        }
    }

    fn cancelled_write_payload() -> Value {
        clean_json(json!({
            "available": true,
            "cancelled": true,
            "reason": "操作已取消。",
        }))
    }

    fn write(
        &self,
        external: &CancelToken,
        action: impl FnOnce(&CancelToken) -> Result<Value, BridgeError>,
    ) -> Result<Value, BridgeError> {
        match self.writes.run(external, action) {
            Some(result) => result,
            None => Ok(Self::cancelled_write_payload()),
        }
    }

    fn cancel_write(&self) -> Value {
        let cancelled = self.writes.cancel();
        clean_json(json!({
            "available": true,
            "cancelled": cancelled,
            "reason": if cancelled { None } else { Some("当前没有可取消的操作。") },
        }))
    }

    fn cancel_fetch(&self, params: &Value) -> Value {
        let request_id = param_i64(params, "requestId").unwrap_or(0);
        let cancelled = self.fetches.cancel(request_id);
        json!({ "cancelled": cancelled })
    }

    fn fetch(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let request_id = param_i64(params, "requestId").unwrap_or(0);
        let token = self.fetches.register(request_id, cancel);
        let is_cancelled = || token.is_cancelled() || cancel.is_cancelled();
        let result = self.fetch_core(params, &is_cancelled);
        self.fetches.unregister(request_id, &token);
        result
    }

    fn read_git_detection(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, _) = self.resolve_git(&is_cancelled)?;
        let minimum = GitVersion::MINIMUM_SUPPORTED;
        Ok(clean_json(json!({
            "available": runtime.is_available(),
            "path": runtime.executable_path,
            "version": runtime.version.map(|version| format!("{}.{}.{}", version.major, version.minor, version.patch)),
            "minimumVersion": format!("{}.{}", minimum.major, minimum.minor),
            "reason": runtime.unavailable_reason,
        })))
    }

    fn read_status(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        if !runtime.is_available() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": runtime.unavailable_reason,
            })));
        }
        let Some(repository) =
            repository.filter(|repository| repository.kind == GitRepositoryKind::WorkingTree)
        else {
            return Ok(clean_json(json!({
                "available": true,
                "isRepository": false,
                "reason": NOT_WORKING_TREE_STATUS,
            })));
        };
        let status = self.read_status_cached(&runtime, &repository, &is_cancelled)?;
        let Some(snapshot) = status.snapshot.as_ref().filter(|_| status.is_success) else {
            return Ok(clean_json(json!({
                "available": true,
                "isRepository": true,
                "reason": status.error_message,
            })));
        };
        self.ensure_git_watcher(&repository);
        Ok(clean_json(json!({
            "available": true,
            "isRepository": true,
            "repositoryRoot": repository.repository_root,
            "operation": enum_name(&repository.operation),
            "hasConflicts": repository.has_conflicts,
            "branch": snapshot.current_branch,
            "isDetached": snapshot.is_detached,
            "headCommit": snapshot.head_commit,
            "files": snapshot.files.iter().map(status_file_payload).collect::<Vec<_>>(),
        })))
    }

    fn read_history(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let message = param_str(params, "message").map(ToOwned::to_owned);
        let hash = param_str(params, "hash").map(ToOwned::to_owned);
        let author = param_str(params, "author").map(ToOwned::to_owned);
        let branch = param_str(params, "branch").map(ToOwned::to_owned);
        let file_path = param_str(params, "path").map(ToOwned::to_owned);
        let range_exclusive = param_str(params, "rangeExclusive").map(ToOwned::to_owned);
        let range_inclusive = param_str(params, "rangeInclusive").map(ToOwned::to_owned);
        let branches = non_empty_list(string_list(params, "branches"));
        let authors = non_empty_list(string_list(params, "authors"));
        let paths = non_empty_list(string_list(params, "paths"));
        let page = param_i64(params, "page")
            .unwrap_or(0)
            .max(0)
            .min(i32::MAX as i64) as i32;

        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        if !runtime.is_available() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": runtime.unavailable_reason,
            })));
        }
        let Some(repository) =
            repository.filter(|repository| repository.kind == GitRepositoryKind::WorkingTree)
        else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE_STATUS,
            })));
        };
        // 与 C# 同序：先确认可用仓库，再解析时间筛选；非仓库不因坏时间参数变成顶层错误。
        let since = parse_optional_filter_date(params, "since")?;
        let until = parse_optional_filter_date(params, "until")?;
        let service = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?;
        let request = GitHistoryRequest {
            page,
            page_size: HISTORY_PAGE_SIZE,
            filter: Some(GitHistoryFilter {
                message,
                hash,
                author,
                since,
                until,
                branch,
                file_path,
                range_exclusive,
                range_inclusive,
                branches,
                authors,
                paths,
            }),
        };
        let result = service.read_page(&repository, &request, &is_cancelled);
        let Some(page) = result.page.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": true,
                "isRepository": true,
                "reason": result.error_message,
            })));
        };
        let head = page
            .entries
            .iter()
            .find(|entry| entry.references.iter().any(|reference| reference.is_head))
            .map(|entry| entry.full_hash.clone());
        Ok(clean_json(json!({
            "available": true,
            "isRepository": true,
            "head": head,
            "hasNextPage": page.has_next_page,
            "commits": page.entries.iter().map(history_commit_payload).collect::<Vec<_>>(),
        })))
    }

    fn read_file_history(
        &self,
        params: &Value,
        cancel: &CancelToken,
    ) -> Result<Value, BridgeError> {
        let relative = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("git/file-history 需要 path 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "commits": [],
            })));
        };
        let service = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?;
        let request = GitHistoryRequest {
            page: 0,
            page_size: HISTORY_PAGE_SIZE,
            filter: Some(GitHistoryFilter {
                file_path: Some(relative.to_owned()),
                ..GitHistoryFilter::default()
            }),
        };
        let result = service.read_page(&repository, &request, &is_cancelled);
        let Some(page) = result.page.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "commits": [],
            })));
        };
        let now = Local::now().fixed_offset();
        Ok(clean_json(json!({
            "available": true,
            "path": relative,
            "commits": page.entries.iter().map(|entry| file_history_commit_payload(entry, now)).collect::<Vec<_>>(),
        })))
    }

    fn read_commit(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let revision = param_str(params, "revision")
            .ok_or_else(|| BridgeError::validation("git/commit 需要 revision 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({ "available": false })));
        };
        let service = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?;
        let result = service.read_commit(&repository, revision, &is_cancelled);
        let Some(details) = result.details.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "hash": details.commit.short_hash,
            "fullHash": details.commit.full_hash,
            "subject": details.commit.subject,
            "author": details.commit.author_name,
            "date": format_local_minute(&details.commit.author_date),
            "body": details.body,
            "files": details.files.iter().map(|file| {
                let (directory, name) = split_relative(&file.relative_path);
                json!({
                    "path": file.relative_path,
                    "name": name,
                    "directory": directory,
                    "kind": enum_name(&file.kind),
                    "original": file.original_relative_path,
                })
            }).collect::<Vec<_>>(),
        })))
    }

    fn read_last_commit_message(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        if !runtime.is_available() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": runtime.unavailable_reason,
            })));
        }
        let Some(repository) =
            repository.filter(|repository| repository.kind == GitRepositoryKind::WorkingTree)
        else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE_STATUS,
            })));
        };
        let service = GitCommitService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 提交服务不可用。"))?;
        let result = service.read_last_commit_message(&repository, &is_cancelled);
        Ok(clean_json(json!({
            "available": true,
            "isRepository": true,
            "message": result.message,
            "reason": result.error_message,
        })))
    }

    fn read_blame(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let relative = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("git/blame 需要 path 参数。"))?;
        let revision = param_str(params, "revision");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "lines": [],
            })));
        };
        let service = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?;
        let result = service.read_blame(&repository, relative, revision, &is_cancelled);
        let Some(lines) = result.lines.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "lines": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "path": relative,
            "revision": revision,
            "lines": lines.iter().map(|line| {
                let author_date = parse_git_date(&line.author_date);
                let committer_date = line.committer_date.as_deref().and_then(parse_git_date).or(author_date);
                json!({
                    "number": line.line_number,
                    "hash": short_hash(&line.commit_hash),
                    "fullHash": line.commit_hash,
                    "author": line.author_name,
                    "date": format_local_short_date(&line.author_date),
                    "dateTime": format_local_short_datetime(&line.author_date),
                    "timestamp": author_date.map(|date| date.timestamp_millis()).unwrap_or(0),
                    "committerTimestamp": committer_date.map(|date| date.timestamp_millis()).unwrap_or(0),
                    "path": line.relative_path,
                    "summary": line.summary,
                    "content": line.content,
                    "previousRevision": line.previous_revision,
                })
            }).collect::<Vec<_>>(),
        })))
    }

    fn read_unpushed(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "commits": [],
                "upstream": null,
            })));
        };
        let result = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?
            .read_unpushed(&repository, 200, &is_cancelled);
        let Some(commits) = result.commits.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": true,
                "ready": false,
                "reason": result.error_message,
                "commits": [],
                "upstream": null,
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "ready": true,
            "upstream": result.upstream,
            "commits": commits.iter().map(|commit| json!({
                "fullHash": commit.full_hash,
                "hash": commit.short_hash,
                "author": commit.author_name,
                "date": format_local_minute(&commit.author_date),
                "subject": commit.subject,
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_diff(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let relative = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("git/diff 需要 path 参数。"))?;
        let ignore_whitespace = param_bool(params, "ignoreWhitespace").unwrap_or(false);
        let revision = param_str(params, "revision");
        let commit = param_str(params, "commit");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "rows": [],
                "lines": [],
            })));
        };
        let changed;
        let base_revision;
        let mut target_revision = None;
        if let Some(commit) = commit.filter(|value| !value.trim().is_empty()) {
            let root = repository
                .repository_root
                .as_deref()
                .unwrap_or(repository.workspace_path.as_str());
            let Some(parent) = GitHistoryService::new(runtime.clone())
                .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?
                .resolve_parent_revision(root, commit, &is_cancelled)
            else {
                return Ok(clean_json(json!({
                    "available": false,
                    "reason": "无法解析该提交的父版本。",
                    "rows": [],
                    "lines": [],
                })));
            };
            base_revision = parent;
            target_revision = Some(commit.to_owned());
            changed = GitChangedFile::new(
                relative,
                None,
                GitChangeGroup::Changes,
                GitChangeKind::Modified,
                false,
                true,
            );
        } else if let Some(revision) = revision.filter(|value| !value.trim().is_empty()) {
            base_revision = revision.to_owned();
            changed = GitChangedFile::new(
                relative,
                None,
                GitChangeGroup::Changes,
                GitChangeKind::Modified,
                false,
                true,
            );
        } else {
            base_revision = "HEAD".to_owned();
            let status = self.read_status_cached(&runtime, &repository, &is_cancelled)?;
            let Some(file) = status
                .snapshot
                .as_ref()
                .and_then(|snapshot| {
                    snapshot
                        .files
                        .iter()
                        .find(|file| file.relative_path.eq_ignore_ascii_case(relative))
                })
                .cloned()
            else {
                return Ok(clean_json(json!({
                    "available": false,
                    "reason": "该文件当前没有改动。",
                    "rows": [],
                    "lines": [],
                })));
            };
            changed = file;
        }
        let service = GitDiffService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 差异服务不可用。"))?;
        let result = service.create(
            &repository,
            &changed,
            &GitDiffOptions {
                ignore_whitespace,
                base_revision,
                target_revision,
            },
            &is_cancelled,
        );
        let Some(document) = result.document.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "rows": [],
                "lines": [],
            })));
        };
        if !document.has_text_diff() {
            return Ok(clean_json(json!({
                "available": true,
                "path": document.relative_path,
                "status": enum_name(&document.status),
                "rows": [],
                "lines": [],
            })));
        }
        let patch = document.unified_patch.as_deref().unwrap_or_default();
        let lines = parse_unified_diff(patch);
        let mut rows = to_side_by_side(&lines);
        let truncated = rows.len() > DIFF_MAXIMUM_ROWS;
        if truncated {
            rows.truncate(DIFF_MAXIMUM_ROWS);
        }
        Ok(clean_json(json!({
            "available": true,
            "path": document.relative_path,
            "status": enum_name(&document.status),
            "oldSize": document.old_size,
            "newSize": document.new_size,
            "oldLineEndings": describe_line_endings(document.old_line_endings),
            "newLineEndings": describe_line_endings(document.new_line_endings),
            "truncated": truncated,
            "lines": lines.iter().map(|line| json!({
                "kind": enum_name(&line.kind),
                "oldLine": line.old_line_number,
                "newLine": line.new_line_number,
                "text": line.text,
            })).collect::<Vec<_>>(),
            "rows": rows.iter().map(|row| json!({
                "oldLine": row.old_line_number,
                "oldText": row.old_text,
                "oldChanges": row.old_changes.iter().map(|span| json!({ "start": span.start, "length": span.length })).collect::<Vec<_>>(),
                "newLine": row.new_line_number,
                "newText": row.new_text,
                "newChanges": row.new_changes.iter().map(|span| json!({ "start": span.start, "length": span.length })).collect::<Vec<_>>(),
                "kind": enum_name(&row.kind),
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_remotes(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({ "available": false, "remotes": [] })));
        };
        let result = GitRemoteService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 远端服务不可用。"))?
            .read_remotes(&repository, &is_cancelled);
        let Some(remotes) = result.remotes.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "remotes": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "remotes": remotes.iter().map(remote_payload).collect::<Vec<_>>(),
        })))
    }

    fn read_references(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "branches": [],
                "tags": [],
            })));
        };
        let result = GitReferenceService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 引用服务不可用。"))?
            .read(&repository, &is_cancelled);
        let Some(snapshot) = result.snapshot.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "branches": [],
                "tags": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "branches": snapshot.branches.iter().map(|branch| json!({
                "name": branch.name,
                "isRemote": branch.is_remote,
                "isCurrent": branch.is_current,
                "upstream": branch.upstream,
                "commitHash": branch.commit_hash,
                "subject": branch.subject,
            })).collect::<Vec<_>>(),
            "tags": snapshot.tags.iter().map(|tag| json!({
                "name": tag.name,
                "commitHash": tag.commit_hash,
                "isAnnotated": tag.is_annotated,
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_my_branches(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "author": null,
                "mine": [],
            })));
        };
        let result = GitReferenceService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 引用服务不可用。"))?
            .read_my_branches(&repository, &is_cancelled);
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "author": null,
                "mine": [],
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "author": result.author,
            "mine": result.mine,
        })))
    }

    fn read_authors(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({ "available": false, "authors": [] })));
        };
        let result = GitHistoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 历史服务不可用。"))?
            .read_authors(&repository, &is_cancelled);
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "authors": [],
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "authors": result.authors.iter().map(|author| json!({
                "name": author.name,
                "email": author.email,
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_stashes(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({ "available": false, "stashes": [] })));
        };
        self.project_stashes(&runtime, &repository, &is_cancelled)
    }

    fn project_stashes<F>(
        &self,
        runtime: &GitRuntimeInfo,
        repository: &GitRepositorySnapshot,
        is_cancelled: &F,
    ) -> Result<Value, BridgeError>
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        let service = GitWorkspaceStateService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?;
        let result = service.read_stashes(repository, is_cancelled);
        let Some(stashes) = result.stashes.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "stashes": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "stashes": stashes.iter().map(stash_payload).collect::<Vec<_>>(),
        })))
    }

    fn read_stash_list<F>(
        &self,
        runtime: &GitRuntimeInfo,
        repository: &GitRepositorySnapshot,
        is_cancelled: &F,
    ) -> (bool, Option<String>, Vec<GitStashInfo>)
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        let Ok(service) = GitWorkspaceStateService::new(runtime.clone()) else {
            return (false, Some("Git 工作区服务不可用。".to_owned()), Vec::new());
        };
        let result = service.read_stashes(repository, is_cancelled);
        if result.is_success {
            if let Some(stashes) = result.stashes {
                return (true, None, stashes);
            }
        }
        (false, result.error_message, Vec::new())
    }

    fn read_stash_content(
        &self,
        params: &Value,
        cancel: &CancelToken,
    ) -> Result<Value, BridgeError> {
        let reference = param_str(params, "reference")
            .ok_or_else(|| BridgeError::validation("git/stash-content 需要 reference 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitWorkspaceStateService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?
            .read_stash_files(&repository, reference, &is_cancelled);
        let Some(files) = result.files.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "files": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "files": files.iter().map(|file| json!({
                "path": file.path,
                "status": file.status,
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_worktrees(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({ "available": false, "worktrees": [] })));
        };
        self.project_worktrees(&runtime, &repository, &is_cancelled)
    }

    fn project_worktrees<F>(
        &self,
        runtime: &GitRuntimeInfo,
        repository: &GitRepositorySnapshot,
        is_cancelled: &F,
    ) -> Result<Value, BridgeError>
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        let result = GitWorktreeService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git Worktree 服务不可用。"))?
            .read(repository, is_cancelled);
        let Some(worktrees) = result.worktrees.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
                "worktrees": [],
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "worktrees": worktrees.iter().map(|worktree| json!({
                "path": worktree.path,
                "branch": worktree.branch,
                "commitHash": worktree.commit_hash,
                "isBare": worktree.is_bare,
                "isDetached": worktree.is_detached,
                "isLocked": worktree.is_locked,
                "isPrunable": worktree.is_prunable,
                "isMain": worktree.is_main,
            })).collect::<Vec<_>>(),
        })))
    }

    fn read_worktree_removal(
        &self,
        params: &Value,
        cancel: &CancelToken,
    ) -> Result<Value, BridgeError> {
        let path = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("git/worktree-removal 需要 path 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitWorktreeService::new(runtime)
            .map_err(|_| BridgeError::internal("Git Worktree 服务不可用。"))?
            .inspect_removal_readiness(&repository, path, &is_cancelled);
        let Some(readiness) = result.readiness.as_ref().filter(|_| result.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
            })));
        };
        Ok(clean_json(json!({
            "available": true,
            "canRemove": readiness.can_remove,
            "isClean": readiness.is_clean,
            "hasActiveTerminal": readiness.has_active_terminal,
            "reason": readiness.reason,
        })))
    }

    fn inspect_operation(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitOperationService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 操作会话服务不可用。"))?
            .inspect(&repository, &is_cancelled);
        Ok(operation_payload(&result))
    }

    fn read_conflicts(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "files": [],
                "operation": "None",
            })));
        };
        let status = self.read_status_cached(&runtime, &repository, &is_cancelled)?;
        let Some(snapshot) = status.snapshot.as_ref().filter(|_| status.is_success) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": status.error_message,
                "files": [],
            })));
        };
        self.ensure_git_watcher(&repository);
        Ok(clean_json(json!({
            "available": true,
            "operation": enum_name(&repository.operation),
            "hasConflicts": repository.has_conflicts,
            "files": snapshot.files.iter()
                .filter(|file| file.kind == GitChangeKind::Unmerged)
                .map(|file| {
                    let (directory, name) = split_relative(&file.relative_path);
                    json!({
                        "path": file.relative_path,
                        "name": name,
                        "directory": directory,
                    })
                })
                .collect::<Vec<_>>(),
        })))
    }
}

impl GitHandler {
    fn init_repository(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let default_path = self.workspace_root_text();
        let raw_path = param_str(params, "path").unwrap_or(&default_path).trim();
        if raw_path.is_empty() {
            return Err(BridgeError::validation("git/init 的 path 不能为空。"));
        }
        let full_path = match std::path::absolute(raw_path) {
            Ok(path) => path,
            Err(_) => {
                return Ok(clean_json(json!({
                    "available": false,
                    "reason": "目录路径无效或无法访问。",
                })));
            }
        };
        if !full_path.is_dir() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": "目录不存在或无法访问。",
            })));
        }
        let path = full_path.to_string_lossy().into_owned();
        if path.starts_with("\\\\") {
            return Ok(clean_json(json!({
                "available": false,
                "reason": "Augit 只支持本机固定磁盘上的目录。",
            })));
        }
        if !is_fixed_local_path(&path) {
            return Ok(clean_json(json!({
                "available": false,
                "reason": "Augit 只支持本机固定磁盘上的目录。",
            })));
        }
        let confirmed = param_bool(params, "confirm").unwrap_or(false);
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, _) = self.resolve_git(&is_cancelled)?;
        if !runtime.is_available() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": runtime.unavailable_reason,
            })));
        }
        if !full_path.is_dir() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": format!("目标目录不存在：{path}"),
            })));
        }
        let service = GitRepositoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 仓库服务不可用。"))?;
        let inspection = service.inspect(&path, &is_cancelled);
        let Some(repository) = inspection
            .repository
            .as_ref()
            .filter(|_| inspection.is_success)
        else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": inspection.error_message.unwrap_or_else(|| "无法检查目标目录。".to_owned()),
            })));
        };
        if repository.is_repository() {
            return Ok(clean_json(if confirmed {
                json!({
                    "available": true,
                    "initialized": true,
                    "alreadyUnderGit": true,
                    "path": path,
                })
            } else {
                json!({
                    "available": true,
                    "initialized": false,
                    "requiresConfirmation": true,
                    "path": path,
                })
            }));
        }
        let result = service.initialize(&path, &is_cancelled);
        self.invalidate_resolution();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "initialized": true,
            "alreadyUnderGit": false,
            "path": path,
        })))
    }

    fn create_commit(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let message = param_str(params, "message").unwrap_or("").to_owned();
        let amend = param_bool(params, "amend").unwrap_or(false);
        let paths = params
            .get("paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|path| !path.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitCommitService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 提交服务不可用。"))?;
        let request = GitCommitRequest {
            selected_relative_paths: paths,
            message,
            amend,
            message_source: GitCommitMessageSource::UserInput,
        };
        let result = service.commit(&repository, &request, &is_cancelled);
        self.invalidate_resolution();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "committed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "committed": true,
            "commitHash": result.commit_hash,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
            "remaining": result.actual_status.as_ref().map(|status| status.files.len()).unwrap_or(0),
        })))
    }

    fn push(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let remote_name = param_str(params, "remote");
        let branch_name = param_str(params, "branch");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitRemoteService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 远端服务不可用。"))?;
        let result = service.push(&repository, remote_name, branch_name, &is_cancelled);
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "pushed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "pushed": true,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
            "remotes": result.actual_remotes.as_ref().map(Vec::len).unwrap_or(0),
        })))
    }

    fn checkout(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let name = param_str(params, "name")
            .ok_or_else(|| BridgeError::validation("git/checkout 需要 name 参数。"))?;
        let kind = param_str(params, "kind").unwrap_or("branch");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitReferenceService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 引用服务不可用。"))?;
        let result = match kind {
            "tag" => service.checkout_reference(&repository, name, &is_cancelled),
            "remote" => service.create_tracking_branch(
                &repository,
                local_branch_name_for(name),
                name,
                &is_cancelled,
            ),
            _ => service.switch_branch(&repository, name, &is_cancelled),
        };
        self.invalidate_status_cache();
        if !result.is_success {
            let overwrite_paths = parse_checkout_overwrite_paths(result.error_message.as_deref());
            return Ok(clean_json(json!({
                "available": true,
                "switched": false,
                "reason": result.error_message,
                "overwriteRisk": !overwrite_paths.is_empty(),
                "overwritePaths": overwrite_paths,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "switched": true,
            "detached": result.actual_status.as_ref().map(|status| status.is_detached).unwrap_or(false),
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
        })))
    }

    fn smart_checkout(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let name = param_str(params, "name")
            .ok_or_else(|| BridgeError::validation("git/checkout-smart 需要 name 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitOperationService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 操作会话服务不可用。"))?
            .smart_checkout(&repository, name, &is_cancelled);
        self.invalidate_resolution();
        Ok(clean_json(json!({
            "available": true,
            "switched": result.is_success,
            "ok": result.is_success,
            "reason": result.error_message,
            "session": session_payload(result.session.as_ref()),
        })))
    }

    fn branch(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let action = param_str(params, "action")
            .ok_or_else(|| BridgeError::validation("git/branch 需要 action 参数。"))?;
        let name = param_str(params, "name");
        let names = string_list(params, "names");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitReferenceService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 引用服务不可用。"))?;
        if action == "delete" {
            let targets = if !names.is_empty() {
                names
            } else if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                vec![name.to_owned()]
            } else {
                Vec::new()
            };
            if targets.is_empty() {
                return Err(BridgeError::validation(
                    "git/branch 的 delete 需要 name 或 names 参数。",
                ));
            }
            let force = param_bool(params, "force").unwrap_or(false);
            let mut deleted = Vec::new();
            let mut refused: Vec<(String, String)> = Vec::new();
            for target in targets {
                let result = service.delete_branch(&repository, &target, force, &is_cancelled);
                if result.is_success {
                    deleted.push(target);
                } else {
                    refused.push((
                        target,
                        result
                            .error_message
                            .unwrap_or_else(|| "删除失败。".to_owned()),
                    ));
                }
            }
            self.invalidate_status_cache();
            let reason = refused.first().map(|(_, reason)| reason.clone());
            return Ok(clean_json(json!({
                "available": true,
                "changed": !deleted.is_empty(),
                "deleted": deleted,
                "refused": refused.into_iter().map(|(name, reason)| json!({
                    "name": name,
                    "reason": reason,
                })).collect::<Vec<_>>(),
                "reason": reason,
            })));
        }
        let Some(name) = name.filter(|name| !name.trim().is_empty()) else {
            return Err(BridgeError::validation("git/branch 需要 name 参数。"));
        };
        let result = match action {
            "create" => service.create_branch(
                &repository,
                name,
                param_str(params, "startPoint"),
                &is_cancelled,
            ),
            "rename" => service.rename_branch(
                &repository,
                param_str(params, "from").unwrap_or(""),
                name,
                &is_cancelled,
            ),
            _ => {
                return Err(BridgeError::validation(format!("未知的分支动作：{action}")));
            }
        };
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "changed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "changed": true,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
        })))
    }

    fn tag(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let action = param_str(params, "action")
            .ok_or_else(|| BridgeError::validation("git/tag 需要 action 参数。"))?;
        let name = param_str(params, "name")
            .ok_or_else(|| BridgeError::validation("git/tag 需要 name 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitReferenceService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 引用服务不可用。"))?;
        let result = match action {
            "create" => service.create_tag(
                &repository,
                name,
                param_str(params, "target"),
                param_str(params, "message"),
                &is_cancelled,
            ),
            "delete" => service.delete_local_tag(&repository, name, &is_cancelled),
            _ => {
                return Err(BridgeError::validation(format!("未知的标签动作：{action}")));
            }
        };
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "changed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "changed": true,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
        })))
    }

    fn write_remote(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let action = param_str(params, "action")
            .ok_or_else(|| BridgeError::validation("git/remote-write 需要 action 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitRemoteService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 远端服务不可用。"))?;
        let result = match action {
            "add" => service.add_remote(
                &repository,
                param_str(params, "name").unwrap_or(""),
                param_str(params, "fetchUrl").unwrap_or(""),
                param_str(params, "pushUrl"),
                &is_cancelled,
            ),
            "update" => service.update_remote(
                &repository,
                param_str(params, "currentName").unwrap_or(""),
                param_str(params, "name").unwrap_or(""),
                param_str(params, "fetchUrl").unwrap_or(""),
                param_str(params, "pushUrl"),
                &is_cancelled,
            ),
            "delete" => service.delete_remote(
                &repository,
                param_str(params, "name").unwrap_or(""),
                &is_cancelled,
            ),
            _ => {
                return Err(BridgeError::validation(format!("未知的远端动作：{action}")));
            }
        };
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "changed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "changed": true,
            "remotes": result.actual_remotes.as_ref().map(|remotes| {
                remotes.iter().map(remote_payload).collect::<Vec<_>>()
            }),
        })))
    }

    fn fetch_core<F>(&self, params: &Value, is_cancelled: &F) -> Result<Value, BridgeError>
    where
        F: Fn() -> bool + Send + Sync + ?Sized,
    {
        let remote_name = param_str(params, "remote");
        let branch_name = param_str(params, "branch");
        let branches = string_list(params, "branches");
        let (runtime, repository) = self.resolve_git(is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitRemoteService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 远端服务不可用。"))?;
        if !branches.is_empty() {
            for name in &branches {
                let one = service.fetch_branch(&repository, name, is_cancelled);
                self.invalidate_status_cache();
                if !one.is_success {
                    return Ok(clean_json(json!({
                        "available": true,
                        "fetched": false,
                        "reason": format!("{name}：{}", one.error_message.unwrap_or_default()),
                    })));
                }
            }
            return Ok(clean_json(json!({
                "available": true,
                "fetched": true,
                "branches": branches,
            })));
        }
        let result = match branch_name.filter(|branch| !branch.trim().is_empty()) {
            Some(branch) => service.fetch_branch(&repository, branch.trim(), is_cancelled),
            None => service.fetch(&repository, remote_name, is_cancelled),
        };
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "fetched": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "fetched": true,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
        })))
    }

    fn rollback(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let mut requested_paths: Option<Vec<String>> =
            params.get("paths").and_then(Value::as_array).map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|path| !path.trim().is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            });
        if requested_paths
            .as_ref()
            .is_none_or(|paths| paths.is_empty())
        {
            requested_paths = param_str(params, "path")
                .filter(|path| !path.trim().is_empty())
                .map(|path| vec![path.to_owned()]);
        }
        let Some(requested_paths) = requested_paths else {
            return Err(BridgeError::validation(
                "git/rollback 需要 path 或 paths 参数。",
            ));
        };
        let delete_locally_added_files =
            param_bool(params, "deleteLocallyAddedFiles").unwrap_or(true);
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let status = self.read_status_cached(&runtime, &repository, &is_cancelled)?;
        let Some(snapshot) = status.snapshot.as_ref().filter(|_| status.is_success) else {
            return Ok(clean_json(json!({
                "available": true,
                "rolledBack": false,
                "reason": status.error_message.unwrap_or_else(|| "无法读取当前改动列表。".to_owned()),
            })));
        };
        let mut by_path: HashMap<String, GitChangedFile> = HashMap::new();
        for file in &snapshot.files {
            by_path.insert(
                file.relative_path.replace('\\', "/").to_lowercase(),
                file.clone(),
            );
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut files: Vec<GitChangedFile> = Vec::new();
        for requested in requested_paths {
            let normalized = requested.replace('\\', "/");
            let key = normalized.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Some(file) = by_path.get(&key) else {
                return Ok(clean_json(json!({
                    "available": true,
                    "rolledBack": false,
                    "reason": "该文件已不在改动列表中，可能已被外部处理。",
                })));
            };
            files.push(file.clone());
        }
        if files.is_empty() {
            return Ok(clean_json(json!({
                "available": true,
                "rolledBack": false,
                "reason": "没有选择要回滚的文件。",
            })));
        }
        let service = GitWorkspaceStateService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?;
        let result = service.rollback_many(
            &repository,
            &files,
            delete_locally_added_files,
            &is_cancelled,
        );
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "rolledBack": false,
                "reason": result.error_message,
            })));
        }
        let recycled = delete_locally_added_files && files.iter().any(was_rollback_file_recycled);
        Ok(clean_json(json!({
            "available": true,
            "rolledBack": true,
            "paths": files.iter().map(|file| file.relative_path.clone()).collect::<Vec<_>>(),
            "deleteLocallyAddedFiles": delete_locally_added_files,
            "recycled": recycled,
        })))
    }

    fn reset(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let target = param_str(params, "target").unwrap_or("").trim().to_owned();
        if target.is_empty() {
            return Ok(clean_json(json!({
                "available": true,
                "reset": false,
                "reason": "请输入 Reset 目标提交。",
            })));
        }
        let mode_text = param_str(params, "mode").unwrap_or("Hard");
        let mode = match mode_text.to_lowercase().as_str() {
            "soft" | "0" => GitResetMode::Soft,
            "mixed" | "1" => GitResetMode::Mixed,
            "hard" | "2" => GitResetMode::Hard,
            _ => {
                return Ok(clean_json(json!({
                    "available": true,
                    "reset": false,
                    "reason": "Reset 模式无效，请选择 Soft、Mixed 或 Hard。",
                })));
            }
        };
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitWorkspaceStateService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?;
        let result = service.reset(&repository, &target, mode, &is_cancelled);
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "reset": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "reset": true,
            "target": target,
            "mode": enum_name(&mode),
        })))
    }

    fn create_stash(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let message = param_str(params, "message").map(ToOwned::to_owned);
        let keep_index = param_bool(params, "keepIndex").unwrap_or(false);
        let include_untracked = param_bool(params, "includeUntracked").unwrap_or(false);
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let (before_ok, _, before) = self.read_stash_list(&runtime, &repository, &is_cancelled);
        let result = GitWorkspaceStateService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?
            .stash_with_options(
                &repository,
                message.as_deref(),
                include_untracked,
                keep_index,
                &is_cancelled,
            );
        self.invalidate_status_cache();
        let (after_ok, after_reason, after) =
            self.read_stash_list(&runtime, &repository, &is_cancelled);
        let created = result.is_success && before_ok && after_ok && after.len() > before.len();
        let reason = if created {
            None
        } else {
            result.error_message.clone().or_else(|| {
                if before_ok && after_ok {
                    Some("没有需要暂存的改动。".to_owned())
                } else {
                    after_reason.clone()
                }
            })
        };
        let stashes = if after_ok {
            clean_json(json!({
                "available": true,
                "reason": null,
                "stashes": after.iter().map(stash_payload).collect::<Vec<_>>(),
            }))
        } else {
            clean_json(json!({
                "available": false,
                "reason": after_reason,
                "stashes": [],
            }))
        };
        Ok(clean_json(json!({
            "available": true,
            "ok": created,
            "reason": reason,
            "stashes": stashes,
        })))
    }

    fn write_stash(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let action = param_str(params, "action").unwrap_or("").to_lowercase();
        if !matches!(action.as_str(), "apply" | "pop" | "drop") {
            return Err(BridgeError::validation(format!(
                "未知的 Stash 动作：{action}。"
            )));
        }
        let reference = param_str(params, "reference")
            .ok_or_else(|| BridgeError::validation("git/stash-write 需要 reference 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let service = GitWorkspaceStateService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git 工作区服务不可用。"))?;
        let result = match action.as_str() {
            "apply" => service.unstash(&repository, reference, true, &is_cancelled),
            "pop" => service.unstash(&repository, reference, false, &is_cancelled),
            _ => service.delete_stash(&repository, reference, &is_cancelled),
        };
        self.invalidate_status_cache();
        let stashes = self.project_stashes(&runtime, &repository, &is_cancelled)?;
        Ok(clean_json(json!({
            "available": true,
            "ok": result.is_success,
            "reason": result.error_message,
            "stashes": stashes,
        })))
    }

    fn write_worktree(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let destination = param_str(params, "destination")
            .ok_or_else(|| BridgeError::validation("git/worktree-write 需要 destination 参数。"))?;
        let branch = param_str(params, "branch")
            .ok_or_else(|| BridgeError::validation("git/worktree-write 需要 branch 参数。"))?;
        let new_branch = param_str(params, "newBranch");
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitWorktreeService::new(runtime)
            .map_err(|_| BridgeError::internal("Git Worktree 服务不可用。"))?
            .create(&repository, destination, branch, new_branch, &is_cancelled);
        self.invalidate_status_cache();
        if !result.is_success {
            return Ok(clean_json(json!({
                "available": true,
                "changed": false,
                "reason": result.error_message,
            })));
        }
        Ok(clean_json(json!({
            "available": true,
            "changed": true,
            "branch": result.actual_status.as_ref().and_then(|status| status.current_branch.clone()),
        })))
    }

    fn remove_worktree(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let path = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("git/worktree-remove 需要 path 参数。"))?;
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitWorktreeService::new(runtime.clone())
            .map_err(|_| BridgeError::internal("Git Worktree 服务不可用。"))?
            .remove(&repository, path, &is_cancelled);
        self.invalidate_status_cache();
        let worktrees = self.project_worktrees(&runtime, &repository, &is_cancelled)?;
        Ok(clean_json(json!({
            "available": true,
            "ok": result.is_success,
            "reason": result.error_message,
            "worktrees": worktrees,
        })))
    }

    fn run_operation_action(
        &self,
        params: &Value,
        cancel: &CancelToken,
    ) -> Result<Value, BridgeError> {
        let name = param_str(params, "action")
            .ok_or_else(|| BridgeError::validation("git/operation-action 需要 action 参数。"))?;
        let action = match name.to_lowercase().as_str() {
            "continue" => GitOperationAction::Continue,
            "skip" => GitOperationAction::Skip,
            "abort" => GitOperationAction::Abort,
            _ => {
                return Err(BridgeError::validation(format!(
                    "未知的操作会话动作：{name}。"
                )));
            }
        };
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, repository) = self.resolve_git(&is_cancelled)?;
        let Some(repository) = usable_working_tree(runtime.clone(), repository) else {
            return Ok(clean_json(json!({
                "available": false,
                "reason": NOT_WORKING_TREE,
            })));
        };
        let result = GitOperationService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 操作会话服务不可用。"))?
            .execute_action(&repository, action, &is_cancelled);
        self.invalidate_resolution();
        Ok(operation_payload(&result))
    }

    fn clone_repository(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let source = param_str(params, "source").unwrap_or("").trim();
        let destination = param_str(params, "destination").unwrap_or("").trim();
        let depth = param_i64(params, "depth")
            .map(|value| value.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        if source.is_empty() {
            return Ok(clean_json(json!({
                "available": false,
                "field": "source",
                "reason": "请填写仓库地址。",
            })));
        }
        if destination.is_empty() {
            return Ok(clean_json(json!({
                "available": false,
                "field": "destination",
                "reason": "请选择目标目录。",
            })));
        }
        if depth.is_some_and(|value| value < 1) {
            return Ok(clean_json(json!({
                "available": false,
                "field": "depth",
                "reason": "浅克隆深度必须是正整数。",
            })));
        }
        let full_destination = match std::path::absolute(destination) {
            Ok(path) => path,
            Err(_) => {
                return Ok(clean_json(json!({
                    "available": false,
                    "field": "destination",
                    "reason": "目标目录路径不合法。",
                })));
            }
        };
        if full_destination.is_dir()
            && std::fs::read_dir(&full_destination)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false)
        {
            return Ok(clean_json(json!({
                "available": false,
                "field": "destination",
                "reason": "目标目录不为空，请换一个目录。",
            })));
        }
        let full_destination = full_destination.to_string_lossy().into_owned();
        let is_cancelled = || cancel.is_cancelled();
        let (runtime, _) = self.resolve_git(&is_cancelled)?;
        if !runtime.is_available() {
            return Ok(clean_json(json!({
                "available": false,
                "reason": "未找到可用的 Git。",
            })));
        }
        let service = GitRepositoryService::new(runtime)
            .map_err(|_| BridgeError::internal("Git 仓库服务不可用。"))?;
        let result = service.clone(source, &full_destination, depth, &is_cancelled);
        self.invalidate_resolution();
        Ok(clean_json(json!({
            "available": result.is_success,
            "reason": result.error_message,
            "path": result.is_success.then(|| full_destination.clone()),
        })))
    }
}

fn usable_working_tree(
    runtime: GitRuntimeInfo,
    repository: Option<GitRepositorySnapshot>,
) -> Option<GitRepositorySnapshot> {
    if !runtime.is_available() {
        return None;
    }
    repository.filter(|repository| repository.kind == GitRepositoryKind::WorkingTree)
}

fn non_empty_list(values: Vec<String>) -> Option<Vec<String>> {
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(7).collect()
}

fn status_file_payload(file: &GitChangedFile) -> Value {
    let (directory, name) = split_relative(&file.relative_path);
    clean_json(json!({
        "path": file.relative_path,
        "name": name,
        "directory": directory,
        "group": enum_name(&file.group),
        "kind": enum_name(&file.kind),
        "original": file.original_relative_path,
        "staged": file.has_staged_changes,
        "workingTree": file.has_working_tree_changes,
        "indexStatus": file.index_status.to_string(),
        "workTreeStatus": file.work_tree_status.to_string(),
    }))
}

fn history_commit_payload(entry: &GitHistoryEntry) -> Value {
    clean_json(json!({
        "hash": entry.short_hash,
        "fullHash": entry.full_hash,
        "subject": entry.subject,
        "author": entry.author_name,
        "authorEmail": entry.author_email,
        "committerName": entry.committer_name,
        "committerEmail": entry.committer_email,
        "date": format_local_minute(&entry.author_date),
        "graph": entry.graph,
        "parents": entry.parent_hashes.iter().map(|parent| short_hash(parent)).collect::<Vec<_>>(),
        "references": entry.references.iter().map(|reference| reference.name.clone()).collect::<Vec<_>>(),
    }))
}

fn file_history_commit_payload(entry: &GitHistoryEntry, now: DateTime<FixedOffset>) -> Value {
    clean_json(json!({
        "hash": entry.short_hash,
        "fullHash": entry.full_hash,
        "subject": entry.subject,
        "author": entry.author_name,
        "authorEmail": entry.author_email,
        "committerName": entry.committer_name,
        "committerEmail": entry.committer_email,
        "date": format_pretty_date(&entry.author_date, now),
        "dateTime": format_local_short_datetime(&entry.author_date),
    }))
}

fn remote_payload(remote: &GitRemoteInfo) -> Value {
    json!({
        "name": remote.name,
        "fetchUrl": remote.fetch_url,
        "pushUrl": remote.push_url,
    })
}

fn stash_payload(stash: &GitStashInfo) -> Value {
    json!({
        "reference": stash.reference,
        "message": stash.message,
        "branch": stash.branch,
        "subject": stash.subject,
        "date": format_local_minute(&stash.date),
    })
}

fn session_payload(session: Option<&GitOperationSession>) -> Value {
    let Some(session) = session else {
        return Value::Null;
    };
    clean_json(json!({
        "kind": enum_name(&session.kind),
        "inProgress": session.is_in_progress,
        "hasConflicts": session.has_conflicts,
        "branch": session.current_branch,
        "canContinue": session.can_continue,
        "canSkip": session.can_skip,
        "canAbort": session.can_abort,
        "supportsContinue": session.supports_continue,
        "currentStep": session.current_step,
        "totalSteps": session.total_steps,
        "conflicts": session.conflict_files.iter().map(|file| json!({
            "path": file.relative_path,
            "hasAncestor": file.has_ancestor,
            "hasYours": file.has_yours,
            "hasTheirs": file.has_theirs,
        })).collect::<Vec<_>>(),
    }))
}

fn operation_payload(result: &GitAdvancedOperationResult) -> Value {
    clean_json(json!({
        "available": true,
        "ok": result.is_success,
        "reason": result.error_message,
        "session": session_payload(result.session.as_ref()),
    }))
}

impl BridgeHandler for GitHandler {
    fn handle(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Option<Result<Value, BridgeError>> {
        let result = match method {
            "git/status" => self.read_status(cancel),
            "git/detect" => self.read_git_detection(cancel),
            "git/init" => self.write(cancel, |token| self.init_repository(params, token)),
            "git/history" => self.read_history(params, cancel),
            "git/last-commit-message" => self.read_last_commit_message(cancel),
            "git/blame" => self.read_blame(params, cancel),
            "git/file-history" => self.read_file_history(params, cancel),
            "git/commit" => self.write(cancel, |token| self.read_commit(params, token)),
            "git/commit-create" => self.write(cancel, |token| self.create_commit(params, token)),
            "git/push" => self.write(cancel, |token| self.push(params, token)),
            "git/checkout" => self.write(cancel, |token| self.checkout(params, token)),
            "git/checkout-smart" => self.write(cancel, |token| self.smart_checkout(params, token)),
            "git/branch" => self.write(cancel, |token| self.branch(params, token)),
            "git/tag" => self.write(cancel, |token| self.tag(params, token)),
            "git/fetch" => self.fetch(params, cancel),
            "git/fetch-cancel" => Ok(self.cancel_fetch(params)),
            "git/unpushed" => self.read_unpushed(cancel),
            "git/remote-write" => self.write(cancel, |token| self.write_remote(params, token)),
            "git/diff" => self.read_diff(params, cancel),
            "git/rollback" => self.write(cancel, |token| self.rollback(params, token)),
            "git/reset" => self.write(cancel, |token| self.reset(params, token)),
            "git/remotes" => self.read_remotes(cancel),
            "git/references" => self.read_references(cancel),
            "git/branches-mine" => self.read_my_branches(cancel),
            "git/authors" => self.read_authors(cancel),
            "git/stashes" => self.read_stashes(cancel),
            "git/stash" => self.write(cancel, |token| self.create_stash(params, token)),
            "git/stash-write" => self.write(cancel, |token| self.write_stash(params, token)),
            "git/stash-content" => self.read_stash_content(params, cancel),
            "git/worktrees" => self.read_worktrees(cancel),
            "git/worktree-write" => self.write(cancel, |token| self.write_worktree(params, token)),
            "git/worktree-removal" => self.read_worktree_removal(params, cancel),
            "git/worktree-remove" => {
                self.write(cancel, |token| self.remove_worktree(params, token))
            }
            "git/operation" => self.inspect_operation(cancel),
            "git/operation-action" => {
                self.write(cancel, |token| self.run_operation_action(params, token))
            }
            "git/conflicts" => self.read_conflicts(cancel),
            "git/clone" => self.write(cancel, |token| self.clone_repository(params, token)),
            "write/cancel" => Ok(self.cancel_write()),
            _ => return None,
        };
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_git_parse_checkout_overwrite_paths_handles_tab_and_legacy_formats() {
        let modern =
            "error: Your local changes to the following files would be overwritten by checkout:\n\
\tfile one.txt\n\tdir/file2.txt\n\
Please commit your changes or stash them before you switch branches.\nAborting\n";
        assert_eq!(
            parse_checkout_overwrite_paths(Some(modern)),
            vec!["file one.txt".to_owned(), "dir/file2.txt".to_owned()]
        );

        let legacy = concat!(
            "The following untracked working tree files would be overwritten by merge:\n",
            "  u.txt  dir/v.txt\n",
            "Please move or remove them before you merge.\nAborting\n"
        );
        assert_eq!(
            parse_checkout_overwrite_paths(Some(legacy)),
            vec!["u.txt".to_owned(), "dir/v.txt".to_owned()]
        );

        let duplicated =
            "Your local changes to the following files would be overwritten by checkout:\n\
\tdup.txt\n\tdup.txt\n\tdone.txt\n";
        assert_eq!(
            parse_checkout_overwrite_paths(Some(duplicated)),
            vec!["dup.txt".to_owned(), "done.txt".to_owned()]
        );
        assert!(parse_checkout_overwrite_paths(None).is_empty());
        assert!(parse_checkout_overwrite_paths(Some("fatal: unrelated error")).is_empty());
    }

    #[test]
    fn bridge_git_local_branch_name_strips_only_first_remote_separator() {
        assert_eq!(local_branch_name_for("origin/feat"), "feat");
        assert_eq!(
            local_branch_name_for("upstream/feature/nested"),
            "feature/nested"
        );
        assert_eq!(local_branch_name_for("no-separator"), "no-separator");
        assert_eq!(local_branch_name_for("origin/"), "origin/");
        assert_eq!(local_branch_name_for("origin"), "origin");
    }
}
