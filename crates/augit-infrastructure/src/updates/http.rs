//! 可注入的 HTTP 传输接口与基于系统 WinHTTP 的默认实现。
//!
//! 不新增网络 crate：WinHTTP 已是 Windows 系统组件，默认跟随系统代理并验证 TLS，
//! 重定向由 WinHTTP 处理，且拒绝 HTTPS 降级到明文 HTTP。

use std::ffi::c_void;
use std::fmt;
use std::io::{self, Read};
use std::ptr::{null, null_mut};

/// HTTP 响应；`body` 支持流式读取，避免把整个安装包留在内存。
pub struct HttpResponse {
    pub status: u16,
    pub content_length: Option<u64>,
    pub body: Box<dyn Read + Send>,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("content_length", &self.content_length)
            .finish_non_exhaustive()
    }
}

/// HTTP 获取阶段（不含响应体读取）的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    InvalidUrl(String),
    Timeout(String),
    Network { operation: String, code: u32 },
    Protocol(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(message) | Self::Protocol(message) => f.write_str(message),
            Self::Timeout(operation) => write!(f, "{operation}超时。"),
            Self::Network { operation, code } => {
                write!(f, "{operation}失败（Windows 错误码 {code}）。")
            }
        }
    }
}

impl std::error::Error for HttpError {}

/// 更新服务使用的网络抽象；测试可注入内存路由，生产默认使用 WinHTTP。
pub trait HttpTransport: Send + Sync {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError>;
}

const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const WINHTTP_QUERY_FLAG_NUMBER64: u32 = 0x0800_0000;
const ERROR_WINHTTP_TIMEOUT: u32 = 12002;

type HInternet = *mut c_void;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        pszagentw: *const u16,
        dwaccesstype: u32,
        pszproxyw: *const u16,
        pszproxybypassw: *const u16,
        dwflags: u32,
    ) -> HInternet;
    fn WinHttpConnect(
        hsession: HInternet,
        pszswhostname: *const u16,
        nserverport: u16,
        dwreserved: u32,
    ) -> HInternet;
    fn WinHttpOpenRequest(
        hconnect: HInternet,
        pszverb: *const u16,
        pszobjectname: *const u16,
        pszversion: *const u16,
        pszreferrer: *const u16,
        ppwszaccepttypes: *const *const u16,
        dwflags: u32,
    ) -> HInternet;
    fn WinHttpSetTimeouts(
        hinternet: HInternet,
        nresolveTimeout: i32,
        nconnectTimeout: i32,
        nsendTimeout: i32,
        nreceiveTimeout: i32,
    ) -> i32;
    fn WinHttpSendRequest(
        hrequest: HInternet,
        lpszheaders: *const u16,
        dwheaderslength: u32,
        lpoptional: *mut c_void,
        dwoptionallength: u32,
        dwtotallength: usize,
        dwcontext: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(hrequest: HInternet, lpreserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        hrequest: HInternet,
        dwinfolevel: u32,
        pwszname: *const u16,
        lpbuffer: *mut c_void,
        lpdwbufferlength: *mut u32,
        lpdwindex: *mut u32,
    ) -> i32;
    fn WinHttpQueryDataAvailable(hrequest: HInternet, lpdwnumberofbytesavailable: *mut u32) -> i32;
    fn WinHttpReadData(
        hrequest: HInternet,
        lpbuffer: *mut c_void,
        dwnumberofbytestoread: u32,
        lpdwnumberofbytesread: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(hinternet: HInternet) -> i32;
}

struct WinHttpHandle(HInternet);

// WinHTTP 同步句柄只由所属响应对象在线程间移动，不并发访问同一句柄。
unsafe impl Send for WinHttpHandle {}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn winhttp_error(operation: &str) -> HttpError {
    let code = io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
    if code == ERROR_WINHTTP_TIMEOUT {
        return HttpError::Timeout(operation.to_owned());
    }
    HttpError::Network {
        operation: operation.to_owned(),
        code,
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

struct ParsedUrl<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path_and_query: String,
}

fn parse_url(url: &str) -> Result<ParsedUrl<'_>, HttpError> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        // 协议大小写不敏感。
        let Some(separator) = url.find("://") else {
            return Err(HttpError::InvalidUrl("HTTP 地址格式无效。".to_owned()));
        };
        let scheme = &url[..separator];
        let rest = &url[separator + 3..];
        if scheme.eq_ignore_ascii_case("https") {
            (true, rest)
        } else if scheme.eq_ignore_ascii_case("http") {
            (false, rest)
        } else {
            return Err(HttpError::InvalidUrl(format!(
                "不支持的 HTTP 协议：{scheme}。"
            )));
        }
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(HttpError::InvalidUrl("HTTP 地址缺少有效主机。".to_owned()));
    }
    let (host, port) = if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            return Err(HttpError::InvalidUrl("IPv6 主机格式无效。".to_owned()));
        };
        let host = &authority[..=end];
        let port = if authority.len() > end + 1 {
            let Some(port_text) = authority[end + 1..].strip_prefix(':') else {
                return Err(HttpError::InvalidUrl("HTTP 端口格式无效。".to_owned()));
            };
            port_text
                .parse::<u16>()
                .map_err(|_| HttpError::InvalidUrl("HTTP 端口格式无效。".to_owned()))?
        } else if secure {
            443
        } else {
            80
        };
        (host, port)
    } else if let Some((host, port_text)) = authority.rsplit_once(':') {
        let port = port_text
            .parse::<u16>()
            .map_err(|_| HttpError::InvalidUrl("HTTP 端口格式无效。".to_owned()))?;
        (host, port)
    } else {
        (authority, if secure { 443 } else { 80 })
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(HttpError::InvalidUrl("HTTP 主机格式无效。".to_owned()));
    }
    let mut path_and_query = String::new();
    if authority_end < rest.len() {
        let remaining = &rest[authority_end..];
        let without_fragment = remaining.split('#').next().unwrap_or("");
        if without_fragment.starts_with('/') {
            path_and_query.push_str(without_fragment);
        } else if without_fragment.starts_with('?') {
            path_and_query.push('/');
            path_and_query.push_str(without_fragment);
        }
    }
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    Ok(ParsedUrl {
        secure,
        host,
        port,
        path_and_query,
    })
}

/// 默认网络传输：系统 WinHTTP，同步 GET。
#[derive(Debug, Clone)]
pub struct WinHttpTransport {
    agent: Vec<u16>,
    resolve_timeout_ms: i32,
    connect_timeout_ms: i32,
    send_timeout_ms: i32,
    receive_timeout_ms: i32,
}

impl WinHttpTransport {
    /// `agent` 例如 `Augit/1.0.3`。默认超时为 C# 客户端同量级的 5 分钟接收上限。
    pub fn new(agent: impl AsRef<str>) -> Self {
        Self {
            agent: wide(agent.as_ref()),
            resolve_timeout_ms: 30_000,
            connect_timeout_ms: 30_000,
            send_timeout_ms: 60_000,
            receive_timeout_ms: 300_000,
        }
    }

    pub fn with_timeouts(
        agent: impl AsRef<str>,
        resolve_timeout_ms: i32,
        connect_timeout_ms: i32,
        send_timeout_ms: i32,
        receive_timeout_ms: i32,
    ) -> Self {
        Self {
            agent: wide(agent.as_ref()),
            resolve_timeout_ms,
            connect_timeout_ms,
            send_timeout_ms,
            receive_timeout_ms,
        }
    }
}

impl HttpTransport for WinHttpTransport {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        let parsed = parse_url(url)?;
        let session_raw = unsafe {
            WinHttpOpen(
                self.agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            )
        };
        let session_raw = if session_raw.is_null() {
            // 极旧的系统可能不识别自动代理模式，回退到默认代理配置。
            let fallback = unsafe {
                WinHttpOpen(
                    self.agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    null(),
                    null(),
                    0,
                )
            };
            if fallback.is_null() {
                return Err(winhttp_error("初始化 HTTP 会话"));
            }
            fallback
        } else {
            session_raw
        };
        let session = WinHttpHandle(session_raw);
        unsafe {
            let _ = WinHttpSetTimeouts(
                session.0,
                self.resolve_timeout_ms,
                self.connect_timeout_ms,
                self.send_timeout_ms,
                self.receive_timeout_ms,
            );
        }
        let host = wide(parsed.host);
        let connect_raw = unsafe { WinHttpConnect(session.0, host.as_ptr(), parsed.port, 0) };
        if connect_raw.is_null() {
            return Err(winhttp_error("连接更新服务器"));
        }
        let connect = WinHttpHandle(connect_raw);
        let verb = wide("GET");
        let object = wide(&parsed.path_and_query);
        let flags = if parsed.secure {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        let request_raw = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                object.as_ptr(),
                null(),
                null(),
                null(),
                flags,
            )
        };
        if request_raw.is_null() {
            return Err(winhttp_error("创建 HTTP 请求"));
        }
        let request = WinHttpHandle(request_raw);
        if unsafe { WinHttpSendRequest(request.0, null(), 0, null_mut(), 0, 0, 0) } == 0 {
            return Err(winhttp_error("发送 HTTP 请求"));
        }
        if unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
            return Err(winhttp_error("接收 HTTP 响应"));
        }
        let mut status = 0u32;
        let mut status_size = std::mem::size_of::<u32>() as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut status_size,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(winhttp_error("读取 HTTP 状态码"));
        }

        // 数字标志让 WinHTTP 直接返回 64 位长度；缺失该响应头（如 chunked）时保持 None。
        let mut content_length_value = 0u64;
        let mut length_size = std::mem::size_of::<u64>() as u32;
        let length_ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
                null(),
                (&mut content_length_value as *mut u64).cast(),
                &mut length_size,
                null_mut(),
            )
        };
        let content_length = (length_ok != 0).then_some(content_length_value);

        let body = Box::new(WinHttpBody {
            request,
            _connect: connect,
            _session: session,
            finished: false,
        });
        Ok(HttpResponse {
            status: status.min(u16::MAX as u32) as u16,
            content_length,
            body,
        })
    }
}

struct WinHttpBody {
    request: WinHttpHandle,
    // 子句柄先于父句柄关闭；字段声明顺序即析构顺序。
    _connect: WinHttpHandle,
    _session: WinHttpHandle,
    finished: bool,
}

impl Read for WinHttpBody {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.finished || buffer.is_empty() {
            return Ok(0);
        }
        let mut available = 0u32;
        if unsafe { WinHttpQueryDataAvailable(self.request.0, &mut available) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            self.finished = true;
            return Ok(0);
        }
        let wanted = buffer.len().min(available as usize).min(u32::MAX as usize) as u32;
        let mut received = 0u32;
        if unsafe {
            WinHttpReadData(
                self.request.0,
                buffer.as_mut_ptr().cast(),
                wanted,
                &mut received,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if received == 0 {
            self.finished = true;
        }
        Ok(received as usize)
    }
}
