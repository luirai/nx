use super::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

/// Deterministic clock for unit tests.
#[derive(Clone)]
pub struct FakeClock {
    unix: Arc<AtomicI64>,
    monotonic: Arc<AtomicU64>,
}

impl FakeClock {
    pub fn new(unix: i64) -> Self {
        Self {
            unix: Arc::new(unix.into()),
            monotonic: Arc::new(0.into()),
        }
    }

    pub fn set(&self, unix: i64) {
        self.unix.store(unix, Relaxed);
    }

    pub fn advance(&self, seconds: i64) {
        self.unix.fetch_add(seconds, Relaxed);
    }

    pub fn set_monotonic(&self, milliseconds: u64) {
        self.monotonic.store(milliseconds, Relaxed);
    }
}

impl Clock for FakeClock {
    fn now_unix(&self) -> i64 {
        self.unix.load(Relaxed)
    }

    fn monotonic_ms(&self) -> u64 {
        self.monotonic.load(Relaxed)
    }

    fn wait_ms(&self, milliseconds: u64) {
        self.monotonic.fetch_add(milliseconds, Relaxed);
    }
}

/// In-memory filesystem for deterministic tests.
#[derive(Clone, Default)]
pub struct FakeFiles {
    files: Rc<RefCell<BTreeMap<String, Vec<u8>>>>,
}

impl FakeFiles {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) {
        self.files.borrow_mut().insert(path.into(), bytes.into());
    }

    pub fn remove(&self, path: &str) -> Option<Vec<u8>> {
        self.files.borrow_mut().remove(path)
    }
}

impl Files for FakeFiles {
    fn exists(&self, path: &str) -> Result<bool, PortError> {
        Ok(self.files.borrow().contains_key(path))
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, PortError> {
        self.files
            .borrow()
            .get(path)
            .cloned()
            .ok_or_else(|| PortError::Io(format!("missing file: {path}")))
    }

    fn list(&self, directory: &str) -> Result<Vec<String>, PortError> {
        let prefix = if directory.ends_with('/') {
            directory.to_owned()
        } else {
            format!("{directory}/")
        };
        let mut names: Vec<String> = self
            .files
            .borrow()
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_owned())
            .filter(|name| !name.is_empty())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }
}

/// Synthetic process state for tests.
#[derive(Clone)]
pub struct FakeProcess {
    clipboard: Rc<RefCell<String>>,
    chatgpt_running: Rc<RefCell<bool>>,
    names: Rc<RefCell<Vec<String>>>,
    current_session: Rc<RefCell<u32>>,
    desktop: Rc<RefCell<Vec<DesktopProcess>>>,
    stop_script: Rc<RefCell<VecDeque<Result<(), PortError>>>>,
    start_script: Rc<RefCell<VecDeque<bool>>>,
    wait_script: Rc<RefCell<VecDeque<Result<bool, PortError>>>>,
    stopped_pids: Rc<RefCell<Vec<u32>>>,
    launched_pids: Rc<RefCell<Vec<u32>>>,
    stop_calls: Rc<RefCell<usize>>,
    start_calls: Rc<RefCell<usize>>,
    wait_timeouts: Rc<RefCell<Vec<u64>>>,
    opened_tasks: Rc<RefCell<Vec<String>>>,
    next_pid: Rc<RefCell<u32>>,
}

impl FakeProcess {
    pub fn new(chatgpt_running: bool) -> Self {
        let process = Self {
            clipboard: Rc::default(),
            chatgpt_running: Rc::new(RefCell::new(chatgpt_running)),
            names: Rc::new(RefCell::new(Vec::new())),
            current_session: Rc::new(RefCell::new(0)),
            desktop: Rc::new(RefCell::new(Vec::new())),
            stop_script: Rc::new(RefCell::new(VecDeque::new())),
            start_script: Rc::new(RefCell::new(VecDeque::new())),
            wait_script: Rc::new(RefCell::new(VecDeque::new())),
            stopped_pids: Rc::new(RefCell::new(Vec::new())),
            launched_pids: Rc::new(RefCell::new(Vec::new())),
            stop_calls: Rc::new(RefCell::new(0)),
            start_calls: Rc::new(RefCell::new(0)),
            wait_timeouts: Rc::new(RefCell::new(Vec::new())),
            opened_tasks: Rc::new(RefCell::new(Vec::new())),
            next_pid: Rc::new(RefCell::new(100)),
        };
        if chatgpt_running {
            process.desktop.borrow_mut().push(DesktopProcess {
                pid: 1,
                session_id: 0,
            });
        }
        process
    }

    pub fn set_chatgpt_running(&self, running: bool) {
        *self.chatgpt_running.borrow_mut() = running;
        let session = *self.current_session.borrow();
        let mut desktop = self.desktop.borrow_mut();
        if running && !desktop.iter().any(|item| item.session_id == session) {
            desktop.push(DesktopProcess {
                pid: *self.next_pid.borrow(),
                session_id: session,
            });
            *self.next_pid.borrow_mut() += 1;
        } else if !running {
            desktop.clear();
        }
    }

    pub fn set_running_names(&self, names: Vec<String>) {
        *self.names.borrow_mut() = names;
    }

    pub fn set_current_session(&self, session_id: u32) {
        *self.current_session.borrow_mut() = session_id;
        *self.chatgpt_running.borrow_mut() = self
            .desktop
            .borrow()
            .iter()
            .any(|item| item.session_id == session_id);
    }

    pub fn set_desktop_processes(&self, processes: &[(u32, u32)]) {
        *self.desktop.borrow_mut() = processes
            .iter()
            .map(|(pid, session_id)| DesktopProcess {
                pid: *pid,
                session_id: *session_id,
            })
            .collect();
        let session = *self.current_session.borrow();
        *self.chatgpt_running.borrow_mut() = self
            .desktop
            .borrow()
            .iter()
            .any(|item| item.session_id == session);
    }

    pub fn push_stop_result(&self, result: Result<(), PortError>) {
        self.stop_script.borrow_mut().push_back(result);
    }

    pub fn push_start_result(&self, result: bool) {
        self.start_script.borrow_mut().push_back(result);
    }

    pub fn push_wait_result(&self, result: bool) {
        self.wait_script.borrow_mut().push_back(Ok(result));
    }

    pub fn push_wait_error(&self, error: PortError) {
        self.wait_script.borrow_mut().push_back(Err(error));
    }

    pub fn stopped_pids(&self) -> Vec<u32> {
        self.stopped_pids.borrow().clone()
    }

    pub fn launched_pids(&self) -> Vec<u32> {
        self.launched_pids.borrow().clone()
    }

    pub fn stop_calls(&self) -> usize {
        *self.stop_calls.borrow()
    }

    pub fn start_calls(&self) -> usize {
        *self.start_calls.borrow()
    }

    pub fn wait_timeouts(&self) -> Vec<u64> {
        self.wait_timeouts.borrow().clone()
    }

    pub fn opened_tasks(&self) -> Vec<String> {
        self.opened_tasks.borrow().clone()
    }
}

impl ProcessPort for FakeProcess {
    fn read_clipboard(&self) -> Result<String, PortError> {
        Ok(self.clipboard.borrow().clone())
    }
    fn copy_text(&self, text: &str) -> Result<(), PortError> {
        *self.clipboard.borrow_mut() = text.to_owned();
        Ok(())
    }
    fn open_repository(&self) -> Result<(), PortError> {
        Ok(())
    }

    fn open_x(&self) -> Result<(), PortError> {
        Ok(())
    }

    fn chatgpt_running(&self) -> Result<bool, PortError> {
        Ok(*self.chatgpt_running.borrow())
    }

    fn running_names(&self) -> Result<Vec<String>, PortError> {
        Ok(self.names.borrow().clone())
    }

    fn current_session_id(&self) -> Result<u32, PortError> {
        Ok(*self.current_session.borrow())
    }

    fn desktop_processes(&self) -> Result<Vec<DesktopProcess>, PortError> {
        let session = *self.current_session.borrow();
        Ok(self
            .desktop
            .borrow()
            .iter()
            .filter(|item| item.session_id == session)
            .cloned()
            .collect())
    }

    fn stop_desktop(&self) -> Result<(), PortError> {
        *self.stop_calls.borrow_mut() += 1;
        if let Some(Err(error)) = self.stop_script.borrow_mut().pop_front() {
            return Err(error);
        }
        let session = *self.current_session.borrow();
        let mut desktop = self.desktop.borrow_mut();
        let mut stopped = self.stopped_pids.borrow_mut();
        let mut remaining = Vec::new();
        for item in desktop.drain(..) {
            if item.session_id == session {
                stopped.push(item.pid);
            } else {
                remaining.push(item);
            }
        }
        *desktop = remaining;
        *self.chatgpt_running.borrow_mut() = desktop.iter().any(|item| item.session_id == session);
        Ok(())
    }

    fn start_desktop(&self) -> Result<(), PortError> {
        *self.start_calls.borrow_mut() += 1;
        if let Some(false) = self.start_script.borrow_mut().pop_front() {
            return Err(PortError::Io("desktop start failed".to_owned()));
        }
        let session = *self.current_session.borrow();
        let pid = *self.next_pid.borrow();
        *self.next_pid.borrow_mut() += 1;
        self.desktop.borrow_mut().push(DesktopProcess {
            pid,
            session_id: session,
        });
        self.launched_pids.borrow_mut().push(pid);
        *self.chatgpt_running.borrow_mut() = true;
        Ok(())
    }

    fn wait_desktop_window(&self, timeout_ms: u64) -> Result<bool, PortError> {
        self.wait_timeouts.borrow_mut().push(timeout_ms);
        if let Some(result) = self.wait_script.borrow_mut().pop_front() {
            return result;
        }
        Ok(!self.desktop_processes()?.is_empty())
    }

    fn open_desktop_task(&self, thread_id: &str) -> Result<bool, PortError> {
        self.opened_tasks.borrow_mut().push(thread_id.to_owned());
        Ok(true)
    }
}

/// Scripted HTTP fake that records requests and serves queued responses.
#[derive(Clone, Default)]
pub struct FakeHttp {
    requests: Rc<RefCell<Vec<HttpRequest>>>,
    responses: Rc<RefCell<VecDeque<Result<HttpResponse, PortError>>>>,
}

impl FakeHttp {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_response(&self, response: HttpResponse) {
        self.responses.borrow_mut().push_back(Ok(response));
    }

    pub fn push_error(&self, error: PortError) {
        self.responses.borrow_mut().push_back(Err(error));
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.borrow().clone()
    }
}

impl HttpPort for FakeHttp {
    fn send_quota(
        &self,
        request: &HttpRequest,
        _timeout_ms: u64,
        cancel: Option<&crate::login::CancelFlag>,
        on_send: &mut dyn FnMut(),
    ) -> Result<HttpResponse, PortError> {
        if cancel.is_some_and(crate::login::CancelFlag::is_cancelled) {
            return Err(PortError::Cancelled);
        }
        on_send();
        self.send(request)
    }

    fn probe_relay(
        &self,
        origin: &str,
        identity: Option<&crate::relay_client::RelayIdentity>,
    ) -> Result<(), &'static str> {
        let response = self
            .send(&HttpRequest {
                method: "GET".into(),
                url: format!(
                    "wss://{}/_relay/host",
                    origin.trim_start_matches("https://")
                ),
                headers: vec![],
                body: vec![],
            })
            .map_err(|_| "检查公网地址、DNS 与端口")?;
        if response.status != 101 {
            return Err("检查 WSS 转发与子协议");
        }
        if identity.is_some() && response.body != b"ready" {
            return Err("中继未确认电脑登记");
        }
        Ok(())
    }
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, PortError> {
        self.requests.borrow_mut().push(request.clone());
        self.responses
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(PortError::Unavailable))
    }
}

/// Deterministic Orca read fake.
#[derive(Clone)]
pub struct FakeOrcaRead {
    resume_details: Rc<RefCell<Json>>,
    cached_agent_usage: Rc<RefCell<Json>>,
}

impl Default for FakeOrcaRead {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeOrcaRead {
    pub fn new() -> Self {
        Self {
            resume_details: Rc::new(RefCell::new(Json::Array(Vec::new()))),
            cached_agent_usage: Rc::new(RefCell::new(empty_agent_usage_report())),
        }
    }

    pub fn set_resume_details(&self, details: Json) {
        *self.resume_details.borrow_mut() = details;
    }

    pub fn set_cached_agent_usage(&self, report: Json) {
        *self.cached_agent_usage.borrow_mut() = report;
    }
}

impl OrcaReadPort for FakeOrcaRead {
    fn resume_details(&self) -> Result<Json, PortError> {
        Ok(self.resume_details.borrow().clone())
    }

    fn cached_agent_usage(&self) -> Result<Json, PortError> {
        Ok(self.cached_agent_usage.borrow().clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCall {
    ResizePanel(String),
    NativeAppearance {
        appearance: String,
        material: String,
    },
    SetPanelFocusGuard {
        add_account_open: bool,
        credentials_expanded: bool,
        revision: i64,
        remote_open: bool,
    },
    Hide(String),
    Quit,
}

/// Recording UI fake.
#[derive(Clone, Default)]
pub struct FakeUi {
    calls: Rc<RefCell<Vec<UiCall>>>,
}

impl FakeUi {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<UiCall> {
        self.calls.borrow().clone()
    }

    pub fn take_calls(&self) -> Vec<UiCall> {
        std::mem::take(&mut *self.calls.borrow_mut())
    }
}

impl UiPort for FakeUi {
    fn resize_panel(&self, view: &str) -> Result<(), PortError> {
        self.calls
            .borrow_mut()
            .push(UiCall::ResizePanel(view.to_owned()));
        Ok(())
    }

    fn native_appearance(&self, appearance: &str, material: &str) -> Result<(), PortError> {
        self.calls.borrow_mut().push(UiCall::NativeAppearance {
            appearance: appearance.to_owned(),
            material: material.to_owned(),
        });
        Ok(())
    }

    fn set_panel_focus_guard(
        &self,
        add_account_open: bool,
        credentials_expanded: bool,
        revision: i64,
        remote_open: bool,
    ) -> Result<(), PortError> {
        self.calls.borrow_mut().push(UiCall::SetPanelFocusGuard {
            add_account_open,
            credentials_expanded,
            revision,
            remote_open,
        });
        Ok(())
    }

    fn hide(&self, reason: &str) -> Result<(), PortError> {
        self.calls
            .borrow_mut()
            .push(UiCall::Hide(reason.to_owned()));
        Ok(())
    }

    fn quit(&self) -> Result<(), PortError> {
        self.calls.borrow_mut().push(UiCall::Quit);
        Ok(())
    }
}
