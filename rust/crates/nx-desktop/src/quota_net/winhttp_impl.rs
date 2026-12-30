use super::{HttpRequest, HttpResponse, MAX_RESPONSE_BYTES};
use crate::ports::PortError;
use nx_providers::proxy::{self, CurlError, Route};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

mod quota {
    include!("winhttp_quota.rs");
}
pub(crate) use quota::send_early_anchor;
pub(super) use quota::send_quota;
#[cfg(test)]
pub(crate) use quota::{send_early_anchor_loopback, send_quota_loopback};

const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
const WINHTTP_DISABLE_REDIRECTS: u32 = 0x0000_0002;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const WINHTTP_QUERY_RAW_HEADERS_CRLF: u32 = 22;
const WINHTTP_OPTION_RECEIVE_TIMEOUT: u32 = 6;
pub(super) const DEFAULT_TIMEOUT_MS: u64 = 45_000;
const ERROR_WINHTTP_TIMEOUT: i32 = 12_002;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpConnect(
        session: *mut c_void,
        server: *const u16,
        port: u16,
        reserved: u32,
    ) -> *mut c_void;
    fn WinHttpOpenRequest(
        connect: *mut c_void,
        verb: *const u16,
        object: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn WinHttpSetOption(handle: *mut c_void, option: u32, buffer: *mut c_void, length: u32) -> i32;
    fn WinHttpSetTimeouts(
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    fn WinHttpSendRequest(
        request: *mut c_void,
        headers: *const u16,
        headers_length: u32,
        optional: *mut c_void,
        optional_length: u32,
        total_length: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: *mut c_void, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: *mut c_void,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        length: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpReadData(
        request: *mut c_void,
        buffer: *mut c_void,
        bytes_to_read: u32,
        bytes_read: *mut u32,
    ) -> i32;
    fn WinHttpQueryOption(
        handle: *mut c_void,
        option: u32,
        buffer: *mut c_void,
        length: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: *mut c_void) -> i32;
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this guard owns the WinHTTP handle and closes it once.
            unsafe {
                if !self.0.is_null() {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn invalid_request() -> PortError {
    PortError::Invalid("fixed HTTPS origin required".to_owned())
}

fn remaining_timeout_ms(deadline: Instant) -> Result<i32, PortError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(PortError::Timeout);
    }
    let remaining = deadline.saturating_duration_since(now).as_millis().max(1);
    Ok(remaining.min(i32::MAX as u128) as i32)
}

fn failure(message: &str, deadline: Instant) -> PortError {
    let last_error = std::io::Error::last_os_error().raw_os_error();
    if Instant::now() >= deadline || last_error == Some(ERROR_WINHTTP_TIMEOUT) {
        PortError::Timeout
    } else {
        PortError::Io(message.to_owned())
    }
}

#[allow(clippy::too_many_arguments)]
fn curl_request(
    route: &Route,
    request: &HttpRequest,
    limit: usize,
    budget: Duration,
    cancelled: impl Fn() -> bool,
    on_send: &mut dyn FnMut(),
) -> Result<HttpResponse, (PortError, bool)> {
    proxy::curl(
        route,
        &request.method,
        &request.url,
        &request.headers,
        &request.body,
        limit,
        budget,
        cancelled,
        on_send,
    )
    .map(|reply| HttpResponse {
        status: reply.status,
        headers: reply.headers,
        body: reply.body,
    })
    .map_err(|error| {
        use crate::ports::TransportError;
        let mapped = match error {
            CurlError::Connect => PortError::Transport(TransportError::Refused),
            CurlError::ProxyResponse(_) => PortError::Transport(TransportError::Protocol),
            CurlError::Certificate => PortError::Transport(TransportError::Certificate),
            CurlError::ConnectTimeout | CurlError::Timeout => PortError::Timeout,
            CurlError::Cancelled => PortError::Cancelled,
            CurlError::TooLarge => PortError::Io("response too large".into()),
            CurlError::Protocol => PortError::Transport(TransportError::Protocol),
            CurlError::Other => PortError::Io("proxy request failed".into()),
        };
        (mapped, error.can_fallback())
    })
}

fn tunnel_error((error, fallback): (std::io::Error, bool)) -> (PortError, bool) {
    use crate::ports::TransportError;
    let error = match error.kind() {
        std::io::ErrorKind::NotConnected => PortError::Transport(TransportError::Refused),
        std::io::ErrorKind::TimedOut => PortError::Timeout,
        std::io::ErrorKind::Interrupted => PortError::Cancelled,
        _ => PortError::Io("proxy connection failed".into()),
    };
    (error, fallback)
}

trait WinHttpApi {
    fn open(&self, agent: *const u16, route: &Route) -> *mut c_void;
    fn route(&self, host: &str) -> Route {
        proxy::detect("https", host, 443)
    }
    fn connection_error(&self) -> bool {
        false
    }
    fn connect(&self, session: *mut c_void, server: *const u16, port: u16) -> *mut c_void;
    fn open_request(
        &self,
        connect: *mut c_void,
        verb: *const u16,
        object: *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn set_option(&self, handle: *mut c_void, option: u32, buffer: *mut c_void, length: u32)
        -> i32;
    fn set_timeouts(
        &self,
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn send_request(
        &self,
        request: *mut c_void,
        headers: *const u16,
        headers_length: u32,
        optional: *mut c_void,
        optional_length: u32,
        total_length: u32,
        context: usize,
    ) -> i32;
    fn receive_response(&self, request: *mut c_void, reserved: *mut c_void) -> i32;
    fn query_headers(
        &self,
        request: *mut c_void,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        length: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn read_data(
        &self,
        request: *mut c_void,
        buffer: *mut c_void,
        bytes_to_read: u32,
        bytes_read: *mut u32,
    ) -> i32;
}

struct RealWinHttp;

impl WinHttpApi for RealWinHttp {
    fn open(&self, agent: *const u16, route: &Route) -> *mut c_void {
        unsafe { proxy::open_winhttp(agent, route, 0) }
    }

    fn connection_error(&self) -> bool {
        proxy::connect_failed(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32)
    }

    fn connect(&self, session: *mut c_void, server: *const u16, port: u16) -> *mut c_void {
        // SAFETY: session is live and server is NUL-terminated.
        unsafe { WinHttpConnect(session, server, port, 0) }
    }

    fn open_request(
        &self,
        connect: *mut c_void,
        verb: *const u16,
        object: *const u16,
        flags: u32,
    ) -> *mut c_void {
        // SAFETY: connect handle is live and verb/object are NUL-terminated.
        unsafe { WinHttpOpenRequest(connect, verb, object, null(), null(), null(), flags) }
    }

    fn set_option(
        &self,
        handle: *mut c_void,
        option: u32,
        buffer: *mut c_void,
        length: u32,
    ) -> i32 {
        // SAFETY: handle is live and buffer is valid for length bytes.
        unsafe { WinHttpSetOption(handle, option, buffer, length) }
    }

    fn set_timeouts(
        &self,
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32 {
        // SAFETY: handle is live and timeout values are plain integers.
        unsafe { WinHttpSetTimeouts(handle, resolve, connect, send, receive) }
    }

    fn send_request(
        &self,
        request: *mut c_void,
        headers: *const u16,
        headers_length: u32,
        optional: *mut c_void,
        optional_length: u32,
        total_length: u32,
        context: usize,
    ) -> i32 {
        // SAFETY: all handles and buffers are live for the call.
        unsafe {
            WinHttpSendRequest(
                request,
                headers,
                headers_length,
                optional,
                optional_length,
                total_length,
                context,
            )
        }
    }

    fn receive_response(&self, request: *mut c_void, reserved: *mut c_void) -> i32 {
        // SAFETY: request handle is live and reserved is caller-provided.
        unsafe { WinHttpReceiveResponse(request, reserved) }
    }

    fn query_headers(
        &self,
        request: *mut c_void,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        length: *mut u32,
        index: *mut u32,
    ) -> i32 {
        // SAFETY: request handle is live and buffer/length are valid for the query.
        unsafe { WinHttpQueryHeaders(request, info_level, name, buffer, length, index) }
    }

    fn read_data(
        &self,
        request: *mut c_void,
        buffer: *mut c_void,
        bytes_to_read: u32,
        bytes_read: *mut u32,
    ) -> i32 {
        // SAFETY: request handle is live and buffer is writable for bytes_to_read.
        unsafe { WinHttpReadData(request, buffer, bytes_to_read, bytes_read) }
    }
}

fn apply_remaining_timeouts<A: WinHttpApi + ?Sized>(
    api: &A,
    handle: *mut c_void,
    deadline: Instant,
) -> Result<(), PortError> {
    let remaining = remaining_timeout_ms(deadline)?;
    let ok = api.set_timeouts(handle, remaining, remaining, remaining, remaining);
    if ok == 0 {
        return Err(failure("winhttp timeout setup failed", deadline));
    }
    Ok(())
}

fn query_u32_option(handle: *mut c_void, option: u32) -> Result<u32, PortError> {
    let mut value = 0u32;
    let mut length = u32::try_from(std::mem::size_of::<u32>()).unwrap_or(u32::MAX);
    // SAFETY: handle is live and value/length are valid storage for a u32.
    let ok =
        unsafe { WinHttpQueryOption(handle, option, (&mut value as *mut u32).cast(), &mut length) };
    if ok == 0 {
        return Err(PortError::Io("winhttp query option failed".to_owned()));
    }
    Ok(value)
}

struct ProbeWinHttp {
    real: RealWinHttp,
    request_handle: std::sync::Mutex<Option<usize>>,
    phase_targets: std::sync::Mutex<Vec<usize>>,
    receive_timeout: std::sync::Mutex<u32>,
    body_sent: std::sync::Mutex<bool>,
}

impl ProbeWinHttp {
    fn new() -> Self {
        Self {
            real: RealWinHttp,
            request_handle: std::sync::Mutex::new(None),
            phase_targets: std::sync::Mutex::new(Vec::new()),
            receive_timeout: std::sync::Mutex::new(45_000),
            body_sent: std::sync::Mutex::new(false),
        }
    }
}

impl WinHttpApi for ProbeWinHttp {
    fn open(&self, agent: *const u16, route: &Route) -> *mut c_void {
        self.real.open(agent, route)
    }

    fn route(&self, _: &str) -> Route {
        Route::bypass()
    }

    fn connect(&self, session: *mut c_void, server: *const u16, port: u16) -> *mut c_void {
        self.real.connect(session, server, port)
    }

    fn open_request(
        &self,
        connect: *mut c_void,
        verb: *const u16,
        object: *const u16,
        flags: u32,
    ) -> *mut c_void {
        let handle = self.real.open_request(connect, verb, object, flags);
        if !handle.is_null() {
            *self.request_handle.lock().unwrap() = Some(handle as usize);
        }
        handle
    }

    fn set_option(
        &self,
        handle: *mut c_void,
        option: u32,
        buffer: *mut c_void,
        length: u32,
    ) -> i32 {
        self.real.set_option(handle, option, buffer, length)
    }

    fn set_timeouts(
        &self,
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32 {
        let result = self
            .real
            .set_timeouts(handle, resolve, connect, send, receive);
        if self.request_handle.lock().unwrap().is_some() {
            self.phase_targets.lock().unwrap().push(handle as usize);
            if let Ok(value) = query_u32_option(handle, WINHTTP_OPTION_RECEIVE_TIMEOUT) {
                *self.receive_timeout.lock().unwrap() = value;
            }
        }
        result
    }

    fn send_request(
        &self,
        _request: *mut c_void,
        _headers: *const u16,
        _headers_length: u32,
        _optional: *mut c_void,
        _optional_length: u32,
        _total_length: u32,
        _context: usize,
    ) -> i32 {
        1
    }

    fn receive_response(&self, _request: *mut c_void, _reserved: *mut c_void) -> i32 {
        1
    }

    fn query_headers(
        &self,
        _request: *mut c_void,
        info_level: u32,
        _name: *const u16,
        buffer: *mut c_void,
        length: *mut u32,
        _index: *mut u32,
    ) -> i32 {
        if length.is_null() {
            return 0;
        }
        if info_level == WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER {
            if buffer.is_null() {
                return 0;
            }
            // SAFETY: buffer is caller-provided storage for the status u32.
            unsafe {
                *buffer.cast::<u32>() = 200;
                *length = 4;
            }
            return 1;
        }
        if info_level == WINHTTP_QUERY_RAW_HEADERS_CRLF {
            let text: Vec<u16> = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n"
                .encode_utf16()
                .collect();
            let needed = u32::try_from(text.len() * 2).unwrap_or(u32::MAX);
            if buffer.is_null() {
                // SAFETY: length is non-null (checked above).
                unsafe {
                    *length = needed;
                }
                return 1;
            }
            // SAFETY: length is non-null and buffer is writable for *length bytes.
            let capacity = unsafe { *length as usize / 2 };
            if capacity < text.len() {
                // SAFETY: length is non-null.
                unsafe {
                    *length = needed;
                }
                return 0;
            }
            // SAFETY: buffer has capacity for text.len() u16 values.
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), buffer.cast::<u16>(), text.len());
                *length = needed;
            }
            return 1;
        }
        0
    }

    fn read_data(
        &self,
        _request: *mut c_void,
        buffer: *mut c_void,
        bytes_to_read: u32,
        bytes_read: *mut u32,
    ) -> i32 {
        if bytes_read.is_null() {
            return 0;
        }
        let mut sent = self.body_sent.lock().unwrap();
        if *sent {
            // SAFETY: bytes_read is non-null.
            unsafe {
                *bytes_read = 0;
            }
            return 1;
        }
        if buffer.is_null() {
            return 0;
        }
        let body = b"ok";
        let take = body.len().min(bytes_to_read as usize);
        // SAFETY: buffer is writable for bytes_to_read bytes and bytes_read is non-null.
        unsafe {
            std::ptr::copy_nonoverlapping(body.as_ptr(), buffer.cast::<u8>(), take);
            *bytes_read = u32::try_from(take).unwrap_or(0);
        }
        *sent = true;
        1
    }
}

pub fn probe_request_phase_timeouts(
    timeout_ms: u64,
) -> Result<(usize, Vec<usize>, u32), PortError> {
    let request = HttpRequest {
        method: "GET".to_owned(),
        url: "https://chatgpt.com/backend-api/wham/usage".to_owned(),
        headers: Vec::new(),
        body: Vec::new(),
    };
    let probe = ProbeWinHttp::new();
    let response = send_with(&request, timeout_ms, &probe, None)?;
    if response.status != 200 {
        return Err(PortError::Io("winhttp probe failed".to_owned()));
    }
    let request_handle = probe
        .request_handle
        .lock()
        .unwrap()
        .ok_or_else(|| PortError::Io("winhttp probe missing request".to_owned()))?;
    let targets = probe.phase_targets.lock().unwrap().clone();
    let receive = *probe.receive_timeout.lock().unwrap();
    Ok((request_handle, targets, receive))
}

pub fn send(request: &HttpRequest, timeout_ms: u64) -> Result<HttpResponse, PortError> {
    send_with(request, timeout_ms, &RealWinHttp, None)
}

pub fn send_release(
    request: &HttpRequest,
    limit: usize,
    cancel: &AtomicBool,
    progress: Option<crate::updater::DownloadProgress<'_>>,
) -> Result<HttpResponse, PortError> {
    send_with(
        request,
        180_000,
        &RealWinHttp,
        Some((limit, cancel, progress)),
    )
}

pub(super) fn plan(provider: &str, key: &str) -> Result<HttpResponse, PortError> {
    let host = match provider {
        "zai" => "api.z.ai",
        "bigmodel" => "open.bigmodel.cn",
        _ => return Err(invalid_request()),
    };
    if key.is_empty() || key.len() > 8192 || !key.bytes().all(|v| v.is_ascii_graphic()) {
        return Err(invalid_request());
    }
    let req = HttpRequest {
        method: "GET".into(),
        url: format!("https://{host}/api/monitor/usage/quota/limit"),
        headers: vec![("Authorization".into(), key.into())],
        body: vec![],
    };
    send_to(&req, 8000, &RealWinHttp, None, true)
}
pub(super) fn wallet(token: &str) -> Result<HttpResponse, PortError> {
    let request = HttpRequest {
        method: "GET".into(),
        url: "https://platform.deepseek.com/api/v0/users/get_user_summary".into(),
        headers: vec![("x-dsh-auth-token".into(), token.into())],
        body: vec![],
    };
    send_to(&request, 8000, &RealWinHttp, None, true)
}
fn send_with<A: WinHttpApi + ?Sized>(
    request: &HttpRequest,
    timeout_ms: u64,
    api: &A,
    release: Option<(
        usize,
        &AtomicBool,
        Option<crate::updater::DownloadProgress<'_>>,
    )>,
) -> Result<HttpResponse, PortError> {
    send_to(request, timeout_ms, api, release, false)
}
fn request_headers(request: &HttpRequest) -> Result<Vec<u16>, PortError> {
    let mut header_text = String::new();
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        if name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n']) {
            return Err(invalid_request());
        }
        header_text.push_str(name);
        header_text.push_str(": ");
        header_text.push_str(value);
        header_text.push_str("\r\n");
    }
    Ok(if header_text.is_empty() {
        Vec::new()
    } else {
        wide(&header_text)
    })
}

fn response_headers<A: WinHttpApi + ?Sized>(
    api: &A,
    handle: *mut c_void,
) -> Result<(u32, Vec<(String, String)>), PortError> {
    let mut status = 0u32;
    let mut status_length = 4u32;
    let status_ok = api.query_headers(
        handle,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        null(),
        (&mut status as *mut u32).cast(),
        &mut status_length,
        null_mut(),
    );
    if status_ok == 0 {
        return Err(PortError::Io("winhttp status failed".to_owned()));
    }
    let mut header_bytes = 0u32;
    api.query_headers(
        handle,
        WINHTTP_QUERY_RAW_HEADERS_CRLF,
        null(),
        null_mut(),
        &mut header_bytes,
        null_mut(),
    );
    let mut headers = Vec::new();
    if header_bytes > 0 {
        let mut buffer = vec![0u16; (header_bytes as usize).div_ceil(2) + 1];
        let mut length = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
        let ok = api.query_headers(
            handle,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            null_mut(),
        );
        if ok != 0 {
            let decoded = String::from_utf16_lossy(&buffer);
            for line in decoded.split("\r\n") {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Some((name, value)) = line.split_once(':') {
                    headers.push((name.trim().to_owned(), value.trim().to_owned()));
                }
            }
        }
    }
    Ok((status, headers))
}

fn send_to<A: WinHttpApi + ?Sized>(
    request: &HttpRequest,
    timeout_ms: u64,
    api: &A,
    release: Option<(
        usize,
        &AtomicBool,
        Option<crate::updater::DownloadProgress<'_>>,
    )>,
    wallet: bool,
) -> Result<HttpResponse, PortError> {
    if !matches!(request.method.as_str(), "GET" | "POST") {
        return Err(invalid_request());
    }
    if request
        .url
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\' || ch == '#')
    {
        return Err(invalid_request());
    }
    let (host, rest) = if wallet {
        match request.url.as_str() {
            "https://platform.deepseek.com/api/v0/users/get_user_summary" => {
                ("platform.deepseek.com", "/api/v0/users/get_user_summary")
            }
            "https://api.z.ai/api/monitor/usage/quota/limit" => {
                ("api.z.ai", "/api/monitor/usage/quota/limit")
            }
            "https://open.bigmodel.cn/api/monitor/usage/quota/limit" => {
                ("open.bigmodel.cn", "/api/monitor/usage/quota/limit")
            }
            _ => return Err(invalid_request()),
        }
    } else if release.is_some() {
        let rest = request
            .url
            .strip_prefix("https://")
            .ok_or_else(invalid_request)?;
        let slash = rest.find('/').ok_or_else(invalid_request)?;
        (&rest[..slash], &rest[slash..])
    } else if request.method == "POST" && request.url == super::OAUTH_REFRESH_URL {
        ("auth.openai.com", "/oauth/token")
    } else {
        let rest = request
            .url
            .strip_prefix("https://chatgpt.com")
            .ok_or_else(invalid_request)?;
        if !rest.starts_with("/backend-api/") {
            return Err(invalid_request());
        }
        ("chatgpt.com", rest)
    };
    if timeout_ms == 0 {
        return Err(PortError::Timeout);
    }
    let route = api.route(host);
    proxy::send(route, Duration::from_millis(timeout_ms), |route, budget| {
        if route.curl_proxy().is_some() {
            let limit = if wallet {
                65536
            } else {
                release.map_or(MAX_RESPONSE_BYTES, |(limit, _, _)| limit)
            };
            let response = curl_request(
                route,
                request,
                limit,
                budget,
                || release.is_some_and(|(_, cancel, _)| cancel.load(Ordering::Acquire)),
                &mut || {},
            )?;
            if let Some(progress) = release
                .and_then(|(_, _, progress)| progress)
                .filter(|_| response.status == 200)
            {
                progress(response.body.len(), Some(response.body.len()));
            }
            return Ok(response);
        }
        let started = Instant::now();
        let tunnel = proxy::ConnectTunnel::prepare_cancellable(route, host, 443, budget, || {
            release.is_some_and(|(_, cancel, _)| cancel.load(Ordering::Acquire))
        })
        .map_err(tunnel_error)?;
        let effective = tunnel.as_ref().map_or(route, proxy::ConnectTunnel::route);
        let mut connect_failed = false;
        send_native(
            request,
            host,
            rest,
            started + budget,
            api,
            effective,
            release,
            wallet,
            &mut connect_failed,
        )
        .map_err(|error| (error, route.mode == proxy::Mode::Auto && connect_failed))
    })
}

#[allow(clippy::too_many_arguments)]
fn send_native<A: WinHttpApi + ?Sized>(
    request: &HttpRequest,
    host: &str,
    rest: &str,
    deadline: Instant,
    api: &A,
    route: &Route,
    release: Option<(
        usize,
        &AtomicBool,
        Option<crate::updater::DownloadProgress<'_>>,
    )>,
    wallet: bool,
    connect_failed: &mut bool,
) -> Result<HttpResponse, PortError> {
    let agent = wide(&format!("ChatGPTnx/{}", crate::assets::PRODUCT_VERSION));
    let session_raw = api.open(agent.as_ptr(), route);
    if session_raw.is_null() {
        return Err(PortError::Io("winhttp open failed".to_owned()));
    }
    let session = Handle(session_raw);
    apply_remaining_timeouts(api, session.0, deadline)?;
    let server = wide(host);
    apply_remaining_timeouts(api, session.0, deadline)?;
    let connect_raw = api.connect(session.0, server.as_ptr(), 443);
    if connect_raw.is_null() {
        return Err(failure("winhttp connect failed", deadline));
    }
    let connect = Handle(connect_raw);
    let verb = wide(&request.method);
    let object = wide(rest);
    let request_raw = api.open_request(
        connect.0,
        verb.as_ptr(),
        object.as_ptr(),
        WINHTTP_FLAG_SECURE,
    );
    if request_raw.is_null() {
        return Err(failure("winhttp request failed", deadline));
    }
    let request_handle = Handle(request_raw);
    let redirect_policy: u32 = 0;
    let policy_ok = api.set_option(
        request_handle.0,
        WINHTTP_OPTION_REDIRECT_POLICY,
        (&redirect_policy as *const u32).cast_mut().cast(),
        4,
    );
    if policy_ok == 0 {
        return Err(failure("winhttp redirect policy failed", deadline));
    }
    let disabled: u32 = WINHTTP_DISABLE_REDIRECTS;
    let disable_ok = api.set_option(
        request_handle.0,
        WINHTTP_OPTION_DISABLE_FEATURE,
        (&disabled as *const u32).cast_mut().cast(),
        4,
    );
    if disable_ok == 0 {
        return Err(failure("winhttp disable redirects failed", deadline));
    }
    let headers_wide = request_headers(request)?;
    let headers_ptr = if headers_wide.is_empty() {
        null()
    } else {
        headers_wide.as_ptr()
    };
    let headers_length = if headers_wide.is_empty() { 0 } else { u32::MAX };
    let mut body = request.body.clone();
    let body_length = u32::try_from(body.len())
        .map_err(|_| PortError::Invalid("request body too large".to_owned()))?;
    let body_ptr = if body.is_empty() {
        null_mut()
    } else {
        body.as_mut_ptr().cast()
    };
    apply_remaining_timeouts(api, request_handle.0, deadline)?;
    let sent = api.send_request(
        request_handle.0,
        headers_ptr,
        headers_length,
        body_ptr,
        body_length,
        body_length,
        0,
    );
    if sent == 0 {
        *connect_failed = api.connection_error();
        return Err(failure("winhttp send failed", deadline));
    }
    apply_remaining_timeouts(api, request_handle.0, deadline)?;
    let received = api.receive_response(request_handle.0, null_mut());
    if received == 0 {
        return Err(failure("winhttp receive failed", deadline));
    }
    let (status, headers) = response_headers(api, request_handle.0)?;
    let mut response_body = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let limit = if wallet {
        65536
    } else {
        release.map_or(MAX_RESPONSE_BYTES, |(limit, _, _)| limit)
    };
    let progress = release.and_then(|(_, _, progress)| progress);
    let total = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .filter(|size| *size > 0 && *size <= limit);
    if let Some(progress) = progress.filter(|_| status == 200) {
        progress(0, total);
    }
    while release.is_none() || status == 200 {
        if release.is_some_and(|(_, cancel, _)| cancel.load(Ordering::Acquire)) {
            return Err(PortError::Io("release request cancelled".into()));
        }
        let mut read = 0u32;
        apply_remaining_timeouts(api, request_handle.0, deadline)?;
        let ok = api.read_data(
            request_handle.0,
            chunk.as_mut_ptr().cast(),
            u32::try_from(chunk.len()).unwrap_or(u32::MAX),
            &mut read,
        );
        if ok == 0 {
            return Err(failure("winhttp read failed", deadline));
        }
        if read == 0 {
            break;
        }
        response_body.extend_from_slice(&chunk[..read as usize]);
        if let Some(progress) = progress {
            progress(response_body.len(), total);
        }
        if response_body.len() > limit {
            response_body.truncate(limit + 1);
            break;
        }
    }
    Ok(HttpResponse {
        status: u16::try_from(status).unwrap_or(599),
        headers,
        body: response_body,
    })
}
