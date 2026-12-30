use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Instant;

use nx_media::{EncoderHealth, Tier};
use nx_proto::{Frame, Input, Message, Proof};
use nx_vault::json::Json;
use nx_win::WindowEntry;

use crate::remote_input::{Event, Held, InputController, InputGuard};
use crate::remote_media::{RemoteMedia, WindowId};

mod activation;
mod capture;
mod delivery;
mod diagnostics;
mod follow;
mod input;
#[cfg(windows)]
pub(crate) mod panel;
mod phone;
mod quality;
pub(crate) use phone::annex_offered;
#[cfg(windows)]
use phone::annex_packet;
pub use phone::AnnexMode;
use phone::{bind_packet, phone_button, phone_events, phone_packet};
use quality::Fragments;
pub use quality::Viewport;

pub(crate) struct ChannelLease {
    live: Mutex<bool>,
    revoking: AtomicBool,
    taken_over: AtomicBool,
    close_status: OnceLock<Json>,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub(crate) direct_private: std::sync::atomic::AtomicU8,
    route: OnceLock<&'static str>,
    media_slot: Mutex<(u64, Weak<AtomicBool>)>,
}

impl ChannelLease {
    pub(crate) fn new() -> Self {
        Self {
            live: Mutex::new(true),
            revoking: AtomicBool::new(false),
            taken_over: AtomicBool::new(false),
            close_status: OnceLock::new(),
            wake: OnceLock::new(),
            direct_private: Default::default(),
            route: OnceLock::new(),
            media_slot: Mutex::default(),
        }
    }

    pub(crate) fn live(&self) -> bool {
        !self.revoking.load(Ordering::Acquire) && self.live.lock().is_ok_and(|live| *live)
    }

    pub(crate) fn on_ready(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.wake.set(Box::new(wake));
    }

    fn notify(&self) {
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    pub(crate) fn revoke(&self) {
        self.revoking.store(true, Ordering::Release);
        *self.live.lock().unwrap_or_else(|error| error.into_inner()) = false;
        self.notify();
    }

    pub(crate) fn taken_over(&self) -> bool {
        self.taken_over.load(Ordering::Acquire)
    }

    pub(crate) fn mark_stopped(&self) {
        let mut reply = response("revoked");
        BlockReason::Host.publish(&mut reply);
        let _ = self.close_status.set(reply);
    }

    pub(crate) fn close_status(&self) -> Option<&Json> {
        self.close_status.get()
    }

    pub(crate) fn set_route(&self, route: &'static str) {
        let _ = self.route.set(route);
    }

    pub(crate) fn route(&self) -> &'static str {
        self.route.get().copied().unwrap_or("fixture")
    }

    pub(crate) fn while_live<T>(&self, operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let live = self.live.lock().map_err(|_| ErrorKind::PermissionDenied)?;
        if !*live || self.revoking.load(Ordering::Acquire) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        operation()
    }

    fn reserve_media(&self, generation: u64) -> Option<Arc<AtomicBool>> {
        let mut slot = self.media_slot.try_lock().ok()?;
        if slot.0 == generation && slot.1.strong_count() != 0 {
            return None;
        }
        let reservation = Arc::new(AtomicBool::new(false));
        *slot = (generation, Arc::downgrade(&reservation));
        Some(reservation)
    }
}

#[derive(Default)]
struct DeliveryGeneration {
    number: AtomicU64,
    cancellation: AtomicU64,
    submit: Mutex<()>,
}

impl DeliveryGeneration {
    fn lock(&self) -> MutexGuard<'_, ()> {
        self.submit
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn invalidate(&self) {
        let _submit = self.lock();
        self.cancellation.fetch_add(1, Ordering::Release);
        self.number.fetch_add(1, Ordering::Release);
    }

    fn discard_unsubmitted(&self) {
        let _submit = self.lock();
        self.number.fetch_add(1, Ordering::Release);
    }

    fn current(&self) -> u64 {
        self.number.load(Ordering::Acquire)
    }
}

pub trait CapturePipeline {
    fn display_only(&self) -> bool {
        false
    }
    fn capture_failed(&self, error: &io::Error) -> bool {
        error.kind() != ErrorKind::WouldBlock
    }
    fn edit_focus(&self, _proof: Proof) -> Option<(u64, Option<[i64; 2]>)> {
        None
    }

    fn scene_depth(&self) -> u8 {
        0
    }

    fn pointer_overlay(&self) -> bool {
        false
    }

    fn viewport_frame(&mut self, request: ViewportCapture) -> io::Result<Frame> {
        if let Some(mode) = request.annex {
            self.annex(request.proof, request.now, request.idr, request.tier, mode)
        } else {
            phone_packet(self.jpeg(request.proof, request.now, request.tier)?)
        }
    }

    fn jpeg(&mut self, _proof: Proof, _now: u64, _tier: Tier) -> io::Result<(Frame, [i64; 2])> {
        Err(ErrorKind::Unsupported.into())
    }
    fn annex(
        &mut self,
        _proof: Proof,
        _now: u64,
        _idr: bool,
        _tier: Tier,
        _mode: AnnexMode,
    ) -> io::Result<Frame> {
        Err(ErrorKind::Unsupported.into())
    }
    fn frame(&mut self, proof: Proof, now: u64, idr: bool, tier: Tier) -> io::Result<Frame>;
}

pub trait MediaBackend: Send + Sync {
    /// Local AUMID and trusted executable path for tray wake matching only.
    fn tray_identity(&self, _: &str) -> (Option<String>, Option<String>) {
        (None, None)
    }
    fn window_identity(&self, _: WindowId) -> (Option<String>, Option<String>) {
        (None, None)
    }
    fn tray_names(&self) -> Vec<String> {
        Vec::new()
    }
    fn invoke_tray(&self, _: String, _: Box<dyn Fn() -> bool + Send>) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }
    fn tray_batch(
        &self,
        names: Vec<String>,
    ) -> (
        crate::remote_continuity::TrayImages,
        Option<std::sync::mpsc::Receiver<crate::remote_continuity::TrayImages>>,
    ) {
        let icons = self.tray_icons(names);
        // A synchronous provider still needs a pull handle when the final
        // encrypted catalogue cannot fit the inline preview.
        let pending = (!icons.is_empty()).then(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = tx.send(icons.clone());
            rx
        });
        (icons, pending)
    }
    fn tray_icons(&self, _: Vec<String>) -> std::collections::BTreeMap<String, Vec<Vec<u8>>> {
        Default::default()
    }
    fn app_details(&self, windows: &[WindowEntry]) -> Vec<(WindowId, String, Option<Vec<u8>>)> {
        let _ = windows;
        Vec::new()
    }
    fn target_block(&self, _: WindowId) -> Option<&'static str> {
        None
    }
    fn physical_generation(&self) -> u64 {
        0
    }
    fn follow_candidate(&self, hwnd: isize) -> Option<WindowEntry> {
        self.windows()
            .ok()?
            .into_iter()
            .find(|e| !e.id.is_display() && e.id.hwnd == hwnd)
    }
    fn foreground_owner(&self) -> isize {
        0
    }
    fn elevated_foreground(&self) -> bool {
        false
    }
    fn pin_scene(&self, _: Proof) -> bool {
        false
    }
    fn valid_scene(&self, _: WindowId, _: Proof) -> bool {
        true
    }
    fn clear_focus(&self) {}
    fn physical_input(&self) -> bool {
        false
    }
    fn input_block(&self) -> Option<&'static str> {
        self.physical_input().then_some("local_input")
    }
    fn target_visibility(&self, _: WindowId) -> &'static str {
        "ready"
    }
    fn target_focus(&self, _: WindowId) -> Option<bool> {
        None
    }
    fn restore_window(&self, _: WindowId) -> io::Result<&'static str> {
        Err(ErrorKind::PermissionDenied.into())
    }
    fn probe_edit(&self, _proof: Proof, _seq: u64, _point: [u16; 2]) {}

    fn windows(&self) -> io::Result<Vec<WindowEntry>>;
    fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>>;
    fn open_with_pointer(&self, target: WindowId, _: bool) -> io::Result<Box<dyn CapturePipeline>> {
        self.open(target)
    }
    fn cursor_position(&self, _: WindowId, _: Proof) -> Option<(u16, u16)> {
        None
    }
    fn verify_target(&self, _: WindowId) -> io::Result<()> {
        Err(ErrorKind::WouldBlock.into())
    }
}

pub struct ViewportCapture {
    pub proof: Proof,
    pub now: u64,
    pub idr: bool,
    pub tier: Tier,
    pub annex: Option<AnnexMode>,
    pub viewport: Viewport,
    pub previous: Option<u64>,
    pub require_sample: bool,
    pub scrolling: bool,
}

struct Request {
    window: WindowId,
    capture_reset: u64,
    local_pointer: bool,
    proof: Proof,
    now: u64,
    idr: bool,
    phone: bool,
    annex: Option<AnnexMode>,
    tier: Tier,
    media_epoch: u64,
    viewport: Option<Viewport>,
    previous: Option<u64>,
    require_sample: bool,
    scrolling: bool,
    route: &'static str,
    visibility_seq: u64,
}
struct Captured {
    proof: Proof,
    annex: Option<AnnexMode>,
    result: io::Result<Frame>,
    display_only: bool,
    capture_fault: bool,
    capture_reset: u64,
}

fn anonymous_window(window: WindowId) -> u64 {
    use std::hash::BuildHasher;
    static KEY: OnceLock<std::hash::RandomState> = OnceLock::new();
    KEY.get_or_init(Default::default).hash_one(window)
}

pub(crate) fn trace_event(event: std::fmt::Arguments<'_>) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OutputDebugStringW(message: *const u16);
        }
        let line: Vec<u16> = format!("ChatGPTnx remote {event}\n")
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe { OutputDebugStringW(line.as_ptr()) };
    }
    #[cfg(not(windows))]
    let _ = event;
}

fn trace_capture(request: &Request, event: &str, reason: &str) {
    trace_event(format_args!(
        "capture_{event} reason={reason} route={} window={:016x} visSeq={} media_epoch={} captureReset={}",
        request.route, anonymous_window(request.window), request.visibility_seq, request.media_epoch, request.capture_reset
    ));
}

fn trace_binding(active: &Active, event: &str, reason: &str) {
    trace_event(format_args!(
        "{event} reason={reason} window={:016x} media_epoch={} captureReset={}",
        anonymous_window(active.window),
        active.media_epoch,
        active.capture_reset
    ));
}

#[cfg(test)]
static CAPTURE_OPENS: AtomicU64 = AtomicU64::new(0);

struct Worker {
    requests: mpsc::SyncSender<Request>,
    frames: mpsc::Receiver<Captured>,
    cancel: Arc<OnceLock<&'static str>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.cancel.set("worker_retired");
    }
}

impl Worker {
    fn start(backend: Arc<dyn MediaBackend>, gate: Arc<Mutex<()>>) -> io::Result<Self> {
        let (requests, incoming) = mpsc::sync_channel::<Request>(1);
        let (output, frames) = mpsc::sync_channel(1);
        let cancel = Arc::new(OnceLock::new());
        let retired = cancel.clone();
        std::thread::Builder::new()
            .name("nx-window-capture".into())
            .spawn(move || {
                let Ok(_serial) = gate.lock() else { return };
                let mut pipeline = None;
                let mut generation = None;
                let mut retry_at = 0;
                let mut failures = 0u32;
                let mut previous_request = None;
                while let Ok(request) = incoming.recv() {
                    if retired.get().is_some() {
                        break;
                    }
                    let target = (
                        request.proof.session_epoch,
                        request.proof.target_rev,
                        request.local_pointer,
                        request.capture_reset,
                    );
                    if generation != Some(target) {
                        if pipeline.take().is_some() {
                            trace_capture(
                                previous_request.as_ref().unwrap_or(&request),
                                "close",
                                "binding_changed",
                            );
                        }
                        if previous_request
                            .as_ref()
                            .is_none_or(|prior: &Request| prior.window != request.window)
                        {
                            retry_at = 0;
                            failures = 0;
                        }
                        generation = Some(target);
                    }
                    let reopen = pipeline.is_none();
                    let cooling = reopen && request.now < retry_at;
                    let mut result = (|| {
                        if cooling {
                            return Err(ErrorKind::WouldBlock.into());
                        }
                        if reopen {
                            pipeline = Some(
                                backend.open_with_pointer(request.window, request.local_pointer)?,
                            );
                            #[cfg(test)]
                            CAPTURE_OPENS.fetch_add(1, Ordering::Relaxed);
                            trace_capture(
                                &request,
                                "open",
                                if failures == 0 {
                                    "binding"
                                } else {
                                    "capture_retry"
                                },
                            );
                        }
                        let pipeline = pipeline.as_mut().ok_or(ErrorKind::NotConnected)?;
                        // Advertise a local pointer only when this exact capture session
                        // confirmed the system cursor is absent from its pixels.
                        let overlay = request.local_pointer && pipeline.pointer_overlay();
                        if let Some(viewport) = request.viewport {
                            return pipeline
                                .viewport_frame(ViewportCapture {
                                    viewport,
                                    proof: request.proof,
                                    now: request.now,
                                    idr: request.idr || reopen,
                                    tier: request.tier,
                                    annex: request.annex,
                                    previous: request.previous,
                                    require_sample: request.require_sample,
                                    scrolling: request.scrolling,
                                })
                                .and_then(|frame| {
                                    bind_packet(
                                        frame,
                                        request.media_epoch,
                                        true,
                                        overlay,
                                        pipeline.scene_depth(),
                                        pipeline.display_only(),
                                        pipeline.edit_focus(request.proof),
                                    )
                                });
                        }
                        if let Some(mode) = request.annex {
                            return pipeline
                                .annex(
                                    request.proof,
                                    request.now,
                                    request.idr || reopen,
                                    request.tier,
                                    mode,
                                )
                                .and_then(|frame| {
                                    bind_packet(
                                        frame,
                                        request.media_epoch,
                                        false,
                                        overlay,
                                        0,
                                        false,
                                        None,
                                    )
                                });
                        }
                        if request.phone {
                            return pipeline
                                .jpeg(request.proof, request.now, request.tier)
                                .and_then(phone_packet)
                                .and_then(|frame| {
                                    bind_packet(
                                        frame,
                                        request.media_epoch,
                                        false,
                                        overlay,
                                        0,
                                        false,
                                        None,
                                    )
                                });
                        }
                        pipeline.frame(
                            request.proof,
                            request.now,
                            request.idr || reopen,
                            request.tier,
                        )
                    })();
                    let display_only =
                        result.is_ok() && pipeline.as_ref().is_some_and(|p| p.display_only());
                    let mut capture_fault = false;
                    if let Some(error) = result.as_ref().err() {
                        if !cooling
                            && (pipeline.as_ref().is_none_or(|p| p.capture_failed(error))
                                || matches!(
                                    error.kind(),
                                    ErrorKind::Interrupted | ErrorKind::NotFound
                                ))
                        {
                            capture_fault = true;
                            let cause = match error.kind() {
                                ErrorKind::Interrupted => "geometry_changed",
                                ErrorKind::NotFound => "target_gone",
                                ErrorKind::FileTooLarge => "window_too_large",
                                _ => "capture_failed",
                            };
                            if pipeline.take().is_some() {
                                trace_capture(&request, "close", cause);
                            }
                            failures = failures.saturating_add(1);
                            retry_at = request.now.saturating_add(125_000 << failures.min(4));
                        }
                    } else if !display_only {
                        failures = 0;
                    }
                    if display_only {
                        // Transport deadlines concern the new transmission, not
                        // the date of the retained pixels in its phone metadata.
                        result.as_mut().unwrap().sample_qpc_us = request.now;
                    }
                    let captured = Captured {
                        proof: request.proof,
                        annex: request.annex,
                        result,
                        display_only,
                        capture_fault,
                        capture_reset: request.capture_reset,
                    };
                    previous_request = Some(request);
                    if output.send(captured).is_err() {
                        break;
                    }
                }
                if pipeline.take().is_some() {
                    if let Some(request) = previous_request.as_ref() {
                        trace_capture(
                            request,
                            "close",
                            retired.get().copied().unwrap_or("receiver_closed"),
                        );
                    }
                }
            })?;
        Ok(Self {
            requests,
            frames,
            cancel,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockReason {
    Host,
    Target(&'static str),
    Activation(&'static str),
    CleanupPending,
}

impl BlockReason {
    fn code(self) -> &'static str {
        match self {
            Self::Host => "protected",
            Self::Target(code) | Self::Activation(code) => code,
            Self::CleanupPending => "cleanup_pending",
        }
    }
    fn publish(self, reply: &mut Json) {
        reply.set("blockReason", self.code().into());
        reply.set("inputReady", false.into());
        match self {
            Self::Host => {
                reply.set("protectionScope", "host".into());
                reply.set("mediaProtected", true.into());
            }
            Self::Target(_) => {
                reply.set("protectionScope", "target".into());
                if self.code() == "elevated_window" {
                    reply.set("protection", "elevated_window".into());
                }
            }
            Self::CleanupPending | Self::Activation(_) => {}
        }
    }
    fn from_code(code: &'static str) -> Self {
        match code {
            "elevated_window" | "identity_unknown" | "protected" => Self::Target(code),
            "cleanup_pending" => Self::CleanupPending,
            _ => Self::Activation(code),
        }
    }
}

// Clients without scene-v1 treat unknown reasons as terminal.
fn wire_reason_for_client(negotiated_scene: bool, reason: &str) -> &str {
    if !negotiated_scene
        && matches!(
            reason,
            "foreground_busy" | "identity_unknown" | "cleanup_pending"
        )
    {
        "input_retry"
    } else {
        reason
    }
}

fn activation_failure(error: &io::Error) -> &'static str {
    #[cfg(windows)]
    if error
        .get_ref()
        .is_some_and(|cause| cause.is::<nx_win::in_process::input::ElevatedForeground>())
    {
        return "elevated_window";
    }
    match error.kind() {
        ErrorKind::WouldBlock | ErrorKind::ResourceBusy => "foreground_busy",
        ErrorKind::PermissionDenied => "foreground_locked",
        _ => "activate_failed",
    }
}

// An explicit phone gesture may raise this binding once. Only the control
// connection can complete the claim, after a new foreground paint.
struct Activation {
    selection_only: bool,
    #[cfg(windows)]
    raise: Option<nx_win::in_process::input::PendingRaise>,
    receipt: Json,
    deadline: u64,
    phase: ActivationPhase,
    reset_at: Option<u64>,
}

// Foreground identity is only a cancellation fence, never sent or logged.
#[derive(Clone, Copy)]
enum ActivationPhase {
    Restore(isize),
    AwaitFocus(isize),
    AwaitPaint,
}

impl Activation {
    fn awaiting_focus(&self) -> bool {
        !matches!(self.phase, ActivationPhase::AwaitPaint)
    }
}

#[derive(Default)]
struct SessionAuthority {
    session_rev: u64,
    negotiated: bool,
    lease_rev: u64,
    target_rev: u64,
    scene_rev: u64,
}
#[derive(Default)]
struct TargetBinding {
    // This baseline is independent of transport queues and their history.
    baseline: Option<Proof>,
    grant: Option<Json>,
    wheel: Option<WheelSample>,
    held_until: Option<u64>,
    primary_down: bool,
}
#[derive(Default)]
struct MediaDelivery {
    stream_rev: u64,
    timeouts: u64,
}
#[derive(Clone, Copy)]
struct WheelSample {
    gesture: u64,
    direction: u64,
    sample: u64,
    total: i64,
    horizontal: bool,
}
impl WheelSample {
    fn read(m: &Json) -> io::Result<Self> {
        Ok(Self {
            gesture: number(m, "gestureId")?,
            direction: number(m, "directionRev")?,
            sample: number(m, "sampleSeq")?,
            total: m.int_at("signedTotal").ok_or(ErrorKind::InvalidData)?,
            horizontal: m.str_at("axis") == Some("horizontal"),
        })
    }
    fn delta(self, last: Option<Self>) -> io::Result<i64> {
        let mut previous = 0;
        if let Some(old) = last {
            if (self.gesture, self.direction, self.sample)
                <= (old.gesture, old.direction, old.sample)
            {
                return Ok(0);
            }
            if self.gesture == old.gesture {
                if self.horizontal != old.horizontal {
                    return Err(ErrorKind::InvalidData.into());
                }
                if self.direction == old.direction {
                    if self.total.signum() != old.total.signum()
                        || self.total.unsigned_abs() < old.total.unsigned_abs()
                    {
                        return Ok(0);
                    }
                    previous = old.total;
                }
            }
        }
        self.total
            .checked_sub(previous)
            .filter(|v| v.unsigned_abs() <= 3840)
            .ok_or(ErrorKind::InvalidData.into())
    }
}

struct Active {
    binding: TargetBinding,
    delivery: MediaDelivery,
    #[cfg(windows)]
    panel_action: Option<panel::Pending>,
    local_pointer: bool,
    window: WindowId,
    title: String,
    proof: Proof,
    ordered: bool,
    paint_window: bool,
    scroll_until: u64,
    scroll_from: u64,
    // Fully written predecessors awaiting ordered paint receipts.
    prior: std::collections::VecDeque<(Proof, u64, u64)>,
    draining: bool,
    sent_at: Option<u64>,
    written: bool,
    next_at: u64,
    tier: Tier,
    phone: bool,
    annex: Option<AnnexMode>,
    delivered: Option<(Proof, u64)>,
    presented: Option<(Proof, u64)>,
    visual_only: VecDeque<Proof>,
    presented_visual_only: bool,
    // Only acknowledged real samples of the current uninterrupted binding.
    recent_paints: VecDeque<u64>,
    last_claim: Option<u64>,
    owner_claim: Option<u64>,
    parked_frame: Option<u64>,
    activation: Option<Activation>,
    last_activation: Option<u64>,
    lease: Option<String>,
    next_lease: u64,
    sequence: u64,
    request: u64,
    gesture: Option<String>,
    media_epoch: u64,
    discarded_through: u64,
    input_paused: Option<&'static str>,
    // A new paint satisfies capture readiness, never user intent.
    local_takeover: bool,
    input_resume_after: Option<u64>,
    blocked_through: u64,
    viewport: Option<Viewport>,
    fragments: Option<Fragments>,
    sending_final: bool,
    deferred_paint: Option<PaintReceipt>,
    target_visibility: &'static str,
    next_status_probe: u64,
    restore_until: Option<u64>,
    // Control heartbeats renew viewing, not capture for a hidden target or lost frame route.
    target_park_until: Option<u64>,
    route_park_until: Option<u64>,
    captured_at: Option<u64>,
    last_recovery: Option<u64>,
    capture_reset: u64,
    operations: VecDeque<Operation>,
    resume: Option<ResumeMedia>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResumeMedia {
    Frame,
    Route,
}

// Both live mutexes are held by input_authorized. Drop publishes its
// intent before waiting for State, so recheck at each side effect.
fn check_input_channels(
    control: &Option<(String, Arc<ChannelLease>)>,
    frames: &Option<Arc<ChannelLease>>,
) -> io::Result<()> {
    if control
        .as_ref()
        .is_none_or(|(_, c)| c.revoking.load(Ordering::Acquire))
        || frames
            .as_ref()
            .is_none_or(|f| f.revoking.load(Ordering::Acquire))
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl Active {
    fn claimable_frame(&self, seq: Option<u64>, now: u64) -> bool {
        !self.presented_visual_only
            && [
                self.presented,
                self.delivered
                    .filter(|_| self.written && self.media_epoch == 0),
            ]
            .into_iter()
            .flatten()
            .any(|(proof, sampled)| {
                    seq.is_none_or(|seq| seq == proof.seq || self.media_epoch != 0 &&
                        (self.recent_paints.contains(&seq)||self.binding.baseline.is_some_and(|base|base.seq==seq)))
                    && proof.seq > self.blocked_through
                    && !self.visual_only.contains(&proof)
                    && self
                        .input_resume_after
                        .is_none_or(|after| sampled >= after)
                    // The transport bounds age at submission. A quiet WGC pool
                    // does not invalidate a verified, acknowledged scene.
                    && (self.media_epoch != 0 || now.saturating_sub(sampled) <= crate::remote_media::MAX_AGE_US)
            })
    }

    fn mark_input_paused(&mut self, reason: &'static str) {
        self.binding = TargetBinding::default();
        self.activation = None;
        self.local_takeover |= self.phone && reason == "local_input";
        self.input_paused = Some(reason);
        self.recent_paints.clear();
        self.blocked_through = self
            .blocked_through
            .max(self.proof.seq.saturating_sub(1))
            .max(self.delivered.map_or(0, |(proof, _)| proof.seq))
            .max(self.presented.map_or(0, |(proof, _)| proof.seq));
        self.input_resume_after = None;
    }

    fn input_frame(&self, message: &Json) -> io::Result<u64> {
        let epoch = self.proof.session_epoch;
        if message.str_at("windowId") != Some(&window_id(self.window))
            || number(message, "epoch")? != epoch
            || number(message, "generation")? != epoch
            || number(message, "protection")? != epoch
            || (self.media_epoch != 0 && number(message, "media_epoch")? != self.media_epoch)
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        number(message, "frameId")
    }

    fn input_receipt(&self) -> Json {
        let epoch = self.proof.session_epoch;
        let mut receipt = Json::object([
            ("windowId", window_id(self.window).into()),
            ("epoch", Json::Int(epoch as i64)),
            ("protection", Json::Int(epoch as i64)),
            ("generation", Json::Int(epoch as i64)),
            ("masked", Json::Bool(false)),
        ]);
        if self.media_epoch != 0 {
            receipt.set("media_epoch", Json::Int(self.media_epoch as i64));
        }
        receipt
    }

    fn grant_input(
        &mut self,
        backend: &dyn MediaBackend,
        mut receipt: Json,
        check: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Json> {
        #[cfg(windows)]
        if let Some([w, h]) = nx_win::in_process::controls::dimensions(self.window) {
            receipt.set("resizeWidth", Json::Int(w.into()));
            receipt.set("resizeHeight", Json::Int(h.into()));
        }
        #[cfg(windows)]
        if let Some(limits) = nx_win::in_process::controls::resize_limits(self.window) {
            for (name, value) in ["minWidth", "minHeight", "maxWidth", "maxHeight"]
                .into_iter()
                .zip(limits)
            {
                receipt.set(name, Json::Int(value.into()));
            }
        }
        backend.clear_focus();
        check()?;
        self.owner_claim = receipt.int_at("claim_id").map(|id| id as u64);
        if let Some((paint, _)) = self.presented {
            receipt.set("presentedFrameId", Json::Int(paint.seq as i64));
            if let Some(base) = self.binding.baseline {
                receipt.set("baseFrame", Json::Int(base.seq as i64));
            }
        }
        receipt.set("capture_reset", Json::Int(self.capture_reset as i64));
        self.last_claim = self.owner_claim;
        self.next_lease += 1;
        self.binding.wheel = None;
        self.local_takeover = false;
        self.input_paused = None;
        let lease = format!("{}-{}", self.proof.session_epoch, self.next_lease);
        receipt.set("leaseId", lease.as_str().into());
        self.lease = Some(lease);
        self.sequence = 0;
        receipt.set("type", "acquired".into());
        receipt.set("state", "CONTROLLING".into());
        receipt.set("inputReady", true.into());
        receipt.set("inputAck", "lease-v1".into());
        self.sample_pointer(backend, &mut receipt);
        self.binding.grant = Some(receipt.clone());
        Ok(receipt)
    }

    fn scrolling(&self, now: u64) -> bool {
        self.lease.is_some() && now < self.scroll_until
    }

    fn note_scroll(&mut self, now: u64, capturing: bool) {
        if self.viewport.is_none() || self.media_epoch == 0 {
            return;
        }
        if !self.scrolling(now) {
            // A pre-scroll PNG may still be encoding or awaiting paint.
            // Wait for that receipt before switching back to video.
            self.scroll_from = self.proof.seq.saturating_add(u64::from(capturing));
            if self.tier != Tier::Low {
                self.next_at = self.next_at.min(now);
            }
        }
        // Each inertia packet extends the same window. At the end of the burst
        // allow a retained capture to refine as soon as the image settles.
        self.scroll_until = now.saturating_add(quality::STILL_DELAY_US);
    }

    fn delivery_depth(&self, now: u64) -> usize {
        if !self.ordered || self.presented.is_none() {
            return 1;
        }
        if self.viewport.is_none() {
            return if self.annex.is_some() { 3 } else { 1 };
        }
        // Older fragmented clients discard an earlier frame in decode as
        // soon as a new one arrives. Only pipeline explicit FIFO clients.
        let oldest = self.prior.front().map(|entry| entry.2).or(self.sent_at);
        if !self.paint_window
            || !self.scrolling(now)
            || self.tier == Tier::Low
            || (self.sent_at.is_some()
                && self
                    .delivered
                    .is_some_and(|(p, _)| p.seq < self.scroll_from))
            || oldest.is_some_and(|at| now.saturating_sub(at) >= 84_000)
        {
            return 1;
        }
        if self.annex.is_some() {
            3
        } else {
            2
        }
    }

    fn capture_blocked(&self, now: u64, submitted: bool) -> bool {
        self.viewport.is_some()
            && (submitted
                || self.fragments.is_some()
                || (self.sent_at.is_some()
                    && (!self.written || self.prior.len() + 1 >= self.delivery_depth(now))))
    }

    fn sample_pointer(&self, backend: &dyn MediaBackend, receipt: &mut Json) {
        if !self.local_pointer || self.gesture.is_some() {
            return;
        }
        let Some(lease) = self.lease.as_deref() else {
            return;
        };
        let Some((proof, _)) = self.presented.or(self
            .delivered
            .filter(|_| self.media_epoch == 0 && self.written))
        else {
            return;
        };
        let Some((x, y)) = backend.cursor_position(self.window, proof) else {
            return;
        };
        let epoch = Json::Int(self.proof.session_epoch as i64);
        receipt.set(
            "cursor",
            Json::object([
                ("protocol", "cursor-v1".into()),
                ("windowId", Json::from(window_id(self.window).as_str())),
                ("epoch", epoch.clone()),
                ("generation", epoch.clone()),
                ("protection", epoch),
                ("leaseId", lease.into()),
                ("seq", Json::Int(self.sequence as i64)),
                ("x", Json::Float(f64::from(x) / 65535.0)),
                ("y", Json::Float(f64::from(y) / 65535.0)),
            ]),
        );
    }
}

struct PaintReceipt {
    ack: u64,
    action: Option<&'static str>,
    received: u64,
}

struct Selection {
    epoch: u64,
    request_id: String,
    target: String,
    reply: Json,
}

#[derive(Clone)]
pub struct MediaChannels {
    state: Arc<Mutex<State>>,
    closing: Arc<AtomicBool>,
    delivery_generation: Arc<DeliveryGeneration>,
    input: Arc<Mutex<InputGuard>>,
    continuity: Arc<crate::remote_continuity::Continuity>,
}

type DesktopAvailability = dyn Fn() -> bool + Send + Sync;

const VISIBILITY_LEASE_US: u64 = 5_000_000;
const VISIBILITY_GRACE_US: u64 = 1_750_000;
const SELECT_RESTORE_GRACE_US: u64 = 750_000;
const OPERATION_TTL_US: u64 = 60_000_000;
const OPERATION_LIMIT: usize = 128;

#[derive(Default)]
struct Viewer {
    park_until: Option<u64>,
    view_only: bool,
    visibility_seq: Option<u64>,
    deadline: Option<u64>,
    paused: bool,
    notice_feed: bool,
    status_enabled: bool,
    status_sent: Option<u64>,
}

struct Operation {
    id: String,
    segment: Option<u64>,
    kind: &'static str,
    expires: u64,
    reply: Json,
}

#[derive(Clone, PartialEq, Eq)]
struct TargetStatus {
    window: Option<WindowId>,
    media_epoch: u64,
    generation: u64,
    reason: &'static str,
    paused: bool,
    view_only: bool,
    input_ready: bool,
    presented: Option<u64>,
}

struct State {
    #[cfg(windows)]
    geometry: Option<Arc<crate::remote_geometry::wire::Wire>>,
    ratios: bool,
    remote_ended: bool,
    authority: SessionAuthority,
    #[cfg(windows)]
    panel: Option<Arc<panel::Map>>,
    media: RemoteMedia,
    backend: Arc<dyn MediaBackend>,
    worker: Option<Worker>,
    worker_gate: Arc<Mutex<()>>,
    stalled_gate: std::sync::Weak<Mutex<()>>,
    waiting: bool,
    capture_started: Option<u64>,
    control: Option<(String, Arc<ChannelLease>)>,
    frames: Option<Arc<ChannelLease>>,
    active: Option<Active>,
    selection: Option<Selection>,
    follow: follow::Follow,
    target_gone: Option<u64>,
    selected_window: Option<(String, WindowEntry)>,
    clock: Instant,
    #[cfg(test)]
    test_now: Option<u64>,
    health: EncoderHealth<()>,
    pause: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    desktop_available: Arc<DesktopAvailability>,
    native_clock: bool,
    #[cfg(windows)]
    physical: Option<nx_win::in_process::input::physical::Observer>,
    viewer: Viewer,
    host_instance: String,
    notice_hub: crate::remote_notices::SharedHub,
    status: Option<TargetStatus>,
    status_authority: (Option<String>, Option<&'static str>),
    status_seq: u64,
    cleanup_retry_at: u64,
    diagnostics: diagnostics::Ring,
    delivery_generation: Arc<DeliveryGeneration>,
}

impl State {
    fn trace(&self, event: &str, reason: &str) {
        let route = self
            .frames
            .as_ref()
            .or_else(|| self.control.as_ref().map(|(_, lease)| lease))
            .map_or("none", |lease| lease.route());
        let active = self.active.as_ref();
        trace_event(format_args!(
            "{event} reason={reason} route={route} window={:016x} visSeq={} media_epoch={} captureReset={}",
            active.map_or(0, |active| anonymous_window(active.window)),
            self.viewer.visibility_seq.unwrap_or_default(),
            active.map_or(0, |active| active.media_epoch),
            active.map_or(0, |active| active.capture_reset),
        ));
    }

    #[cfg(windows)]
    fn geometry_binding(&self) -> crate::remote_geometry::Connection {
        crate::remote_geometry::Connection {
            session: 0,
            generation: self.authority.session_rev,
        }
    }
    #[cfg(windows)]
    fn disconnect_geometry(&self) {
        if let Some(wire) = &self.geometry {
            wire.disconnect(self.geometry_binding())
        }
    }

    fn revoke_channels(&mut self) {
        #[cfg(windows)]
        self.disconnect_geometry();
        if let Some((_, lease)) = self.control.take() {
            lease.revoke();
        }
        if let Some(lease) = self.frames.take() {
            lease.revoke();
        }
    }

    fn paused(&self) -> bool {
        self.closing.load(Ordering::Acquire) || self.pause.load(Ordering::Acquire)
    }

    fn stop(&mut self) {
        self.delivery_generation.invalidate();
        self.follow.stop(self.active.as_ref(), self.target_gone);
        self.revoke_input("disconnected");
        self.release_capture("binding_retired");
        self.active = None;
        self.media.retire();
    }

    fn release_capture(&mut self, reason: &'static str) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.cancel.set(reason);
            self.trace("capture_retire", reason);
        }
        self.waiting = false;
        self.capture_started = None;
    }

    fn rebind(
        &mut self,
        target: WindowEntry,
        proof: Proof,
        now: u64,
        phone: bool,
        annex: Option<AnnexMode>,
        ordered: bool,
        media_epoch: u64,
    ) {
        let WindowEntry { id: window, title } = target;
        let viewport = self.active.as_ref().and_then(|active| active.viewport);
        let paint_window = self
            .active
            .as_ref()
            .is_some_and(|active| active.paint_window);
        let local_pointer = self
            .active
            .as_ref()
            .is_some_and(|active| active.local_pointer);

        let title: String = title.chars().take(96).collect();
        self.follow.rebind(window);
        self.target_gone = None;
        self.selected_window = self.control.as_ref().map(|(owner, _)| {
            (
                owner.clone(),
                WindowEntry {
                    id: window,
                    title: title.clone(),
                },
            )
        });
        self.health.reset(&());
        self.delivery_generation.invalidate();
        self.backend.clear_focus();
        self.authority.target_rev += 1;
        self.authority.scene_rev += 1;
        self.active = Some(Active {
            binding: Default::default(),
            delivery: Default::default(),
            #[cfg(windows)]
            panel_action: None,
            local_pointer,
            window,
            title,
            proof,
            ordered,
            paint_window,
            scroll_until: 0,
            scroll_from: 0,
            phone,
            annex,
            media_epoch,
            prior: Default::default(),
            draining: false,
            sent_at: None,
            written: false,
            next_at: now,
            tier: Tier::Medium,
            delivered: None,
            presented: None,
            visual_only: VecDeque::new(),
            presented_visual_only: false,
            recent_paints: VecDeque::new(),
            last_claim: None,
            owner_claim: None,
            parked_frame: None,
            activation: None,
            last_activation: None,
            lease: None,
            next_lease: 0,
            sequence: 0,
            request: 0,
            gesture: None,
            discarded_through: 0,
            input_paused: None,
            local_takeover: false,
            input_resume_after: None,
            blocked_through: 0,
            viewport,
            fragments: None,
            sending_final: false,
            deferred_paint: None,
            target_visibility: "ready",
            next_status_probe: now,
            restore_until: None,
            target_park_until: None,
            route_park_until: None,
            captured_at: None,
            last_recovery: None,
            capture_reset: 0,
            operations: VecDeque::new(),
            resume: None,
        });
    }

    fn selection_reply(&self, mut reply: Json) -> Json {
        if reply.get("error").is_some() {
            let binding = self
                .active
                .as_ref()
                .filter(|active| active.media_epoch != 0)
                .map(|active| {
                    Json::object([
                        ("windowId", window_id(active.window).into()),
                        ("title", active.title.as_str().into()),
                        ("media_epoch", Json::Int(active.media_epoch as i64)),
                        ("epoch", Json::Int(active.proof.session_epoch as i64)),
                    ])
                })
                .unwrap_or(Json::Null);
            reply.set("binding", binding);
        }
        reply
    }

    fn now(&self) -> u64 {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        if self.native_clock {
            #[cfg(windows)]
            return nx_win::monotonic_qpc_us();
        }
        self.clock.elapsed().as_micros() as u64
    }

    fn permitted(&self) -> bool {
        !self.remote_ended
            && !self.paused()
            && (self.desktop_available)()
            && self.control.as_ref().is_some_and(|(_, lease)| lease.live())
            && self.frames.as_ref().is_some_and(|lease| lease.live())
    }

    fn control_live(&self, lease: &Arc<ChannelLease>) -> bool {
        lease.live()
            && !self.paused()
            && (self.desktop_available)()
            && self
                .control
                .as_ref()
                .is_some_and(|(_, current)| Arc::ptr_eq(current, lease))
    }

    fn input_authorized<T>(
        &mut self,
        owner: &Arc<ChannelLease>,
        execute: impl FnOnce(&mut Self, u64) -> io::Result<T>,
    ) -> io::Result<T> {
        let denied = ErrorKind::PermissionDenied;
        let (_, control) = self.control.as_ref().ok_or(denied)?;
        if self.remote_ended || !Arc::ptr_eq(control, owner) {
            return Err(denied.into());
        }
        let control = control.clone();
        self.check_deadline(self.now())?;
        let frames = self.frames.clone();
        let result = control.while_live(|| {
            if self.paused() || !(self.desktop_available)() {
                return Err(denied.into());
            }
            frames.as_ref().ok_or(denied)?.while_live(|| {
                check_input_channels(&self.control, &self.frames)?;
                execute(self, self.now())
            })
        });
        if !control.live() || !self.media.active() {
            self.stop();
            if let Some(frames) = frames {
                frames.revoke()
            }
        } else if frames.is_some_and(|f| !f.live()) {
            self.end_frames(self.now());
        }
        result
    }

    #[cfg(windows)]
    fn geometry_changed(&mut self, receipt: &mut Json, now: u64) {
        // Keep the old lease ID for matching the receipt, but never let it
        // authorize another action before a fresh paint and grant.
        receipt.set("leaseRevoked", true.into());
        self.authority.scene_rev += 1;
        let active = self.active.as_mut().unwrap();
        active.capture_reset = active.capture_reset.saturating_add(1);
        active.recent_paints.clear();
        self.suspend_media("capture_wait", now);
    }

    fn suspend_media(&mut self, reason: &'static str, now: u64) {
        self.revoke_input(reason);
        self.backend.clear_focus();
        let visibility = reason == "media_paused";
        // A partially submitted record must complete on its original carrier
        // to preserve WebSocket framing. No unsubmitted record can start.
        self.drop_pending_media(now, visibility);
        self.media.recover_view();
        self.health.reset(&());
        if let Some(active) = &mut self.active {
            if visibility {
                let needs_route =
                    self.frames.is_none() || active.resume == Some(ResumeMedia::Route);
                active.resume = Some(if needs_route {
                    ResumeMedia::Route
                } else {
                    ResumeMedia::Frame
                });
            }
            active.parked_frame = active
                .presented
                .filter(|_| matches!(reason, "minimized" | "hidden" | "occluded"))
                .map(|(proof, _)| proof.seq);
            active.presented = None;
            active.captured_at = None;
            // Fence an in-flight result even before the capture worker wakes.
            active.proof.seq += 1;
            active.discarded_through = active.proof.seq - 1;
            active.next_at = now;
        }
    }

    fn viewer_visibility(&mut self, seq: u64, paused: bool, now: u64) {
        if self.viewer.visibility_seq.is_some_and(|last| seq <= last) {
            return;
        }
        self.retire_parked_capture(now);
        self.viewer.visibility_seq = Some(seq);
        self.viewer.deadline =
            (!paused && !self.authority.negotiated).then_some(now + VISIBILITY_LEASE_US);
        self.set_viewer_paused(paused, now);
    }

    fn set_viewer_paused(&mut self, paused: bool, now: u64) {
        if self.viewer.paused == paused {
            return;
        }
        self.viewer.paused = paused;
        self.viewer.park_until = paused.then_some(now + VISIBILITY_GRACE_US);
        self.trace("visibility", if paused { "paused" } else { "visible" });
        self.suspend_media("media_paused", now);
    }

    fn end_frames(&mut self, now: u64) {
        if let Some(lease) = self.frames.take() {
            lease.revoke();
        }
        if !self.paused()
            && (self.desktop_available)()
            && self.control.as_ref().is_some_and(|(_, lease)| lease.live())
            && self
                .active
                .as_ref()
                .is_some_and(|active| active.resume.is_some() || active.media_epoch != 0)
        {
            if self.authority.negotiated
                && self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.claimable_frame(None, now))
            {
                self.revoke_input("media_paused");
                self.drop_pending_media(now, false);
                let active = self.active.as_mut().unwrap();
                active.resume = Some(ResumeMedia::Route);
                active.proof.seq += 1;
                active.discarded_through = active.proof.seq - 1;
                return;
            }
            self.suspend_media("media_paused", now);
            let active = self.active.as_mut().unwrap();
            active
                .route_park_until
                .get_or_insert(now + VISIBILITY_GRACE_US);
        } else {
            self.stop();
        }
    }

    fn retire_parked_capture(&mut self, now: u64) {
        if self.viewer.park_until.is_some_and(|at| now >= at) {
            self.viewer.park_until = None;
            self.release_capture("viewer_pause_expired");
        }
        let Some(active) = &mut self.active else {
            return;
        };
        if active.route_park_until.is_some_and(|at| now >= at) {
            active.route_park_until = None;
            self.release_capture("frame_route_expired");
        } else if active.target_park_until.is_some_and(|at| now >= at) {
            active.target_park_until = None;
            self.release_capture("target_hidden_expired");
        }
    }

    fn refresh_target(&mut self, now: u64) {
        if self.viewer.deadline.is_some_and(|at| now >= at) && !self.viewer.paused {
            self.set_viewer_paused(true, now);
        }
        self.retire_parked_capture(now);
        if self.authority.negotiated
            && self.active.as_ref().is_some_and(|a| {
                a.gesture.is_some() && a.binding.held_until.is_some_and(|deadline| now >= deadline)
            })
        {
            self.revoke_input("stale_frame");
        }
        let Some(active) = &mut self.active else {
            return;
        };
        let probe_due = now >= active.next_status_probe;
        if probe_due {
            active.next_status_probe = now.saturating_add(150_000);
            self.probe_visibility(now);
        }
        self.refresh_input(now, probe_due);
    }

    fn probe_visibility(&mut self, now: u64) {
        let active = self.active.as_mut().unwrap();
        let mut visibility = self.backend.target_visibility(active.window);
        if matches!(visibility, "minimized" | "hidden")
            && active.restore_until.is_some_and(|until| now < until)
        {
            // SW_RESTORE is posted to the window's thread. Wait for Windows
            // to apply it before exposing a minimized state or starting capture.
            visibility = "capture_wait";
        } else {
            active.restore_until = None;
        }
        if matches!(visibility, "destroyed" | "display_changed")
            && active.media_epoch == 0
            && !self.viewer.status_enabled
        {
            // Legacy carriers use capture failure to close a dead stream.
            return;
        }
        let changed = visibility != active.target_visibility;
        active.target_visibility = visibility;
        if matches!(visibility, "destroyed" | "display_changed") {
            self.target_gone = Some(active.media_epoch);
            self.status = Some(TargetStatus {
                window: Some(active.window),
                media_epoch: active.media_epoch,
                generation: active.proof.session_epoch,
                reason: visibility,
                paused: self.viewer.paused,
                view_only: self.viewer.view_only,
                input_ready: false,
                presented: None,
            });
            self.status_seq += 1;
            self.release_capture("target_gone");
            self.stop();
        } else if changed {
            // Only this specific transition is allowed to retain activation.
            let restore_pending = visibility == "capture_wait" && active.restore_until.is_some();
            let restoring = active.activation.take().filter(|claim| {
                claim.awaiting_focus() && (visibility == "ready" || restore_pending)
            });
            match visibility {
                "ready" => active.target_park_until = None,
                "protected" => {
                    active.target_park_until = None;
                    self.release_capture("target_protected");
                }
                _ => {
                    active
                        .target_park_until
                        .get_or_insert(now + VISIBILITY_GRACE_US);
                }
            }
            let reason = if visibility == "ready" {
                "capture_wait"
            } else {
                visibility
            };
            self.suspend_media(reason, now);
            self.active.as_mut().unwrap().activation = restoring;
        }
    }

    fn restore_checked(&self, window: WindowId, now: u64) -> Result<&'static str, &'static str> {
        // Manual restore and activation already hold while_live. Never take
        // those mutexes recursively. Revocation sets the atomic fence first.
        if check_input_channels(&self.control, &self.frames).is_err()
            || window.is_display()
            || self.active.as_ref().is_none_or(|a| a.window != window)
        {
            return Err("invalid_binding");
        }
        if let Some(block) = self.permission(Some(window), false, now) {
            return Err(block.code());
        }
        self.backend
            .verify_target(window)
            .map_err(|_| "identity_unknown")?;
        check_input_channels(&self.control, &self.frames).map_err(|_| "invalid_binding")?;
        self.backend.restore_window(window).map_err(|error| {
            self.activation_block(window)
                .unwrap_or_else(|| activation_failure(&error))
        })
    }

    fn restore_selected_window(&mut self, now: u64) {
        let window = self.active.as_ref().unwrap().window;
        if !window.is_display() && self.backend.target_visibility(window) == "minimized" {
            match self.restore_checked(window, now) {
                Ok("minimized" | "hidden") => {
                    self.active.as_mut().unwrap().restore_until =
                        Some(now + SELECT_RESTORE_GRACE_US)
                }
                Err(reason) => self.revoke_input(reason),
                _ => {}
            }
        }
    }

    fn refresh_input(&mut self, now: u64, probe_due: bool) {
        if self.media.cleanup_remaining() != 0
            && now >= self.cleanup_retry_at
            && !self.paused()
            && (self.desktop_available)()
        {
            self.cleanup_retry_at = now.saturating_add(250_000);
            if self.media.retry_cleanup().is_ok() {
                self.record("cleanup", "released", None);
            }
        }
        let block = self.permission(self.active.as_ref().map(|a| a.window), false, now);
        let Some(active) = &mut self.active else {
            return;
        };
        if self.viewer.paused || self.viewer.view_only || active.target_visibility != "ready" {
            return;
        }
        if let Some(reason) = block {
            self.revoke_input(reason.code());
            return;
        }
        if active
            .activation
            .as_ref()
            .is_some_and(|claim| claim.awaiting_focus())
        {
            return;
        }
        let focus_pause = matches!(
            active.input_paused,
            Some(
                "local_input" | "focus_lost" | "occluded" | "foreground_locked" | "activate_failed"
            )
        );
        let awaiting_focus_recovery = focus_pause && active.input_resume_after.is_none();
        if (probe_due || awaiting_focus_recovery)
            && self.backend.target_focus(active.window) == Some(false)
        {
            if active.media_epoch != 0
                || focus_pause
                || active.lease.is_some()
                || active.activation.is_some()
            {
                let reason = active
                    .input_paused
                    .filter(|r| matches!(*r, "foreground_locked" | "activate_failed"))
                    .unwrap_or("focus_lost");
                self.revoke_input(reason);
            }
            return;
        }
        if probe_due
            && active.media_epoch != 0
            && active.input_paused.is_none()
            && active
                .presented
                .is_some_and(|(p, _)| !self.backend.valid_scene(active.window, p))
        {
            self.suspend_media("capture_wait", now);
            return;
        }
        if awaiting_focus_recovery
            || (active.activation.is_none()
                && active.input_resume_after.is_none()
                && matches!(
                    active.input_paused,
                    Some(
                        "elevated_window"
                            | "identity_unknown"
                            | "cleanup_pending"
                            | "foreground_busy"
                            | "observer_unavailable"
                            | "stale_frame"
                            | "input_retry"
                            | "media_paused"
                            | "view_only"
                            | "capture_wait"
                            | "restoring_window"
                    )
                ))
        {
            // Frames sampled while physical input or lost focus blocked claims
            // may still paint later. Require a sample from the recovered state.
            active.input_resume_after = Some(if active.input_paused == Some("occluded") {
                now.saturating_add(1)
            } else {
                now
            });
            active.recent_paints.clear();
            // An ACK received during the block may have pinned an old baseline.
            active.binding.baseline = None;
            if self.native_clock && active.media_epoch != 0 {
                active.capture_reset = active.capture_reset.saturating_add(1);
                active.next_at = now;
            }
        }
        if matches!(
            active.input_paused,
            Some(
                "local_input"
                    | "focus_lost"
                    | "occluded"
                    | "foreground_locked"
                    | "activate_failed"
                    | "input_retry"
                    | "media_paused"
                    | "foreground_busy"
                    | "observer_unavailable"
                    | "restoring_window"
                    | "view_only"
                    | "stale_frame"
                    | "capture_wait"
                    | "elevated_window"
                    | "identity_unknown"
                    | "cleanup_pending"
            )
        ) && active.claimable_frame(None, now)
        {
            active.input_paused = None;
        }
    }

    fn target_status(&mut self, reply: &mut Json, protected: bool, now: u64) {
        #[cfg(windows)]
        if !protected && !self.viewer.paused {
            if let Some(active) = self.active.as_ref().filter(|a| a.lease.is_some()) {
                use nx_win::in_process::controls;
                if self.ratios
                    && !self.viewer.view_only
                    && self.backend.target_block(active.window).is_none()
                {
                    if let Some(wire) = &self.geometry {
                        wire.active(active.window, reply);
                    }
                }
                reply.set(
                    "clipboardSequence",
                    Json::Int(controls::clipboard_sequence().into()),
                );
                let [w, h] = controls::dimensions(active.window).unwrap_or_default();
                reply.set("resizeWidth", Json::Int(w.into()));
                reply.set("resizeHeight", Json::Int(h.into()));
            }
        }
        let mut status = match &self.active {
            Some(active) => TargetStatus {
                window: Some(active.window),
                media_epoch: active.media_epoch,
                generation: active.proof.session_epoch,
                paused: self.viewer.paused,
                view_only: self.viewer.view_only,
                input_ready: false,
                presented: None,
                reason: if active.target_visibility != "ready" {
                    active.target_visibility
                } else if self.viewer.paused {
                    "media_paused"
                } else if self.viewer.view_only {
                    "input_unavailable"
                } else if active.local_takeover {
                    "local_input"
                } else if let Some(reason) = self.backend.input_block() {
                    reason
                } else if self.backend.target_focus(active.window) == Some(false) {
                    "focus_lost"
                } else if let Some(reason @ ("local_input" | "focus_lost")) = active.input_paused {
                    reason
                } else if active.captured_at.is_none() {
                    "capture_wait"
                } else {
                    "ready"
                },
            },
            None if self.target_gone.is_some() => {
                let previous = self.status.as_ref();
                let window = previous
                    .and_then(|status| status.window)
                    .or_else(|| self.selected_window.as_ref().map(|(_, entry)| entry.id));
                TargetStatus {
                    window,
                    media_epoch: self.target_gone.unwrap_or_default(),
                    generation: previous.map_or(0, |status| status.generation),
                    paused: self.viewer.paused,
                    view_only: self.viewer.view_only,
                    input_ready: false,
                    presented: None,
                    reason: if previous.is_some_and(|s| s.reason == "window_too_large") {
                        "window_too_large"
                    } else if window.is_some_and(WindowId::is_display) {
                        "display_changed"
                    } else {
                        "destroyed"
                    },
                }
            }
            None if protected
                && self
                    .status
                    .as_ref()
                    .is_some_and(|status| status.reason == "protected") =>
            {
                self.status.clone().unwrap()
            }
            None => TargetStatus {
                window: None,
                media_epoch: 0,
                generation: 0,
                reason: "capture_wait",
                paused: self.viewer.paused,
                view_only: self.viewer.view_only,
                input_ready: false,
                presented: None,
            },
        };
        if protected {
            status.reason = "protected";
        }
        let decision = self.permission(self.active.as_ref().map(|a| a.window), protected, now);
        if matches!(
            decision,
            Some(BlockReason::Host | BlockReason::Target(_) | BlockReason::CleanupPending)
        ) {
            status.reason = decision.unwrap().code();
        }
        let focus_pause = match status.reason {
            reason @ ("local_input" | "focus_lost") => Some(reason),
            _ => None,
        };
        let revoke_reason = if status.reason == "ready" {
            "stale_frame"
        } else {
            status.reason
        };
        let paused = self.active.as_ref().and_then(|active| active.input_paused);
        let mut pause_reason = match (focus_pause, paused) {
            (Some("focus_lost"), Some("activate_failed" | "foreground_locked")) => paused,
            _ => focus_pause.or(paused),
        };
        status.input_ready = !protected
            && decision.is_none()
            && !self.viewer.paused
            && !self.viewer.view_only
            && status.reason == "ready"
            && pause_reason.is_none()
            && self
                .frames
                .as_ref()
                .is_some_and(|lease| !lease.revoking.load(Ordering::Acquire))
            && self.active.as_ref().is_some_and(|active| {
                active.activation.is_none()
                    && (self.authority.negotiated || active.resume != Some(ResumeMedia::Route))
                    && active.claimable_frame(None, now)
            });
        // The phone clears its lease on a not-ready status. Retire the host
        // lease before publishing that status so the next acquire starts fresh.
        if !status.input_ready
            && self
                .active
                .as_ref()
                .is_some_and(|active| active.lease.is_some())
        {
            let reason = decision
                .map(BlockReason::code)
                .or(pause_reason)
                .unwrap_or(revoke_reason);
            self.revoke_input(reason);
            pause_reason = Some(reason);
        }
        // Only a suggestion. The old grant must already have been retired.
        self.follow_status(&status, reply, now, decision.is_none());
        let authority = self.active.as_ref().and_then(|active| active.lease.clone());
        // Publish each eligible proof while the viewer is waiting. Avoid
        // pushing per-frame control traffic once a lease has been issued.
        status.presented = None;
        if status.input_ready {
            if let Some((proof, _)) = self.active.as_ref().and_then(|a| a.presented) {
                reply.set("presentedFrameId", Json::Int(proof.seq as i64));
                if authority.is_none() {
                    status.presented = Some(proof.seq);
                }
            }
        }
        if let Some(active) = &self.active {
            reply.set("capture_reset", Json::Int(active.capture_reset as i64));
            if reply.get("claim_id").is_none() && active.activation.is_none() {
                if let Some(claim) = active.owner_claim {
                    reply.set("claim_id", Json::Int(claim as i64));
                }
            }
        }
        if self.status.as_ref() != Some(&status)
            || self.status_authority != (authority.clone(), pause_reason)
        {
            if self.status_authority.0 != authority {
                self.authority.lease_rev += 1;
            }
            self.status_seq += 1;
            self.status = Some(status.clone());
            self.status_authority = (authority.clone(), pause_reason);
            self.record(
                "status",
                pause_reason.unwrap_or(status.reason),
                reply.int_at("claim_id"),
            );
        }
        reply.set("hostInstanceId", self.host_instance.as_str().into());
        reply.set("noticeFeedV1", true.into());
        if self.authority.negotiated {
            let a = &self.authority;
            for (key, n) in [
                ("sessionRev", a.session_rev),
                ("ownerRev", a.session_rev),
                ("targetRev", a.target_rev),
                ("sceneRev", a.scene_rev),
                ("leaseRev", a.lease_rev),
                (
                    "visibilitySeq",
                    self.viewer.visibility_seq.unwrap_or_default(),
                ),
            ] {
                reply.set(key, Json::Int(n as i64));
            }
            if let Some(active) = &self.active {
                if let Some(owner) = active.owner_claim.filter(|_| active.lease.is_some()) {
                    reply.set("ownerClaim", Json::Int(owner as i64));
                }
                reply.set("streamRev", Json::Int(active.delivery.stream_rev as i64));
                reply.set(
                    "deliveryTimeouts",
                    Json::Int(active.delivery.timeouts as i64),
                );
                if let Some(base) = active.binding.baseline {
                    reply.set("baseFrame", Json::Int(base.seq as i64));
                }
            }
        }
        reply.set("statusSeq", Json::Int(self.status_seq as i64));
        reply.set(
            "targetState",
            wire_reason_for_client(self.authority.negotiated, status.reason).into(),
        );
        reply.set(
            "retryable",
            Json::Bool(!matches!(
                status.reason,
                "destroyed" | "display_changed" | "window_too_large"
            )),
        );
        reply.set("mediaPaused", Json::Bool(self.viewer.paused));
        reply.set("viewOnly", Json::Bool(self.viewer.view_only));
        reply.set("revision", Json::Int(self.status_seq as i64));
        reply.set(
            "state",
            if authority.is_some() {
                "CONTROLLING"
            } else {
                "VIEWING"
            }
            .into(),
        );
        reply.set("inputReady", Json::Bool(status.input_ready));
        if let Some(reason) = pause_reason {
            reply.set(
                "inputPaused",
                wire_reason_for_client(self.authority.negotiated, reason).into(),
            );
        }
        if let Some(window) = status.window {
            reply.set("windowId", window_id(window).into());
            reply.set("media_epoch", Json::Int(status.media_epoch as i64));
            reply.set("generation", Json::Int(status.generation as i64));
            reply.set("epoch", Json::Int(status.generation as i64));
            reply.set("protection", Json::Int(status.generation as i64));
        }
        let pending = self.media.cleanup_remaining() != 0;
        if pending {
            reply.set("cleanupPending", true.into());
        }
        if let Some(block) = decision
            .or_else(|| pending.then_some(BlockReason::CleanupPending))
            .or_else(|| pause_reason.map(BlockReason::from_code))
            .or_else(|| {
                matches!(status.reason, "focus_lost" | "protected" | "occluded")
                    .then(|| BlockReason::from_code(status.reason))
            })
        {
            block.publish(reply);
        }
    }

    fn continuity_control(&mut self, message: &Json, now: u64) -> io::Result<Json> {
        let kind = message.str_at("type").ok_or(ErrorKind::InvalidData)?;
        if self.active.is_none() && matches!(kind, "mediaPause" | "mediaResume") {
            let seq = number(message, "visibilitySeq")?;
            self.viewer_visibility(seq, kind == "mediaPause", now);
            let mut reply = response(kind);
            reply.set(
                "visibilitySeq",
                Json::Int(self.viewer.visibility_seq.unwrap_or(seq) as i64),
            );
            self.target_status(&mut reply, false, now);
            return Ok(reply);
        }
        let active = self.active.as_ref().ok_or(ErrorKind::PermissionDenied)?;
        if message.str_at("windowId") != Some(&window_id(active.window))
            || number(message, "media_epoch")? != active.media_epoch
            || (message.get("generation").is_some()
                && number(message, "generation")? != active.proof.session_epoch)
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let mut reply = response(kind);
        match kind {
            "viewOnly" => {
                let enabled = message.bool_at("viewOnly").ok_or(ErrorKind::InvalidData)?;
                if enabled {
                    self.revoke_input("view_only");
                } else if self.viewer.view_only {
                    self.suspend_media("view_only", now);
                }
                self.viewer.view_only = enabled;
            }
            "restoreWindow" => {
                if active.window.is_display()
                    || number(message, "generation")? != active.proof.session_epoch
                {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                let window = active.window;
                self.revoke_input("restoring_window");
                match self.restore_checked(window, now) {
                    Ok(status) => reply.set("restoreState", status.into()),
                    Err(reason) => {
                        self.target_status(&mut reply, false, now);
                        reply.set("error", reason.into());
                        if reply.get("blockReason").is_none() {
                            BlockReason::from_code(reason).publish(&mut reply);
                        }
                        return Ok(reply);
                    }
                }
                self.active.as_mut().unwrap().next_status_probe = now;
                self.refresh_target(now);
            }
            "mediaPause" | "mediaResume" => {
                let seq = number(message, "visibilitySeq")?;
                self.viewer_visibility(seq, kind == "mediaPause", now);
                reply.set(
                    "visibilitySeq",
                    Json::Int(self.viewer.visibility_seq.unwrap_or(seq) as i64),
                );
            }
            _ => return Err(ErrorKind::InvalidData.into()),
        }
        self.target_status(&mut reply, false, now);
        Ok(reply)
    }

    fn with_operation(&mut self, message: &Json, now: u64) -> io::Result<Json> {
        let kind = message.str_at("type").unwrap_or("");
        let status_query = kind == "operationStatus";
        if !status_query
            && (!matches!(kind, "text" | "key") || message.get("operationId").is_none())
        {
            return self.phone_control(message, now);
        }
        let id = message
            .str_at("operationId")
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or(ErrorKind::InvalidData)?;
        let segment = message
            .get("segmentIndex")
            .map(|_| number(message, "segmentIndex"))
            .transpose()?;
        // Rebinding or ending the control session drops Active and its receipts.
        let active = self.active.as_mut().ok_or(ErrorKind::PermissionDenied)?;
        let window = active.window;
        if message.str_at("windowId") != Some(&window_id(window))
            || ((status_query || active.media_epoch != 0 || message.contains_key("media_epoch"))
                && number(message, "media_epoch")? != active.media_epoch)
            || number(message, "generation")? != active.proof.session_epoch
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        for field in ["epoch", "protection"] {
            if (!status_query || message.contains_key(field))
                && number(message, field)? != active.proof.session_epoch
            {
                return Err(ErrorKind::PermissionDenied.into());
            }
        }
        active.operations.retain(|entry| now < entry.expires);
        let found = active
            .operations
            .iter()
            .find(|op| op.id == id && op.segment == segment);
        if status_query || found.is_some() {
            let mut reply = response("operationReceipt");
            reply.set("operationId", id.into());
            reply.set("windowId", window_id(window).into());
            if let Some(segment) = segment {
                reply.set("segmentIndex", Json::Int(segment as i64));
            }
            if let Some(previous) = found.filter(|_| !status_query) {
                if previous.kind != kind {
                    reply.set("operationStatus", "conflict".into());
                    return Ok(reply);
                }
            }
            reply.set(
                "operationStatus",
                if found.is_none() {
                    "unknown"
                } else {
                    "recorded"
                }
                .into(),
            );
            if let Some(op) = found {
                reply.set("receipt", op.reply.clone());
            }
            return Ok(reply);
        }
        if active.operations.len() >= OPERATION_LIMIT {
            let mut reply = response("rejected");
            reply.set("operationId", id.into());
            reply.set("error", "operation_busy".into());
            return Ok(reply);
        }
        let mut reply = self.phone_control(message, now)?;
        reply.set("operationId", id.into());
        if let Some(segment) = segment {
            reply.set("segmentIndex", Json::Int(segment as i64));
        }
        self.active
            .as_mut()
            .unwrap()
            .operations
            .push_back(Operation {
                id: id.into(),
                segment,
                kind: if kind == "key" { "key" } else { "text" },
                expires: now + OPERATION_TTL_US,
                reply: reply.clone(),
            });
        Ok(reply)
    }

    fn permission(
        &self,
        window: Option<WindowId>,
        protected: bool,
        now: u64,
    ) -> Option<BlockReason> {
        if protected || self.paused() || self.remote_ended || !(self.desktop_available)() {
            return Some(BlockReason::Host);
        }
        if let Some(reason) = window.and_then(|w| self.backend.target_block(w)) {
            return Some(BlockReason::Target(reason));
        }
        if self.media.cleanup_remaining() != 0 {
            return Some(BlockReason::CleanupPending);
        }
        if self.viewer.view_only {
            return Some(BlockReason::Activation("view_only"));
        }
        if self.viewer.paused || self.viewer.deadline.is_some_and(|at| now >= at) {
            return Some(BlockReason::Activation("media_paused"));
        }
        self.backend.input_block().map(BlockReason::Activation)
    }

    fn activation_block(&self, window: WindowId) -> Option<&'static str> {
        self.permission(Some(window), false, self.now())
            .map(BlockReason::code)
    }

    fn claim_denial(&self, reply: &mut Json) {
        if !self.authority.negotiated {
            return;
        }
        let retry = matches!(
            reply.str_at("error"),
            Some(
                "capture_wait"
                    | "stale_frame"
                    | "scene_changed"
                    | "stale_claim"
                    | "foreground_busy"
                    | "claim_pending"
            )
        );
        reply.set("retryable", retry.into());
        reply.set("sceneRev", Json::Int(self.authority.scene_rev as i64));
        reply.set("inputReady", false.into());
        if let Some(active) = &self.active {
            if let Some((proof, _)) = active
                .presented
                .filter(|_| active.claimable_frame(None, self.now()))
            {
                reply.set("presentedFrameId", Json::Int(proof.seq as i64));
            }
            if let Some(owner) = active.owner_claim.filter(|_| active.lease.is_some()) {
                reply.set("ownerClaim", Json::Int(owner as i64));
            }
        }
    }

    fn reject_activation(&mut self, mut receipt: Json, reason: &'static str) -> Json {
        self.record("denied", reason, receipt.int_at("claim_id"));
        self.permission(self.active.as_ref().map(|a| a.window), false, self.now())
            .unwrap_or_else(|| BlockReason::from_code(reason))
            .publish(&mut receipt);
        let reason = wire_reason_for_client(self.authority.negotiated, reason);
        self.revoke_input(reason);
        receipt.set("type", "focus".into());
        receipt.set("error", reason.into());
        receipt.set("state", "VIEWING".into());
        receipt.set("inputReady", false.into());
        self.claim_denial(&mut receipt);
        receipt
    }

    // Called inside input_authorized, including for asynchronous completion.
    // A prior paint identifies the user's selection but never grants input here.
    fn start_activation(&mut self, message: &Json, now: u64) -> io::Result<Option<Json>> {
        let active = self.active.as_ref().ok_or(ErrorKind::PermissionDenied)?;
        let window = active.window;
        let frame = active.input_frame(message)?;
        if message
            .int_at("sessionRev")
            .is_some_and(|v| v != self.authority.session_rev as i64)
            || message
                .int_at("targetRev")
                .is_some_and(|v| v != self.authority.target_rev as i64)
        {
            return Ok(Some(rejected(message, "invalid_binding")));
        }
        let mut receipt = active.input_receipt();
        let claim_id = if active.media_epoch != 0 {
            let id = number(message, "claim_id")?;
            receipt.set("claim_id", Json::Int(id as i64));
            Some(id)
        } else {
            None
        };
        if claim_id.is_some_and(|id| active.last_claim.is_some_and(|last| id <= last)) {
            return Ok(Some(rejected(message, "stale_claim")));
        }
        if let Some(reason) = self.activation_block(window) {
            return Ok(Some(self.reject_activation(receipt, reason)));
        }
        if active.local_takeover && message.bool_at("activate") != Some(true) {
            return Ok(Some(self.reject_activation(receipt, "local_input")));
        }
        if let Some(pending) = &active.activation {
            if pending.receipt.int_at("claim_id") != receipt.int_at("claim_id") {
                return Err(ErrorKind::WouldBlock.into());
            }
            return Ok(None);
        }
        if active.lease.is_some()
            || active.resume == Some(ResumeMedia::Route)
            || self.frames.is_none()
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        // Refresh only identifies this binding. It never raises or restores
        // a window, even if focus changes while the request is in flight.
        if message.bool_at("refresh") == Some(true) {
            if active.media_epoch == 0
                || active.target_visibility != "ready"
                || self.backend.target_focus(window) == Some(false)
                || matches!(
                    active.input_paused,
                    Some("occluded" | "focus_lost" | "local_input")
                )
            {
                return Ok(Some(self.reject_activation(receipt, "focus_lost")));
            }
            if self.authority.negotiated && claim_id <= active.last_activation {
                return Ok(Some(rejected(message, "stale_claim")));
            }
            if frame == 0
                || active
                    .presented
                    .is_none_or(|(p, _)| p.seq != frame && !active.recent_paints.contains(&frame))
                || claim_id <= active.last_activation
            {
                let reason = if self.authority.negotiated && active.presented.is_none() {
                    "capture_wait"
                } else {
                    "stale_frame"
                };
                return Ok(Some(self.reject_activation(receipt, reason)));
            }
            let active = self.active.as_mut().unwrap();
            active.last_activation = claim_id;
            active.recent_paints.clear();
            active.input_resume_after = Some(now.saturating_add(1));
            active.input_paused = Some("capture_wait");
            active.next_at = now;
            active.activation = Some(Activation {
                selection_only: false,
                #[cfg(windows)]
                raise: None,
                receipt,
                phase: ActivationPhase::AwaitPaint,
                reset_at: Some(now.saturating_add(if self.authority.negotiated {
                    2_000_000
                } else {
                    200_000
                })),
                deadline: now.saturating_add(3_000_000),
            });
            return Ok(None);
        }
        if window.is_display()
            || (active.target_visibility == "ready"
                && self.backend.target_focus(window) == Some(true)
                && !matches!(
                    active.input_paused,
                    Some("occluded" | "focus_lost" | "local_input")
                ))
        {
            return self.phone_control(message, now).map(Some);
        }
        let show_hidden =
            active.target_visibility == "hidden" && message.bool_at("activate") == Some(true);
        if !show_hidden && !matches!(active.target_visibility, "ready" | "minimized" | "occluded") {
            return Ok(Some(
                self.reject_activation(receipt, active.target_visibility),
            ));
        }
        let shown = active
            .presented
            .map(|(proof, _)| proof.seq)
            .or(active.parked_frame);
        if active.presented_visual_only
            || (shown != Some(frame) && !active.recent_paints.contains(&frame))
            || claim_id.is_some_and(|id| active.last_activation.is_some_and(|last| id <= last))
        {
            return Ok(Some(self.reject_activation(receipt, "stale_frame")));
        }
        let minimized = active.target_visibility == "minimized";
        let previous = self.backend.foreground_owner();
        self.active.as_mut().unwrap().last_activation = claim_id;
        if minimized || show_hidden {
            if let Err(reason) = self.restore_checked(window, now) {
                return Ok(Some(self.reject_activation(receipt, reason)));
            }
        }
        let active = self.active.as_mut().unwrap();
        active.activation = Some(Activation {
            selection_only: false,
            #[cfg(windows)]
            raise: None,
            receipt,
            deadline: now.saturating_add(SELECT_RESTORE_GRACE_US),
            phase: ActivationPhase::Restore(previous),
            reset_at: None,
        });
        self.poll_activation(now)
    }

    fn current_selection(&self, message: &Json) -> bool {
        [
            ("sessionRev", self.authority.session_rev),
            ("targetRev", self.authority.target_rev),
        ]
        .into_iter()
        .all(|(key, rev)| message.get(key).is_none() || message.int_at(key) == Some(rev as i64))
    }

    // A user selection may raise the verified target immediately. It carries
    // no paint proof and can never complete an input claim.
    fn raise_selection(&mut self, now: u64, reply: &mut Json) -> io::Result<()> {
        let active = self.active.as_ref().ok_or(ErrorKind::PermissionDenied)?;
        let window = active.window;
        reply.set("activationHandled", true.into());
        if self.authority.negotiated {
            reply.set("sessionRev", Json::Int(self.authority.session_rev as i64));
            reply.set("targetRev", Json::Int(self.authority.target_rev as i64));
        }
        if let Some(block) = self.permission(Some(window), false, now) {
            block.publish(reply);
            return Ok(());
        }
        if self.backend.verify_target(window).is_err() {
            BlockReason::Target("identity_unknown").publish(reply);
            return Ok(());
        }
        let previous = self.backend.foreground_owner();
        let visibility = self.backend.target_visibility(window);
        if visibility == "ready" && self.backend.target_focus(window) == Some(true) {
            return Ok(());
        }
        let receipt = active.input_receipt();
        if matches!(visibility, "minimized" | "hidden") {
            match self.restore_checked(window, now) {
                Ok("minimized" | "hidden") => {
                    self.active.as_mut().unwrap().restore_until =
                        Some(now + SELECT_RESTORE_GRACE_US);
                }
                Ok(_) => {}
                Err(reason) => {
                    BlockReason::from_code(reason).publish(reply);
                    return Ok(());
                }
            }
        }
        let active = self.active.as_mut().unwrap();
        active.target_visibility = visibility;
        active.activation = Some(Activation {
            selection_only: true,
            #[cfg(windows)]
            raise: None,
            receipt,
            deadline: now.saturating_add(SELECT_RESTORE_GRACE_US),
            phase: ActivationPhase::Restore(previous),
            reset_at: None,
        });
        if let Some(failure) = self.poll_activation(now)? {
            BlockReason::from_code(diagnostics::code(
                failure.str_at("blockReason").unwrap_or("activate_failed"),
            ))
            .publish(reply);
        }
        reply.set("inputReady", false.into());
        Ok(())
    }

    fn poll_activation(&mut self, now: u64) -> io::Result<Option<Json>> {
        let Some(active) = &mut self.active else {
            return Ok(None);
        };
        let Some(mut claim) = active.activation.take() else {
            return Ok(None);
        };
        let window = active.window;
        let was_hidden = active.target_visibility == "hidden" || active.restore_until.is_some();
        if let Some(reason) = self.activation_block(window) {
            return Ok(Some(self.reject_activation(claim.receipt, reason)));
        }
        let visibility = self.backend.target_visibility(window);
        if now >= claim.deadline {
            let reason = if let ActivationPhase::AwaitFocus(previous) = claim.phase {
                if previous != 0
                    && self.backend.foreground_owner() == previous
                    && self.backend.elevated_foreground()
                {
                    "elevated_window"
                } else {
                    "activate_failed"
                }
            } else if matches!(visibility, "minimized" | "hidden") {
                visibility
            } else if self.authority.negotiated {
                "capture_wait"
            } else {
                "stale_frame"
            };
            return Ok(Some(self.reject_activation(claim.receipt, reason)));
        }
        if let ActivationPhase::Restore(previous) = claim.phase {
            let current = self.backend.foreground_owner();
            if current != 0
                && current != previous
                && self.backend.target_focus(window) != Some(true)
            {
                return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
            }
        }
        if claim.awaiting_focus()
            && (visibility == "minimized"
                || (visibility == "hidden"
                    && matches!(claim.phase, ActivationPhase::Restore(_))
                    && was_hidden))
        {
            self.active.as_mut().unwrap().activation = Some(claim);
            return Ok(None);
        }
        if visibility != "ready" && !(claim.awaiting_focus() && visibility == "occluded") {
            return Ok(Some(self.reject_activation(claim.receipt, visibility)));
        }
        if claim.awaiting_focus() {
            // One explicit request. Subsequent ticks inspect the foreground only.
            if let ActivationPhase::AwaitFocus(previous) = claim.phase {
                let current = self.backend.foreground_owner();
                #[cfg(windows)]
                if let Some(task) = &claim.raise {
                    // A new foreground HWND can be observable before the previous
                    // owner returns from WM_ACTIVATE. Never grant while joined.
                    if current != 0
                        && current != previous
                        && self.backend.target_focus(window) != Some(true)
                    {
                        return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
                    }
                    let Some(result) = task.poll() else {
                        self.active.as_mut().unwrap().activation = Some(claim);
                        return Ok(None);
                    };
                    claim.raise = None;
                    if let Err(error) = result {
                        if error.kind() != ErrorKind::Interrupted {
                            let reason = if error.kind() == ErrorKind::TimedOut
                                && current == previous
                                && self.backend.elevated_foreground()
                            {
                                "elevated_window"
                            } else {
                                activation_failure(&error)
                            };
                            return Ok(Some(self.reject_activation(claim.receipt, reason)));
                        }
                    }
                }
                if (current == 0 && previous != 0)
                    || self.backend.target_focus(window) != Some(true)
                {
                    if current != 0 && current != previous {
                        return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
                    }
                    self.active.as_mut().unwrap().activation = Some(claim);
                    return Ok(None);
                }
                check_input_channels(&self.control, &self.frames)?;
                if self
                    .media
                    .acquire_input_checked(true, || {
                        check_input_channels(&self.control, &self.frames)
                    })
                    .is_err()
                {
                    return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
                }
            } else {
                let previous = self.backend.foreground_owner();
                check_input_channels(&self.control, &self.frames)?;
                if let Err(error) = self.media.acquire_input_checked(false, || {
                    check_input_channels(&self.control, &self.frames)
                }) {
                    if error.kind() == ErrorKind::Interrupted {
                        claim.phase = ActivationPhase::AwaitFocus(previous);
                        // Includes process startup, any stuck WM_ACTIVATE and confirmation.
                        // Dropping the claim also cancels its one-shot worker.
                        claim.deadline = now.saturating_add(600_000);
                        #[cfg(windows)]
                        if let Some(plan) = error
                            .get_ref()
                            .and_then(|e| e.downcast_ref::<nx_win::in_process::input::RaisePlan>())
                        {
                            let control = self.control.as_ref().unwrap().1.clone();
                            let frames = self.frames.as_ref().unwrap().clone();
                            let live = move || {
                                !control.revoking.load(Ordering::Acquire)
                                    && !frames.revoking.load(Ordering::Acquire)
                            };
                            let owner = self.control.as_ref().unwrap().1.clone();
                            match plan.start_notifying(previous, live, move || owner.notify()) {
                                Ok(task) => claim.raise = Some(task),
                                Err(e) => {
                                    return Ok(Some(
                                        self.reject_activation(
                                            claim.receipt,
                                            activation_failure(&e),
                                        ),
                                    ))
                                }
                            }
                        }
                        self.record("activate", "pending", claim.receipt.int_at("claim_id"));
                        self.active.as_mut().unwrap().activation = Some(claim);
                        return Ok(None);
                    }
                    let reason = self
                        .activation_block(window)
                        .unwrap_or_else(|| activation_failure(&error));
                    return Ok(Some(self.reject_activation(claim.receipt, reason)));
                }
            }
            if let Some(reason) = self.activation_block(window) {
                return Ok(Some(self.reject_activation(claim.receipt, reason)));
            }
            self.record("activate", "foreground", claim.receipt.int_at("claim_id"));
            let ready = self.now();
            self.probe_visibility(ready);
            let Some(active) = &mut self.active else {
                return Ok(None);
            };
            if active.target_visibility != "ready"
                || self.backend.target_focus(window) == Some(false)
            {
                return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
            }
            active.input_paused = Some("capture_wait");
            active.recent_paints.clear();
            active.binding.baseline = None;
            active.input_resume_after = Some(ready.saturating_add(1));
            active.next_at = ready;
            // A static WGC target can otherwise return its retained texture indefinitely.
            active.capture_reset = active.capture_reset.saturating_add(1);
            if claim.selection_only {
                // Leave the fresh sample fence in place for a passive, painted
                // acquire. Never synthesize a claim or replay the selection.
                return Ok(None);
            }
            claim.phase = ActivationPhase::AwaitPaint;
            claim.deadline = ready.saturating_add(3_000_000);
            active.activation = Some(claim);
            return Ok(None);
        }
        let active = self.active.as_mut().unwrap();
        if self.backend.target_focus(window) == Some(false) {
            return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
        }
        if !active.presented.is_some_and(|(proof, sampled)| {
            sampled <= now
                && active.claimable_frame(Some(proof.seq), now)
                && self.backend.valid_scene(window, proof)
        }) {
            if claim.reset_at.is_some_and(|at| now >= at) {
                claim.reset_at = None;
                if !active.delivered.is_some_and(|(p, sample)| {
                    Some(sample) >= active.input_resume_after && !active.visual_only.contains(&p)
                }) && active
                    .last_recovery
                    .is_none_or(|at| now.saturating_sub(at) >= 1_000_000)
                {
                    active.last_recovery = Some(now);
                    active.capture_reset = active.capture_reset.saturating_add(1);
                    active.recent_paints.clear();
                    active.input_resume_after = Some(now.saturating_add(1));
                    active.next_at = now;
                }
            }
            active.activation = Some(claim);
            return Ok(None);
        }
        check_input_channels(&self.control, &self.frames)?;
        if self
            .media
            .acquire_input_checked(true, || check_input_channels(&self.control, &self.frames))
            .is_err()
        {
            return Ok(Some(self.reject_activation(claim.receipt, "focus_lost")));
        }
        if let Some(reason) = self.activation_block(window) {
            return Ok(Some(self.reject_activation(claim.receipt, reason)));
        }
        let active = self.active.as_mut().unwrap();
        if self.authority.negotiated {
            claim
                .receipt
                .set("sceneRev", Json::Int(self.authority.scene_rev as i64));
        }
        let reply = active.grant_input(self.backend.as_ref(), claim.receipt, || {
            check_input_channels(&self.control, &self.frames)
        })?;
        self.record("grant", "acquired", reply.int_at("claim_id"));
        Ok(Some(reply))
    }

    fn phone_control(&mut self, message: &Json, now: u64) -> io::Result<Json> {
        let negotiated_scene = self.authority.negotiated;
        let wire_error =
            |reason: &str| Json::from(wire_reason_for_client(negotiated_scene, reason));
        let denied = ErrorKind::PermissionDenied;
        let decision = self.permission(self.active.as_ref().map(|a| a.window), false, now);
        let active = self.active.as_mut().ok_or(denied)?;
        let kind = message.str_at("type").ok_or(ErrorKind::InvalidData)?;
        let epoch = active.proof.session_epoch;
        if active.media_epoch != 0 && number(message, "media_epoch")? != active.media_epoch {
            return Err(denied.into());
        }
        if message
            .int_at("sessionRev")
            .is_some_and(|v| v != self.authority.session_rev as i64)
            || message
                .int_at("targetRev")
                .is_some_and(|v| v != self.authority.target_rev as i64)
        {
            return Err(denied.into());
        }
        let stale_scene = self.authority.negotiated
            && message
                .int_at("sceneRev")
                .is_some_and(|v| v != self.authority.scene_rev as i64);
        let owns_lease = active
            .lease
            .as_deref()
            .is_some_and(|id| message.str_at("leaseId") == Some(id));
        let mut receipt = active.input_receipt();
        if self.authority.negotiated {
            receipt.set("sceneRev", Json::Int(self.authority.scene_rev as i64));
            receipt.set("targetRev", Json::Int(self.authority.target_rev as i64));
            receipt.set("sessionRev", Json::Int(self.authority.session_rev as i64));
        }
        if let Some(id) = message.int_at("claim_id") {
            receipt.set("claim_id", Json::Int(id));
        }
        if owns_lease && kind != "release" {
            receipt.set("leaseId", active.lease.as_deref().unwrap().into());
        }
        if kind == "releaseTargetInput"
            && active.media_epoch != 0
            && number(message, "epoch")? == epoch
        {
            if message.str_at("windowId") != Some(&window_id(active.window))
                || message
                    .int_at("generation")
                    .is_some_and(|g| g != epoch as i64)
                || (message.contains_key("leaseId") && !owns_lease)
                || (!message.contains_key("claim_id") && !owns_lease)
            {
                return Err(denied.into());
            }
            if message.contains_key("claim_id") {
                let id = number(message, "claim_id")? as i64;
                let current = active
                    .activation
                    .as_ref()
                    .and_then(|a| a.receipt.int_at("claim_id"))
                    .or_else(|| {
                        active
                            .lease
                            .as_ref()
                            .and(active.owner_claim)
                            .map(|claim| claim as i64)
                    });
                if current.is_some_and(|current| current != id) {
                    return Err(denied.into());
                }
                active.last_claim = Some(active.last_claim.unwrap_or_default().max(id as u64));
            }
            return Ok(self.released(receipt, now));
        }
        if owns_lease
            && (message
                .str_at("windowId")
                .is_some_and(|id| id != window_id(active.window))
                || ["epoch", "generation"]
                    .iter()
                    .any(|k| message.int_at(k).is_some_and(|v| v != epoch as i64)))
        {
            return Err(denied.into());
        }
        if kind == "release" && owns_lease {
            return Ok(self.released(receipt, now));
        }
        if decision.is_some() || active.target_visibility != "ready" {
            receipt.set("type", "rejected".into());
            if let Some(seq) = message.int_at("seq") {
                receipt.set("seq", Json::Int(seq));
            }
            let block =
                decision.unwrap_or_else(|| BlockReason::from_code(active.target_visibility));
            block.publish(&mut receipt);
            let reason = block.code();
            self.revoke_input(reason);
            receipt.set("state", "VIEWING".into());
            receipt.set("error", wire_error(reason));
            return Ok(receipt);
        }
        let physical = self.backend.physical_generation();
        let mut trigger = false;
        if kind == "mouse_up" && owns_lease {
            let token = active.gesture.as_ref().ok_or(denied)?;
            if message.str_at("gestureId") != Some(token) {
                return Err(denied.into());
            }
            receipt.set("gestureId", Json::from(token.as_str()));
            active.gesture = None;
            active.binding.held_until = None;
            trigger = std::mem::take(&mut active.binding.primary_down);
            if self.media.release_input().is_err() {
                active.lease = None;
                self.cleanup_retry_at = now.saturating_add(250_000);
                self.revoke_input("cleanup_pending");
                let mut reply = rejected(message, "cleanup_pending");
                BlockReason::CleanupPending.publish(&mut reply);
                return Ok(reply);
            }
        } else {
            let seq = active.input_frame(message)?;
            if stale_scene && kind == "acquire" {
                return Ok(rejected(message, "scene_changed"));
            }
            if kind == "acquire"
                && self.authority.negotiated
                && active.lease.is_some()
                && active.owner_claim == Some(number(message, "claim_id")?)
            {
                check_input_channels(&self.control, &self.frames)?;
                return active.binding.grant.clone().ok_or(denied.into());
            }
            if kind == "acquire" && active.lease.is_none() {
                if self.frames.is_none() {
                    return Ok(rejected(message, "capture_wait"));
                }
                if active.activation.is_some() {
                    return Err(ErrorKind::WouldBlock.into());
                }
                if active.media_epoch != 0 {
                    receipt.set("claim_id", Json::Int(number(message, "claim_id")? as i64));
                }
                if active.local_takeover && message.bool_at("activate") != Some(true) {
                    receipt.set("type", "focus".into());
                    receipt.set("state", "VIEWING".into());
                    receipt.set("error", "local_input".into());
                    return Ok(receipt);
                }
                if let Some(reason @ ("local_input" | "focus_lost")) = active.input_paused {
                    receipt.set("type", "focus".into());
                    receipt.set("state", "VIEWING".into());
                    receipt.set("error", wire_error(reason));
                    return Ok(receipt);
                }
                let stale_claim =
                    active
                        .last_activation
                        .max(active.last_claim)
                        .is_some_and(|last| {
                            message
                                .int_at("claim_id")
                                .is_some_and(|id| id <= last as i64)
                        });
                if active.input_paused.is_some()
                    || !active.claimable_frame(Some(seq), now)
                    || stale_claim
                {
                    let reason = if !self.authority.negotiated {
                        "stale_frame"
                    } else if stale_claim {
                        "stale_claim"
                    } else if active.input_paused.is_some() || !active.claimable_frame(None, now) {
                        "capture_wait"
                    } else {
                        "stale_frame"
                    };
                    receipt.set("type", "focus".into());
                    receipt.set("error", wire_error(reason));
                    return Ok(receipt);
                }
                // Only start_activation may request focus. A direct grant is passive.
                if active
                    .presented
                    .is_some_and(|(proof, _)| !self.backend.valid_scene(active.window, proof))
                {
                    self.revoke_input("capture_wait");
                    return Ok(rejected(message, "capture_wait"));
                }
                check_input_channels(&self.control, &self.frames)?;
                if self
                    .media
                    .acquire_input_checked(true, || {
                        check_input_channels(&self.control, &self.frames)
                    })
                    .is_err()
                {
                    receipt.set("type", Json::from("focus"));
                    receipt.set("state", "VIEWING".into());
                    receipt.set("error", "focus_lost".into());
                    return Ok(receipt);
                }
                #[cfg(windows)]
                if self.ratios {
                    if let Some(wire) = &self.geometry {
                        wire.active(active.window, &mut receipt);
                    }
                }
                return active.grant_input(self.backend.as_ref(), receipt, || {
                    check_input_channels(&self.control, &self.frames)
                });
            }
            let request = number(message, "seq")?;
            if !owns_lease || request != active.sequence + 1 {
                return Err(denied.into());
            }
            active.sequence = request;
            if stale_scene {
                // Consume the sequence, never execute against a changed scene.
                return Ok(rejected(message, "stale_frame"));
            }
            if active.presented_visual_only
                || (active.media_epoch != 0 && !active.claimable_frame(None, now))
            {
                self.revoke_input("stale_frame");
                receipt.set("type", "rejected".into());
                receipt.set("state", "VIEWING".into());
                receipt.set("error", "stale_frame".into());
                receipt.set("seq", Json::Int(request as i64));
                return Ok(receipt);
            }
            // A local foreground change withdraws input, not permission
            // to keep watching this same window. Never reactivate on input.
            check_input_channels(&self.control, &self.frames)?;
            if self
                .media
                .acquire_input_checked(true, || check_input_channels(&self.control, &self.frames))
                .is_err()
            {
                self.revoke_input("focus_lost");
                receipt.set("type", Json::from("rejected"));
                receipt.set("seq", Json::Int(request as i64));
                receipt.set("state", Json::from("VIEWING"));
                BlockReason::Activation("focus_lost").publish(&mut receipt);
                receipt.set("error", Json::from("focus_lost"));
                return Ok(receipt);
            }
            // Resolve a confirmed scene to its latest validated map. An input
            // may race a refinement, but cannot cross a binding or protection fence.
            let proof = if self.authority.negotiated {
                if !active.claimable_frame(Some(seq), now) {
                    return Ok(rejected(message, "stale_frame"));
                }
                active.presented.ok_or(denied)?.0
            } else {
                Proof {
                    seq,
                    ..active.proof
                }
            };
            #[cfg(windows)]
            if geometry_action(kind) && self.geometry.is_some() {
                let wire = self.geometry.as_ref().unwrap();
                let id = active.window;
                let negotiated = self.ratios && active.media_epoch != 0;
                let result = if active.gesture.is_some() || id.is_display() {
                    Err("window_busy")
                } else if kind != "resize_window" && !active.claimable_frame(Some(seq), now) {
                    Err("stale_frame")
                } else {
                    wire.execute(id, message, negotiated, &mut receipt, || {
                        check_input_channels(&self.control, &self.frames).is_ok()
                            && !self.closing.load(Ordering::Acquire)
                            && !self.pause.load(Ordering::Acquire)
                            && (self.desktop_available)()
                            && self.backend.target_focus(id) != Some(false)
                            && self.backend.target_block(id).is_none()
                    })
                };
                receipt.set("action", kind.into());
                receipt.set("seq", Json::Int(request as i64));
                if negotiated {
                    wire.active(id, &mut receipt);
                }
                receipt.set(
                    "type",
                    if result.is_ok() { "ack" } else { "rejected" }.into(),
                );
                if let Err(code) = result {
                    receipt.set("error", code.into())
                }
                if result == Ok(true) {
                    self.geometry_changed(&mut receipt, now);
                }
                return Ok(receipt);
            }
            #[cfg(windows)]
            if matches!(kind, "resize_window" | "clipboard_read") && active.gesture.is_none() {
                use nx_win::in_process::controls;
                check_input_channels(&self.control, &self.frames)?;
                let ok = if kind == "resize_window" {
                    match controls::resize(
                        active.window,
                        message.int_at("width").unwrap_or_default(),
                        message.int_at("height").unwrap_or_default(),
                    ) {
                        Ok([width, height]) => {
                            receipt.set("width", Json::Int(width.into()));
                            receipt.set("height", Json::Int(height.into()));
                            receipt.set("resizeWidth", Json::Int(width.into()));
                            receipt.set("resizeHeight", Json::Int(height.into()));
                            self.geometry_changed(&mut receipt, now);
                            true
                        }
                        Err(reason) => {
                            receipt.set("error", wire_error(reason));
                            false
                        }
                    }
                } else if let Some(text) = controls::clipboard_text(
                    message.int_at("clipboardSequence").unwrap_or_default(),
                ) {
                    receipt.set("clipboardText", text.into());
                    true
                } else {
                    false
                };
                receipt.set("seq", Json::Int(request as i64));
                receipt.set("type", Json::from(if ok { "ack" } else { "rejected" }));
                return Ok(receipt);
            }
            if kind == "mouse_down" {
                let token = message
                    .str_at("gestureId")
                    .filter(|value| !value.is_empty() && value.len() <= 64)
                    .ok_or(denied)?;
                if active.gesture.is_some() {
                    return Err(denied.into());
                }
                active.binding.primary_down = phone_button(message.str_at("button"))? == 0;
                active.gesture = Some(token.into());
                active.binding.held_until = Some(now + 3_000_000);
                receipt.set("gestureId", Json::from(token));
            } else if let Some(token) = &active.gesture {
                let edge_scroll = kind == "wheel"
                    && message
                        .int_at("wheelDelta")
                        .is_some_and(|v| matches!(v, -24 | 24))
                    && message.get("axis").is_none();
                if (kind != "move" && !edge_scroll) || message.str_at("gestureId") != Some(token) {
                    return Err(denied.into());
                }
            }
            if kind != "move" {
                self.backend.clear_focus();
            }
            let cumulative = if kind == "wheel" && message.contains_key("signedTotal") {
                let sample = WheelSample::read(message)?;
                let delta = sample.delta(active.binding.wheel)?;
                if delta == 0 {
                    receipt.set("seq", Json::Int(request as i64));
                    receipt.set("type", "ack".into());
                    return Ok(receipt);
                }
                Some((sample, delta))
            } else {
                None
            };
            let mut normalized;
            let packet = if let Some((_, delta)) = cumulative {
                normalized = message.clone();
                normalized.set("wheelDelta", Json::Int(delta.clamp(-480, 480)));
                &normalized
            } else {
                message
            };
            let result = phone_events(packet).and_then(|mut events| {
                if let Some((sample, delta)) = cumulative {
                    let mut tail = delta - delta.clamp(-480, 480);
                    while tail != 0 {
                        let step = tail.clamp(-480, 480) as i16;
                        events.push(if sample.horizontal {
                            Event::HorizontalWheel(step)
                        } else {
                            Event::Wheel(step)
                        });
                        tail -= i64::from(step);
                    }
                }
                trigger = events
                    .iter()
                    .any(|e| matches!(e, Event::Click(0) | Event::Down(Held::Key(0x0d))));
                let point = match events.as_slice() {
                    [Event::Move { x, y }, Event::Click(0)]
                        if active.media_epoch != 0
                            && active.viewport.is_some()
                            && !active.window.is_display()
                            && kind == "tap" =>
                    {
                        Some([*x, *y])
                    }
                    _ => None,
                };
                let mut events = events.into_iter();
                while let Some(event) = events.next() {
                    if self.closing.load(Ordering::Acquire)
                        || self.pause.load(Ordering::Acquire)
                        || !(self.desktop_available)()
                        || self.backend.input_block().is_some()
                    {
                        return Err(denied.into());
                    }
                    check_input_channels(&self.control, &self.frames)?;
                    active.request += 1;
                    if let Err(error) = self.media.channel_input(
                        Input {
                            request_id: active.request,
                            lease_id: epoch,
                            proof,
                        },
                        event,
                        now,
                        active.media_epoch != 0 && active.input_paused.is_none(),
                        true,
                        || check_input_channels(&self.control, &self.frames),
                    ) {
                        #[cfg(windows)]
                        if let Some(hit) = error
                            .get_ref()
                            .and_then(|e| e.downcast_ref::<nx_win::in_process::input::PanelHit>())
                        {
                            // Only a refused Move reaches this branch. Never
                            // execute the trailing Windows click or wheel.
                            if active.queue_panel(self.panel.as_ref(), *hit, events.as_slice(), now)
                            {
                                receipt.set("type", "panel_pending".into());
                                return Ok(());
                            }
                        }
                        return Err(error);
                    }
                }
                // Commit totals only after all native events have succeeded.
                if let Some((sample, _)) = cumulative {
                    active.binding.wheel = Some(sample);
                }
                if let Some(point) = point {
                    self.backend.probe_edit(proof, request, point);
                }
                Ok(())
            });
            if result.is_err() {
                #[cfg(windows)]
                if let Some(interruption) = result
                    .as_ref()
                    .err()
                    .and_then(io::Error::get_ref)
                    .and_then(|cause| {
                        cause.downcast_ref::<nx_win::in_process::input::TextInterrupted>()
                    })
                {
                    let reason = self.backend.input_block().unwrap_or("input_retry");
                    self.revoke_input(reason);
                    receipt.set("type", "rejected".into());
                    receipt.set("error", wire_error(reason));
                    receipt.set("state", "VIEWING".into());
                    receipt.set("seq", Json::Int(request as i64));
                    receipt.set(
                        "utf16UnitsSent",
                        Json::Int(interruption.utf16_units_sent as i64),
                    );
                    return Ok(receipt);
                }
                if active.window.is_display()
                    && kind != "move"
                    && result
                        .as_ref()
                        .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
                    && active.gesture.is_none()
                    && !self.media.has_held_input()
                    && self.media.active()
                {
                    receipt.set("error", Json::from("display_target_blocked"));
                    receipt.set("blockReason", "display_target_blocked".into());
                    #[cfg(windows)]
                    if result.as_ref().is_err_and(|e| {
                        e.get_ref()
                            .is_some_and(|inner| inner.is::<nx_win::in_process::input::PanelHit>())
                    }) {
                        receipt.set("error", "display_panel_blocked".into());
                    }
                    receipt.set("leaseId", Json::from(active.lease.as_deref().unwrap()));
                }
                if kind == "move"
                    && active.gesture.is_none()
                    && self.backend.input_block().is_none()
                    && self.backend.target_focus(active.window) != Some(false)
                    && active.gesture.is_none()
                    && !self.media.has_held_input()
                    && self.media.active()
                {
                    // No button was held. Drop this sample, never replay it;
                    // the next absolute coordinate can still be verified.
                    receipt.set("error", Json::from("move_skipped"));
                    receipt.set("blockReason", "move_skipped".into());
                    receipt.set("leaseId", Json::from(active.lease.as_deref().unwrap()));
                }
                if receipt.get("error").is_none() {
                    let error = result.as_ref().unwrap_err();
                    let reason = if let Some(reason) = self.backend.input_block() {
                        reason
                    } else if let Some(reason) = self.backend.target_block(active.window) {
                        reason
                    } else if let visibility @ ("protected" | "hidden" | "minimized" | "destroyed"
                    | "display_changed") = self.backend.target_visibility(active.window)
                    {
                        visibility
                    } else if self.backend.target_focus(active.window) == Some(false) {
                        "focus_lost"
                    } else if error.kind() == ErrorKind::WouldBlock {
                        "occluded"
                    } else {
                        "input_retry"
                    };
                    receipt.set("error", wire_error(reason));
                    self.revoke_input(reason);
                    BlockReason::from_code(reason).publish(&mut receipt);
                    receipt.set("state", "VIEWING".into());
                }
                receipt.set("type", Json::from("rejected"));
                receipt.set("seq", Json::Int(request as i64));
                return Ok(receipt);
            }
            if kind == "wheel" || (kind == "move" && active.gesture.is_some()) {
                active.note_scroll(now, self.waiting);
            }
        }
        receipt.set("seq", Json::Int(active.sequence as i64));
        receipt.set("leaseId", Json::from(active.lease.as_deref().unwrap()));
        if receipt.str_at("type") == Some("panel_pending") {
            return Ok(receipt);
        }
        receipt.set("type", Json::from("ack"));
        if matches!(kind, "move" | "mouse_up") {
            active.sample_pointer(self.backend.as_ref(), &mut receipt);
        }
        if trigger
            && active.phone
            && active.media_epoch != 0
            && !active.window.is_display()
            && self.authority.negotiated
            && !active.local_takeover
            && physical == self.backend.physical_generation()
            && self.backend.input_block().is_none()
        {
            let (source, epoch) = (active.window, active.proof.session_epoch);
            self.follow.arm(source, epoch, physical, self.now());
        }
        Ok(receipt)
    }

    fn check_deadline(&mut self, now: u64) -> io::Result<()> {
        let Some(active) = &mut self.active else {
            return Ok(());
        };
        // A silent pool returns WouldBlock promptly. A worker that never
        // returns is a different condition and cannot vouch for a static paint.
        if active.media_epoch != 0
            && self.waiting
            && self.capture_started.is_some_and(|started| {
                now.saturating_sub(started) >= crate::remote_media::MAX_AGE_US
            })
        {
            active.capture_reset = active.capture_reset.saturating_add(1);
            active.recent_paints.clear();
            self.capture_started = Some(now);
            // A retired receiver cannot publish late pixels. Keep at most one
            // blocked thread alongside the current capture thread.
            if self.stalled_gate.strong_count() == 0 {
                self.stalled_gate = Arc::downgrade(&self.worker_gate);
                self.release_capture("stalled");
                self.worker_gate = Arc::default();
            }
            self.record("capture", "stalled", None);
            // Losing the worker cannot retire a pinned scene. The control
            // probe still verifies the foreground and the native map.
            if self.authority.negotiated {
                self.delivery_timeout(now);
            } else {
                self.suspend_media("capture_wait", now);
            }
            return Ok(());
        }
        let oldest = active.prior.front().map(|entry| entry.2).or(active.sent_at);
        // Allow one full slow mobile round trip for a completed paint.
        // Partial writes and capture submission still use the short media deadline.
        let budget = if active.media_epoch != 0 && self.viewer.status_enabled {
            3_000_000
        } else {
            1_500_000
        };
        let timed_out = oldest.is_some_and(|sent| now.saturating_sub(sent) >= budget);
        let fragment_expired = active.fragments.is_some()
            && active.delivered.is_some_and(|(_, sampled)| {
                now.saturating_sub(sampled) >= crate::remote_media::MAX_AGE_US
            });
        if timed_out || fragment_expired {
            if !active.phone {
                self.stop();
                if let Some(frames) = self.frames.take() {
                    frames.revoke();
                }
                return Err(ErrorKind::TimedOut.into());
            }
            self.delivery_timeout(now);
        }
        Ok(())
    }

    fn delivery_timeout(&mut self, now: u64) {
        let keep = self.authority.negotiated
            && self
                .active
                .as_ref()
                .is_some_and(|a| a.claimable_frame(None, now));
        if let Some(a) = self.active.as_mut() {
            a.delivery.timeouts += 1;
        }
        self.drop_pending_media(now, false);
        if !keep {
            self.revoke_input("stale_frame");
        }
    }

    fn drop_pending_media(&mut self, now: u64, finish_submitted: bool) {
        let Some(active) = &mut self.active else {
            return;
        };
        if finish_submitted {
            self.delivery_generation.discard_unsubmitted();
        } else {
            self.delivery_generation.invalidate();
        }
        active.discarded_through = active.proof.seq.saturating_sub(1);
        active.prior.clear();
        active.fragments = None;
        active.sending_final = false;
        active.deferred_paint = None;
        active.sent_at = None;
        active.delivered = None;
        active.visual_only.clear();
        active.written = false;
        active.draining = false;
        active.tier = Tier::Low;
        active.scroll_until = 0;
        active.next_at = now + 125_000;
        self.media.discard_pending();
    }

    fn phone_painted(&mut self, receipt: PaintReceipt) -> io::Result<()> {
        let Some(active) = &mut self.active else {
            return Ok(());
        };
        let PaintReceipt {
            ack,
            action,
            received,
        } = receipt;
        let prior = active.prior.front().copied();
        let (proof, sampled, sent) = if let Some(front) = prior {
            front
        } else {
            let (proof, sampled) = active.delivered.ok_or(ErrorKind::InvalidData)?;
            if !active.written {
                // A paint on the control socket can race completion of the final
                // media write. Only use it after the transport accepts that write.
                if active.sending_final && ack == proof.seq && active.deferred_paint.is_none() {
                    active.deferred_paint = Some(receipt);
                    return Ok(());
                }
                return Err(ErrorKind::InvalidData.into());
            }
            (
                proof,
                sampled,
                active.sent_at.ok_or(ErrorKind::InvalidData)?,
            )
        };
        if ack != proof.seq {
            return Err(ErrorKind::InvalidData.into());
        }
        if prior.is_some() {
            active.prior.pop_front();
        } else {
            active.sent_at = None;
        }
        if action.is_some() || active.draining {
            if action == Some("jpeg") {
                active.annex = None;
            }
            // Drain already submitted deltas without accepting them as presented.
            active.draining = active.sent_at.is_some();
            if !active.draining {
                active.delivered = active.presented;
            }
            self.media.discard_pending();
        } else {
            let visual_only = active.visual_only.contains(&proof);
            active
                .visual_only
                .retain(|candidate| candidate.seq > proof.seq);
            if !self.media.presented_sample(proof, !visual_only) {
                return Err(ErrorKind::InvalidData.into());
            }
            active.presented = Some((proof, sampled));
            active.presented_visual_only = visual_only;
            if visual_only {
                active.recent_paints.clear();
            } else if proof.seq > active.blocked_through
                && active
                    .input_resume_after
                    .is_none_or(|floor| sampled >= floor)
            {
                if self.authority.negotiated {
                    if self.backend.pin_scene(proof) {
                        self.authority.scene_rev += 1;
                        self.status_seq += 1;
                        active.binding.baseline = None;
                        active.recent_paints.clear();
                    }
                    active.binding.baseline.get_or_insert(proof);
                }
                if active.recent_paints.len() == 64 {
                    active.recent_paints.pop_front();
                }
                active.recent_paints.push_back(proof.seq);
            }
        }
        let lag = (received.saturating_sub(sent) / 1000) as u32;
        active.tier = self.media.phone_quality(received, lag);
        self.record("painted", action.unwrap_or("ack"), None);
        Ok(())
    }

    fn revoke_input(&mut self, reason: &'static str) {
        if matches!(
            reason,
            "local_input" | "media_paused" | "view_only" | "protected"
        ) {
            self.follow.cancel();
        }
        let Some(active) = &mut self.active else {
            return;
        };
        if active.input_paused != Some(reason)
            || active.lease.is_some()
            || active.activation.is_some()
        {
            self.record("pause", reason, None);
        }
        let active = self.active.as_mut().unwrap();
        if let Some(claim) = active
            .activation
            .as_ref()
            .and_then(|a| a.receipt.int_at("claim_id"))
        {
            active.owner_claim = Some(claim as u64);
        }
        if active.binding.baseline.is_some() {
            self.authority.scene_rev += 1;
        }
        let release = active.lease.take().is_some()
            || !active.phone
            || matches!(reason, "disconnected" | "switching");
        active.gesture = None;
        active.scroll_until = 0;
        active.scroll_from = 0;
        #[cfg(windows)]
        {
            active.panel_action = None;
        }
        active.mark_input_paused(reason);
        self.backend.clear_focus();
        if release && !self.closing.load(Ordering::Acquire) {
            if self.media.release_input().is_err() {
                self.cleanup_retry_at = self.now().saturating_add(250_000);
                self.active.as_mut().unwrap().input_paused = Some("cleanup_pending");
                self.record("cleanup", "cleanup_pending", None);
            }
            self.trace("authority_revoke", reason);
        }
    }

    fn released(&mut self, mut receipt: Json, now: u64) -> Json {
        self.revoke_input("capture_wait");
        if self.media.cleanup_remaining() != 0 {
            receipt.set("type", "rejected".into());
            receipt.set("error", "cleanup_pending".into());
            BlockReason::CleanupPending.publish(&mut receipt);
        } else {
            if let Some(active) = &mut self.active {
                active.input_resume_after = Some(now.saturating_add(1));
                active.next_at = now;
            }
            receipt.set("type", "released".into());
        }
        receipt.set("left", false.into());
        receipt.set("state", "VIEWING".into());
        receipt
    }

    fn pump(&mut self, now: u64) -> io::Result<()> {
        self.check_deadline(now)?;
        if !self.permitted() {
            if self.paused() || !(self.desktop_available)() {
                self.target_status(&mut response("targetStatus"), true, now);
            }
            return Err(ErrorKind::PermissionDenied.into());
        }
        self.refresh_target(now);
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        if self.viewer.paused
            || active.target_visibility != "ready"
            || active.resume == Some(ResumeMedia::Route)
        {
            return Ok(());
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(
                self.backend.clone(),
                self.worker_gate.clone(),
            )?);
        }
        let worker = self.worker.as_ref().unwrap();
        let mut submitted = false;
        match worker.frames.try_recv() {
            Ok(Captured {
                proof,
                annex,
                result,
                display_only,
                capture_fault,
                capture_reset,
            }) => {
                self.waiting = false;
                self.capture_started = None;
                if active.capture_reset == capture_reset
                    && active.proof == proof
                    && (annex.is_none() || annex == active.annex)
                {
                    if capture_fault {
                        if active.media_epoch != 0
                            && result.as_ref().is_err_and(|e| {
                                !matches!(
                                    e.kind(),
                                    ErrorKind::Interrupted
                                        | ErrorKind::NotFound
                                        | ErrorKind::FileTooLarge
                                )
                            })
                        {
                            self.suspend_media("capture_wait", now);
                            return Ok(());
                        }
                    }
                    match result {
                        Ok(frame) => {
                            // Do not displace a usable paint with a retained
                            // texture before or immediately after acquisition. The
                            // original paint stays valid until a real boundary.
                            if display_only && active.phone && active.claimable_frame(None, now) {
                                active.next_at = now.saturating_add(55_556);
                                return Ok(());
                            }
                            if display_only && active.visual_only.len() >= 16 {
                                // Never evict an outstanding non-authorizing proof.
                                active.next_at = now.saturating_add(125_000);
                                return Ok(());
                            }
                            if self.media.submit(frame, now) {
                                submitted = true;
                                if display_only {
                                    active.visual_only.push_back(proof);
                                }
                                let first = active.captured_at.is_none();
                                active.captured_at = Some(now);
                                if first {
                                    trace_binding(
                                        active,
                                        "first_frame",
                                        if display_only { "retained" } else { "captured" },
                                    );
                                }
                                active.proof.seq = active
                                    .proof
                                    .seq
                                    .checked_add(1)
                                    .ok_or(ErrorKind::InvalidData)?;
                            } else if active.phone && annex.is_some() {
                                // Never encode deltas against an unsent stale frame.
                                self.media.discard_queued();
                            }
                            self.health.reset(&());
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            // A new pool rarely has a frame on the opening poll.
                            if active.phone && active.delivered.is_none() {
                                active.next_at = now;
                            }
                        }
                        // The worker has dropped the old frame pool. Reopen
                        // this exact window and start a new reference chain.
                        Err(error)
                            if active.media_epoch != 0
                                && matches!(
                                    error.kind(),
                                    ErrorKind::NotFound | ErrorKind::FileTooLarge
                                ) =>
                        {
                            self.target_gone = Some(active.media_epoch);
                            self.status = Some(TargetStatus {
                                window: Some(active.window),
                                media_epoch: active.media_epoch,
                                generation: active.proof.session_epoch,
                                paused: self.viewer.paused,
                                view_only: self.viewer.view_only,
                                input_ready: false,
                                presented: None,
                                reason: if error.kind() == ErrorKind::FileTooLarge {
                                    "window_too_large"
                                } else if active.window.is_display() {
                                    "display_changed"
                                } else {
                                    "destroyed"
                                },
                            });
                            self.status_seq += 1;
                            self.stop();
                            return Ok(());
                        }
                        Err(error) if active.phone && error.kind() == ErrorKind::Interrupted => {
                            let target = WindowEntry {
                                id: active.window,
                                title: active.title.clone(),
                            };
                            let (annex, ordered, media_epoch) =
                                (active.annex, active.ordered, active.media_epoch);
                            let next_reset = active.capture_reset.saturating_add(1);
                            self.revoke_input("switching");
                            let proof = self.media.attach_view(target.id, now)?;
                            self.rebind(target, proof, now, true, annex, ordered, media_epoch);
                            if let Some(active) = &mut self.active {
                                active.capture_reset = next_reset;
                            }
                            return Ok(());
                        }
                        Err(_) if annex.is_some() => {
                            active.annex = None;
                            self.media.discard_queued();
                        }
                        Err(_) if active.media_epoch != 0 => {
                            self.health.failed((), now);
                            active.captured_at = None;
                            active.presented = None;
                            self.drop_pending_media(now, false);
                            self.revoke_input("capture_wait");
                            return Ok(());
                        }
                        Err(error) => {
                            self.health.failed((), now);
                            self.media.recover();
                            return Err(error);
                        }
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => return Err(ErrorKind::NotConnected.into()),
        }
        // Encode at most one
        // successor so a delayed ACK cannot exhaust the delta reference queue.
        let buffered = active.phone
            && active.sent_at.is_some()
            && active
                .delivered
                .is_some_and(|(p, _)| active.proof.seq.saturating_sub(p.seq) > 1);
        // Bootstrap JPEG must finish before a second capture. Otherwise
        // a queued JPEG can race the first hardware-decoded H.264 frame.
        let bootstrap = active.phone && active.annex.is_some() && active.presented.is_none();
        let scrolling = active.scrolling(now);
        if !self.waiting
            && !self.viewer.paused
            && active.target_visibility == "ready"
            && !active.capture_blocked(now, submitted)
            && !(bootstrap && (submitted || active.sent_at.is_some()))
            && !buffered
            && !active.draining
            && now >= active.next_at
            && self.health.available(&(), now)
        {
            let delay = if let Some(view) = active.viewport {
                view.interval(active.tier, active.annex.is_some(), scrolling)
            } else {
                match active.tier {
                    Tier::Medium | Tier::High if active.ordered && active.annex.is_some() => 33_333,
                    Tier::Low => 125_000,
                    Tier::Medium if active.phone => 55_556,
                    Tier::Medium => 80_000,
                    Tier::High => 55_556,
                }
            };
            // Absorb timer quantization without accumulating a catch-up burst.
            active.next_at = active
                .next_at
                .max(now.saturating_sub(10_000))
                .saturating_add(delay);
            if scrolling {
                active.next_at = active.next_at.min(active.scroll_until);
            }
            worker
                .requests
                .try_send(Request {
                    window: active.window,
                    capture_reset: active.capture_reset,
                    local_pointer: active.local_pointer,
                    proof: active.proof,
                    now,
                    idr: self.media.request_idr(now),
                    phone: active.phone,
                    annex: active.annex.filter(|_| active.presented.is_some()),
                    tier: active.tier,
                    media_epoch: active.media_epoch,
                    viewport: active.viewport,
                    // An activation needs an ordinary full paint, even for
                    // identical pixels. Never substitute a still or repeat.
                    require_sample: active.activation.is_some()
                        || active.input_resume_after.is_some() && active.input_paused.is_some(),
                    previous: active.presented.map(|(proof, _)| proof.seq),
                    scrolling,
                    route: self.frames.as_ref().map_or("none", |lease| lease.route()),
                    visibility_seq: self.viewer.visibility_seq.unwrap_or_default(),
                })
                .map_err(io::Error::other)?;
            self.waiting = true;
            self.capture_started = Some(now);
        }
        Ok(())
    }
}

impl MediaChannels {
    pub fn new(
        backend: impl MediaBackend + 'static,
        input: impl InputController + 'static,
    ) -> Self {
        Self::with_gate(
            backend,
            InputGuard::new(input),
            Arc::default(),
            || true,
            false,
        )
    }

    pub fn with_gates(
        backend: impl MediaBackend + 'static,
        input: impl InputController + 'static,
        paused: Arc<AtomicBool>,
        desktop_available: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        let desktop_available = Mutex::new(desktop_available);
        Self::with_gate(
            backend,
            InputGuard::new(input),
            paused,
            move || desktop_available.lock().is_ok_and(|probe| probe()),
            false,
        )
    }

    fn with_gate(
        backend: impl MediaBackend + 'static,
        input: InputGuard,
        pause: Arc<AtomicBool>,
        desktop_available: impl Fn() -> bool + Send + Sync + 'static,
        native_clock: bool,
    ) -> Self {
        let closing = Arc::new(AtomicBool::new(false));
        let delivery_generation = Arc::new(DeliveryGeneration::default());
        let input = Arc::new(Mutex::new(input));
        let continuity = Arc::new(crate::remote_continuity::Continuity::default());
        Self {
            state: Arc::new(Mutex::new(State {
                #[cfg(windows)]
                geometry: None,
                ratios: false,
                remote_ended: false,
                #[cfg(windows)]
                panel: None,
                media: RemoteMedia::with_input(input.clone()),
                backend: Arc::new(backend),
                worker: None,
                worker_gate: Arc::default(),
                stalled_gate: std::sync::Weak::new(),
                waiting: false,
                capture_started: None,
                control: None,
                frames: None,
                active: None,
                selection: None,
                follow: Default::default(),
                target_gone: None,
                selected_window: None,
                clock: Instant::now(),
                #[cfg(test)]
                test_now: None,
                health: EncoderHealth::default(),
                pause,
                closing: closing.clone(),
                desktop_available: Arc::new(desktop_available),
                native_clock,
                #[cfg(windows)]
                physical: None,
                viewer: Viewer::default(),
                host_instance: String::new(),
                notice_hub: Default::default(),
                status: None,
                status_authority: (None, None),
                authority: Default::default(),
                status_seq: 0,
                cleanup_retry_at: 0,
                diagnostics: Default::default(),
                delivery_generation: delivery_generation.clone(),
            })),
            input,
            closing,
            delivery_generation,
            continuity,
        }
    }

    #[cfg(windows)]
    pub(crate) fn native(
        pause: Arc<AtomicBool>,
        continuity: Arc<crate::remote_continuity::Continuity>,
    ) -> Self {
        let native = Native::default();
        let mut channels = Self::with_gate(
            native.clone(),
            InputGuard::native(native),
            pause,
            crate::mobile_ws::interactive_desktop,
            true,
        );
        channels.continuity = continuity;
        channels
    }

    #[cfg(windows)]
    pub(crate) fn with_geometry(self, store: Option<&crate::vault_store::Store>) -> Self {
        self.lock().geometry = store.map(crate::remote_geometry::wire::Wire::new);
        self
    }
    #[cfg(windows)]
    pub(crate) fn geometry(&self) -> Option<Arc<crate::remote_geometry::wire::Wire>> {
        let s = self.lock();
        if s.paused() || !(s.desktop_available)() {
            return None;
        }
        s.geometry.clone()
    }
    pub(crate) fn tray_catalogue(
        &self,
        shown: &[crate::remote_continuity::CatalogueIdentity],
        upgrades: &mut Option<std::sync::mpsc::Receiver<crate::remote_continuity::TrayImages>>,
    ) -> Vec<Json> {
        let backend = self.lock().backend.clone();
        self.continuity
            .tray_catalogue_with_identities(backend.as_ref(), shown, upgrades)
    }

    /// Local, read-only hook for an attached desktop debugger. Never exposed
    /// on a viewer, HTTP, relay or bridge command.
    pub fn remote_diagnostic_snapshot(&self) -> Vec<String> {
        let state = self.lock();
        state.diagnostics.snapshot(state.now())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.stop();
            state
        })
    }

    pub(crate) fn scrolling(&self) -> bool {
        let state = self.lock();
        state
            .active
            .as_ref()
            .is_some_and(|active| active.scrolling(state.now()))
    }

    pub(crate) fn revoke(&self) {
        let mut state = self.lock();
        state.revoke_channels();
        state.stop();
        #[cfg(windows)]
        if state.media.retry_cleanup().is_ok() {
            state.physical = None;
        }

        state.selected_window = None;
        state.selection = None;
        state.target_gone = None;
    }

    pub(crate) fn protect(&self) {
        let mut state = self.lock();
        let now = state.now();
        let mut status = response("pong");
        state.target_status(&mut status, true, now);
        status.set("mediaProtected", Json::Bool(true));
        if let Some((_, control)) = &state.control {
            let _ = control.close_status.set(status);
        }
        state.revoke_channels();
        state.release_capture("desktop_protected");
        state.stop();
        state.worker = None;
        state.waiting = false;
    }

    #[cfg(test)]
    pub(crate) fn test_hold(&self, held: &[Held]) -> (Connection, Connection, DeliveryPermit) {
        let control = self
            .connect("fixture", Arc::new(ChannelLease::new()), true)
            .unwrap();
        let frames = self
            .connect("fixture", Arc::new(ChannelLease::new()), false)
            .unwrap();
        let id = window_id(self.windows().unwrap()[0].id);
        let proof = frames.attach(&id, true, None).unwrap();
        let mut state = self.lock();
        let frame = Frame {
            proof,
            sample_qpc_us: 0,
            config_rev: 1,
            is_keyframe: true,
            payload: vec![1],
        };
        assert!(state.media.submit(frame, 0));
        state.media.next_frame(0).unwrap();
        assert!(state.media.presented(proof));
        for (seq, held) in held.iter().copied().enumerate() {
            state
                .media
                .input(
                    Input {
                        request_id: seq as u64 + 1,
                        lease_id: proof.session_epoch,
                        proof,
                    },
                    Event::Down(held),
                    0,
                    false,
                )
                .unwrap();
        }
        let now = state.now();
        let active = state.active.as_mut().unwrap();
        active.delivered = Some((proof, now));
        active.sent_at = Some(now);
        let permit = DeliveryPermit::new(
            self,
            &frames.lease,
            &state.delivery_generation,
            proof,
            None,
            true,
            Arc::default(),
        );
        (control, frames, permit)
    }

    #[cfg(test)]
    pub(crate) fn admission_stopped(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    pub(crate) fn stop_admission(&self) {
        let _submit = self.delivery_generation.lock();
        self.closing.store(true, Ordering::Release);
    }

    pub(crate) fn shutdown_input(&self, deadline: Instant) -> io::Result<()> {
        // Capture and carrier writes never own this mutex. Only an already
        // authorized input or cleanup can delay taking its ownership.
        self.input
            .lock()
            .map_err(|_| ErrorKind::PermissionDenied)?
            .shutdown(deadline)?;
        #[cfg(windows)]
        if let Some(wire) = self.lock().geometry.clone() {
            let report = wire
                .owner
                .shutdown(deadline, || {}, |_| crate::mobile_ws::interactive_desktop())
                .map_err(|_| ErrorKind::TimedOut)?;
            if report
                .iter()
                .any(|(_, r)| r.is_err() && !matches!(r, Err("manual_override" | "window_moved")))
            {
                return Err(ErrorKind::Other.into());
            }
        }
        Ok(())
    }

    pub(crate) fn revoke_expired(&self) {
        let mut state = self.lock();
        if state.closing.load(Ordering::Acquire) {
            return;
        }
        if state.paused() || !(state.desktop_available)() {
            if state.active.is_some() {
                let now = state.now();
                state.target_status(&mut response("pong"), true, now);
                state.stop();
            }
        } else {
            let now = state.now();
            state.refresh_target(now);
        }
        if state
            .control
            .as_ref()
            .is_some_and(|(_, lease)| !lease.live())
        {
            state.stop();
        } else if state.frames.as_ref().is_some_and(|lease| !lease.live()) {
            let now = state.now();
            state.end_frames(now);
        }
        let cleaned = if state.media.cleanup_remaining() == 0 {
            true
        } else if state.now() >= state.cleanup_retry_at
            && !state.paused()
            && (state.desktop_available)()
        {
            state.cleanup_retry_at = state.now().saturating_add(250_000);
            state.media.retry_cleanup().is_ok()
        } else {
            false
        };
        #[cfg(windows)]
        if cleaned
            && state
                .control
                .as_ref()
                .is_none_or(|(_, lease)| !lease.live())
        {
            state.disconnect_geometry();
            state.physical = None;
        }
        let _ = cleaned;
    }
    pub(crate) fn bind_host(&self, id: &str, notices: crate::remote_notices::SharedHub) {
        let mut state = self.lock();
        state.host_instance = id.to_owned();
        state.notice_hub = notices;
    }

    pub(crate) fn watching(&self) -> Option<(String, WindowId)> {
        let s = self.lock();
        let (owner, lease) = s.control.as_ref()?;
        if !s.control_live(lease)
            || s.remote_ended
            || s.viewer.paused
            || s.viewer.deadline.is_some_and(|end| s.now() >= end)
            || !s.frames.as_ref().is_some_and(|lease| lease.live())
        {
            return None;
        }
        Some((owner.clone(), s.active.as_ref()?.window))
    }

    pub(crate) fn notice_windows(&self) -> Vec<crate::remote_notices::Visible> {
        let backend = self.lock().backend.clone();
        let Ok(entries) = backend.windows() else {
            return vec![];
        };
        let (ids, _) = crate::mobile_http::catalog_rows(entries);
        let windows: Vec<_> = ids
            .into_iter()
            .map(|id| WindowEntry {
                id,
                title: String::new(),
            })
            .collect();
        backend
            .app_details(&windows)
            .into_iter()
            .filter(|(id, _, _)| {
                windows.iter().any(|w| w.id == *id) && backend.verify_target(*id).is_ok()
            })
            .map(|(window, app, _)| crate::remote_notices::Visible { window, app })
            .collect()
    }

    pub(crate) fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        let backend = self.lock().backend.clone();
        backend.windows()
    }

    #[cfg(test)]
    pub(crate) fn connect(
        &self,
        id: &str,
        lease: Arc<ChannelLease>,
        control: bool,
    ) -> io::Result<Connection> {
        self.connect_with_takeover(id, lease, control, false)
    }

    pub(crate) fn connect_with_takeover(
        &self,
        id: &str,
        lease: Arc<ChannelLease>,
        control: bool,
        takeover: bool,
    ) -> io::Result<Connection> {
        let mut state = self.lock();
        if !lease.live() || state.paused() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if control {
            if let Some((owner, previous)) = &state.control {
                if previous.live() && owner != id && !takeover {
                    return Err(io::Error::new(ErrorKind::AlreadyExists, "busy"));
                }
                // Fence both carriers while holding the same state lock as
                // input dispatch. Pending releases gate input across the handoff.
                if previous.live() && owner != id {
                    previous.taken_over.store(true, Ordering::Release);
                    state.release_capture("other_owner_takeover");
                } else {
                    state.trace("route_replaced", "same_owner_control");
                }
                state.revoke_channels();
                state.stop();
            }
            if let Some(frames) = state.frames.take() {
                frames.revoke();
            }
            state.stop();
            state.selection = None;
            state.target_gone = None;
            if state
                .selected_window
                .as_ref()
                .is_some_and(|(owner, _)| owner != id)
            {
                state.selected_window = None;
            }
            #[cfg(windows)]
            state.disconnect_geometry();
            state.follow = Default::default();
            state.authority.session_rev += 1;
            state.ratios = false;
            state.remote_ended = false;
            #[cfg(windows)]
            if let Some(wire) = &state.geometry {
                if !wire.connect(state.geometry_binding()) {
                    return Err(ErrorKind::PermissionDenied.into());
                }
            }
            state.authority.negotiated = false;
            state.viewer = Viewer::default();
            #[cfg(windows)]
            if state.native_clock && state.physical.is_none() {
                state.physical = Some(nx_win::in_process::input::physical::Observer::start());
            }
            state.control = Some((id.into(), lease.clone()));
        } else {
            if state.remote_ended
                || !state
                    .control
                    .as_ref()
                    .is_some_and(|(owner, lease)| owner == id && lease.live())
            {
                return Err(ErrorKind::PermissionDenied.into());
            }
            if state.frames.is_some() {
                state.trace("route_replaced", "same_owner_frames");
                let now = state.now();
                state.end_frames(now);
            }
            state.frames = Some(lease.clone());
        }
        Ok(Connection {
            hub: self.clone(),
            lease,
            control,
            notices: Mutex::default(),
        })
    }
}

fn geometry_action(kind: &str) -> bool {
    matches!(
        kind,
        "resize_window" | "apply_ratio" | "restore_window" | "save_app_ratio" | "delete_app_ratio"
    )
}

// A denial identifies the original request, never the current input owner.
// In particular, scene changes can reject a command before geometry dispatch.
fn scope_geometry_denial(message: &Json, reply: &mut Json) {
    let action = message.str_at("type").unwrap_or_default();
    if !geometry_action(action) {
        return;
    }
    reply.set("action", action.into());
    for (key, limit) in [("windowId", 128), ("leaseId", 64)] {
        if let Some(value) = message
            .str_at(key)
            .filter(|s| !s.is_empty() && s.len() <= limit)
        {
            reply.set(key, value.into());
        }
    }
    if let Some(seq) = message.int_at("seq") {
        reply.set("seq", Json::Int(seq));
    }
}

pub(crate) fn rejected(message: &Json, reason: &'static str) -> Json {
    let mut reply = response("rejected");
    reply.set("error", reason.into());
    for field in [
        "claim_id",
        "epoch",
        "generation",
        "protection",
        "media_epoch",
        "seq",
    ] {
        if let Some(value) = message.int_at(field) {
            reply.set(field, Json::Int(value));
        }
    }
    scope_geometry_denial(message, &mut reply);
    reply
}

pub(crate) struct Connection {
    hub: MediaChannels,
    lease: Arc<ChannelLease>,
    control: bool,
    notices: Mutex<Option<Arc<crate::remote_continuity::WebInbox>>>,
}

impl Connection {
    pub(crate) fn catalogue(&self, request: &Json) -> Option<bool> {
        let mut s = self.hub.lock();
        if !self.control || !s.control_live(&self.lease) || s.remote_ended {
            return None;
        }
        s.ratios |= request.bool_at("ratioV1") == Some(true);
        Some(s.ratios)
    }
    pub(crate) fn uses_notice_feed(&self) -> bool {
        let state = self.hub.lock();
        state.viewer.notice_feed
            || state.control.as_ref().is_some_and(|(owner, _)| {
                state
                    .notice_hub
                    .lock()
                    .map_or(true, |h| h.subscribed(owner))
            })
    }

    pub(crate) fn pending_notification(&self) -> Option<Json> {
        if !self.control || self.uses_notice_feed() {
            *self.notices.lock().ok()? = None;
            return None;
        }

        let (backend, hub) = {
            let state = self.hub.lock();
            if !state.control_live(&self.lease)
                || state.viewer.paused
                || state.viewer.deadline.is_some_and(|at| state.now() >= at)
            {
                *self.notices.lock().ok()? = None;
                return None;
            }
            (state.backend.clone(), state.notice_hub.clone())
        };
        let notice = crate::remote_continuity::WebInbox::take(
            &mut *self.notices.lock().ok()?,
            &hub,
            &self.hub.continuity,
            backend.as_ref(),
        )?;
        (!self.uses_notice_feed() && self.hub.lock().control_live(&self.lease)).then_some(notice)
    }

    pub(crate) fn viewer_hello(&self, hello: &Json) {
        if !self.control {
            return;
        }
        let mut state = self.hub.lock();
        if state
            .control
            .as_ref()
            .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
        {
            state.viewer.notice_feed = hello.bool_at("noticeFeedV1") == Some(true)
                || hello
                    .get("capabilities")
                    .and_then(|c| c.bool_at("noticeFeedV1"))
                    == Some(true);
            state.viewer.status_enabled = hello.str_at("continuity") == Some("v1");
            state.authority.negotiated =
                state.viewer.status_enabled && hello.str_at("authority") == Some("scene-v1");
            state.viewer.view_only = hello.bool_at("viewOnly") == Some(true);
            if let Some(seq) = hello
                .int_at("visibilitySeq")
                .and_then(|seq| u64::try_from(seq).ok())
            {
                let now = state.now();
                state.viewer_visibility(seq, hello.bool_at("visible") == Some(false), now);
            }
        }
    }

    pub(crate) fn pending_status(&self) -> Option<Json> {
        if !self.control {
            return None;
        }
        let mut state = self.hub.lock();
        let activating = state
            .active
            .as_ref()
            .is_some_and(|active| active.activation.is_some());
        if !state.viewer.status_enabled && !activating {
            return None;
        }
        if !self.lease.live()
            || !state
                .control
                .as_ref()
                .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
        {
            return None;
        }
        let now = state.now();
        let protected = state.paused() || !(state.desktop_available)();
        if !protected && activating {
            let selection_only = state
                .active
                .as_ref()
                .and_then(|a| a.activation.as_ref())
                .is_some_and(|a| a.selection_only);
            if let Ok(Some(mut receipt)) =
                state.input_authorized(&self.lease, |state, now| state.poll_activation(now))
            {
                if selection_only {
                    // A selection has no claim_id. Report a failed asynchronous
                    // raise against its media binding instead of a fictitious claim.
                    receipt.set("type", "targetStatus".into());
                    state.target_status(&mut receipt, false, now);
                }
                return Some(receipt);
            }
        }
        if !state.viewer.status_enabled && !protected {
            return None;
        }
        if !protected {
            state.refresh_target(now);
        }
        let mut reply = response("targetStatus");
        state.target_status(&mut reply, protected, now);
        if protected {
            state.stop();
            reply.set("mediaProtected", Json::Bool(true));
        } else if let Some(epoch) = state.target_gone {
            reply.set("targetGone", Json::Int(epoch as i64));
        }
        if state.viewer.status_sent == Some(state.status_seq) {
            return None;
        }
        state.viewer.status_sent = Some(state.status_seq);
        Some(reply)
    }

    pub(crate) fn scrolling(&self) -> bool {
        self.hub.scrolling()
    }

    pub(crate) fn has_pending_fragments(&self) -> bool {
        let state = self.hub.lock();
        state
            .frames
            .as_ref()
            .is_some_and(|frames| Arc::ptr_eq(frames, &self.lease))
            && state
                .active
                .as_ref()
                .is_some_and(|active| active.fragments.is_some())
    }

    pub(crate) fn attach_phone(
        &self,
        hello: &Json,
        annex: Option<AnnexMode>,
        ordered: bool,
    ) -> io::Result<Proof> {
        let media_epoch = match hello.get("media_epoch") {
            Some(_) => media_epoch(hello)?,
            None => 0,
        };
        self.attach_target(
            hello.str_at("windowId").ok_or(ErrorKind::InvalidData)?,
            true,
            annex,
            ordered,
            media_epoch,
            media_epoch != 0
                && hello.str_at("pointer") == Some("overlay-v1")
                && hello.str_at("cursor") == Some("cursor-v1"),
            hello
                .get("viewport")
                .and_then(Viewport::parse)
                .filter(|_| hello.str_at("mediaFragments") == Some("frame-v1") && media_epoch != 0),
            hello.str_at("paintWindow") == Some("ordered-v1"),
            (hello.bool_at("activate") == Some(true)).then_some(hello),
        )
    }

    pub(crate) fn attach(
        &self,
        id: &str,
        phone: bool,
        annex: Option<AnnexMode>,
    ) -> io::Result<Proof> {
        self.attach_target(id, phone, annex, false, 0, false, None, false, None)
    }

    fn attach_target(
        &self,
        id: &str,
        phone: bool,
        annex: Option<AnnexMode>,
        ordered: bool,
        media_epoch: u64,
        local_pointer: bool,
        viewport: Option<Viewport>,
        paint_window: bool,
        selection: Option<&Json>,
    ) -> io::Result<Proof> {
        let listed = self
            .hub
            .windows()
            .unwrap_or_default()
            .into_iter()
            .find(|entry| window_id(entry.id) == id);
        let mut state = self.hub.lock();
        if !self.lease.live() || self.control || !state.permitted() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if selection.is_some_and(|msg| {
            !state.current_selection(msg)
                || listed.is_none()
                || state
                    .frames
                    .as_ref()
                    .is_none_or(|lease| !Arc::ptr_eq(lease, &self.lease))
        }) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let target = listed
            .or_else(|| {
                let (_, previous) = state.selected_window.as_ref()?;
                (media_epoch != 0 && !previous.id.is_display() && window_id(previous.id) == id)
                    .then(|| WindowEntry {
                        id: previous.id,
                        title: previous.title.clone(),
                    })
            })
            .ok_or(ErrorKind::NotFound)?;
        if target.id.is_display() && (!phone || media_epoch == 0 || viewport.is_none()) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let now = state.now();
        state.retire_parked_capture(now);
        if let Some(active) = state.active.as_ref().filter(|active| {
            active.resume == Some(ResumeMedia::Route)
                && active.window == target.id
                && media_epoch >= active.media_epoch
                && active.phone == phone
                && active.local_pointer == local_pointer
        }) {
            state.backend.verify_target(target.id)?;
            let proof = active.proof;
            let active = state.active.as_mut().unwrap();
            active.resume = Some(ResumeMedia::Frame);
            active.delivery.stream_rev += 1;
            active.media_epoch = media_epoch;
            active.annex = annex;
            active.ordered = ordered;
            active.viewport = viewport;
            active.paint_window = paint_window && ordered && viewport.is_some();
            active.next_at = 0;
            active.route_park_until = None;
            return Ok(proof);
        }
        if media_epoch != 0
            && state
                .selection
                .as_ref()
                .is_some_and(|s| media_epoch <= s.epoch)
        {
            return Err(ErrorKind::InvalidData.into());
        }
        if state.worker.is_none() {
            state.worker = Some(Worker::start(
                state.backend.clone(),
                state.worker_gate.clone(),
            )?);
        }
        // A different or first phone binding is a window choice. Reattaching
        // the same target after losing a carrier must not raise the window again.
        let phone_selection = phone
            && media_epoch != 0
            && state
                .selected_window
                .as_ref()
                .is_none_or(|(_, previous)| previous.id != target.id);
        state.revoke_input("switching");
        let proof = if state.active.as_ref().is_some_and(|active| !active.phone) && !phone {
            match state.media.switch_target(target.id, now) {
                Ok(proof) => proof,
                Err(error) => {
                    state.stop();
                    return Err(error);
                }
            }
        } else {
            state.media.attach_view(target.id, now)?
        };
        state.rebind(target, proof, now, phone, annex, ordered, media_epoch);
        let active = state.active.as_mut().unwrap();
        active.viewport = viewport;
        active.paint_window = paint_window && ordered && viewport.is_some();
        active.local_pointer = local_pointer;
        if phone_selection && selection.is_some() && !active.window.is_display() {
            let owner = state.control.as_ref().unwrap().1.clone();
            state.input_authorized(&owner, |state, now| {
                let mut status = response("targetStatus");
                state.raise_selection(now, &mut status)?;
                if let Some(reason) = status.str_at("blockReason") {
                    state.revoke_input(diagnostics::code(reason));
                }
                Ok(())
            })?;
            owner.notify();
        } else if phone_selection {
            state.restore_selected_window(now);
        }
        Ok(proof)
    }

    fn select_target(&self, message: &Json) -> io::Result<Option<Json>> {
        let epoch = media_epoch(message)?;
        let request_id = message
            .str_at("request_id")
            .filter(|id| !id.is_empty() && id.len() <= 64)
            .ok_or(ErrorKind::InvalidData)?;
        let id = message.str_at("windowId").ok_or(ErrorKind::InvalidData)?;
        let target = parse_window_id(id);
        let backend = self.hub.lock().backend.clone();
        let listed = target.and_then(|target| {
            backend
                .windows()
                .ok()?
                .into_iter()
                .find(|entry| entry.id == target)
        });
        let destroyed = listed.is_none()
            && target.is_some_and(|target| {
                backend
                    .verify_target(target)
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            });
        let mut state = self.hub.lock();
        if !state
            .control
            .as_ref()
            .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
            || !self.lease.live()
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let protected = state.paused() || !(state.desktop_available)();
        if protected {
            let mut reply = response("targetSelected");
            reply.set("request_id", request_id.into());
            reply.set("media_epoch", Json::Int(epoch as i64));
            reply.set("error", "protected".into());
            let now = state.now();
            state.target_status(&mut reply, true, now);
            state.stop();
            return Ok(Some(reply));
        }
        if let Some(previous) = &state.selection {
            if epoch <= previous.epoch {
                if epoch != previous.epoch
                    || request_id != previous.request_id
                    || id != previous.target
                {
                    return Ok(None);
                }
                if previous.reply.str_at("error") != Some("target_pending") {
                    return Ok(Some(state.selection_reply(previous.reply.clone())));
                }
            }
        }
        let mut reply = Json::object([
            ("type", Json::from("targetSelected")),
            ("media_epoch", Json::Int(epoch as i64)),
            ("request_id", Json::from(request_id)),
            ("windowId", Json::from(id)),
        ]);
        if !protected && state.frames.as_ref().is_none_or(|frames| !frames.live()) {
            reply.set("error", "target_pending".into());
            return Ok(Some(state.selection_reply(reply)));
        }
        let automatic = message.contains_key("followSeq");
        if automatic && !state.accepts_follow(message, target) {
            reply.set("error", "follow_cancelled".into());
            return Ok(Some(state.selection_reply(reply)));
        }
        // Destruction retires capture immediately. Only the negotiated carrier
        // settings survive, so a verified return can still use selectTarget.
        let gone = state.follow.gone;
        let (annex, ordered) = if let Some(active) = &state.active {
            if active.media_epoch == 0 || epoch <= active.media_epoch {
                return Ok(None);
            }
            if target.is_some_and(|id| id.is_display())
                && (!active.phone || active.viewport.is_none())
            {
                reply.set("error", "target_invalid".into());
                return Ok(Some(state.selection_reply(reply)));
            }
            (active.annex, active.ordered)
        } else if let Some(route) = gone.filter(|_| {
            state.target_gone.is_some_and(|e| epoch > e)
                && (automatic || message.bool_at("jumpBack") == Some(true))
                && target.is_some_and(|id| !id.is_display())
        }) {
            (route.annex, route.ordered)
        } else {
            let error = if protected {
                "capture_unavailable"
            } else if target.is_none() {
                "target_invalid"
            } else if destroyed {
                "target_gone"
            } else if state.target_gone.is_some() {
                "capture_unavailable"
            } else {
                // The initial frame channel might still be attaching.
                "target_pending"
            };
            reply.set("error", error.into());
            return Ok(Some(state.selection_reply(reply)));
        };
        if message.bool_at("activate") == Some(true) && !state.current_selection(message) {
            reply.set("error", "target_invalid".into());
            return Ok(Some(state.selection_reply(reply)));
        }
        if gone.is_some() && state.worker.is_none() && listed.is_some() {
            state.worker = Some(Worker::start(
                state.backend.clone(),
                state.worker_gate.clone(),
            )?);
        }
        state.revoke_input("switching");
        let now = state.now();
        match listed {
            Some(target) => match state.media.attach_view(target.id, now) {
                Ok(proof) => {
                    let raise =
                        message.bool_at("activate") == Some(true) && !target.id.is_display();
                    state.follow.selected(message, target.id);
                    state.rebind(target, proof, now, true, annex, ordered, epoch);
                    if let Some(route) = gone {
                        let active = state.active.as_mut().unwrap();
                        active.viewport = route.viewport;
                        active.local_pointer = route.local_pointer;
                        active.paint_window = route.paint_window;
                    }
                    if automatic {
                        reply.set("activationHandled", true.into());
                    } else if raise {
                        state.input_authorized(&self.lease, |state, now| {
                            state.raise_selection(now, &mut reply)
                        })?;
                    } else {
                        state.restore_selected_window(now);
                    }
                    reply.set("epoch", Json::Int(proof.session_epoch as i64));
                    reply.set("captureRecovery", Json::Bool(true));
                    reply.set(
                        "capture_reset",
                        Json::Int(state.active.as_ref().map_or(0, |a| a.capture_reset as i64)),
                    );
                }
                Err(_) => {
                    state.stop();
                    reply.set("error", Json::from("capture_unavailable"));
                }
            },
            None => reply.set(
                "error",
                Json::from(if target.is_none() {
                    "target_invalid"
                } else if destroyed {
                    "target_gone"
                } else {
                    "target_pending"
                }),
            ),
        };
        if reply.get("error").is_none() {
            if let Some(block) = state.permission(target, false, now) {
                block.publish(&mut reply);
            }
        }
        state.selection = Some(Selection {
            epoch,
            request_id: request_id.into(),
            target: id.into(),
            reply: reply.clone(),
        });
        Ok(Some(state.selection_reply(reply)))
    }

    fn command(&self, message: &Json) -> io::Result<bool> {
        if !self.lease.live() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let mut state = self.hub.lock();
        if !state.permitted() {
            state.stop();
            return Err(ErrorKind::PermissionDenied.into());
        }
        let now = state.now();
        state.check_deadline(now)?;
        if self.control {
            let input = Input {
                request_id: number(message, "seq")?,
                lease_id: number(message, "lease")?,
                proof: proof(message)?,
            };
            state.input_authorized(&self.lease, |state, now| {
                state.refresh_target(now);
                if state.viewer.view_only
                    || state.viewer.paused
                    || state
                        .permission(state.active.as_ref().map(|a| a.window), false, now)
                        .is_some()
                    || state
                        .active
                        .as_ref()
                        .is_none_or(|active| active.target_visibility != "ready")
                {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                check_input_channels(&state.control, &state.frames)?;
                state
                    .media
                    .channel_input(input, event(message)?, now, false, false, || {
                        check_input_channels(&state.control, &state.frames)
                    })
            })?;
            return Ok(true);
        }
        let ack = proof(message)?;
        if state.active.as_ref().is_some_and(|active| {
            ack.session_epoch < active.proof.session_epoch
                && ack.target_rev < active.proof.target_rev
        }) {
            return Ok(false);
        }
        if !state.active.as_ref().is_some_and(|active| active.written)
            || !state.media.presented(ack)
        {
            return Err(ErrorKind::InvalidData.into());
        }
        let active = state.active.as_mut().ok_or(ErrorKind::NotConnected)?;
        let lag = ((now.saturating_sub(active.sent_at.take().unwrap_or(now))) / 1000) as u32;
        let tier = state.media.quality(now, lag, lag);
        state.active.as_mut().ok_or(ErrorKind::NotConnected)?.tier = tier;
        if message.str_at("video") == Some("idr") {
            state.revoke_input("capture_wait");
            state.media.recover_view();
        }
        Ok(true)
    }

    #[cfg(test)]
    fn ordered_frames(&self) -> io::Result<()> {
        let mut state = self.hub.lock();
        if self.control
            || !state
                .frames
                .as_ref()
                .is_some_and(|f| Arc::ptr_eq(f, &self.lease))
            || !state.permitted()
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        state
            .active
            .as_mut()
            .ok_or(ErrorKind::NotConnected)?
            .ordered = true;
        Ok(())
    }

    pub(crate) fn reply(&self, message: &Json) -> io::Result<Option<Json>> {
        let mut result = self.handle_message(message);
        // Inline denials may also carry state transitions such as VIEWING.
        if let Ok(Some(reply)) = &mut result {
            if reply.str_at("type") == Some("rejected") {
                scope_geometry_denial(message, reply);
            }
        }
        let presented = message.str_at("type") == Some("presented");
        let claim = presented || message.str_at("type") == Some("acquire");
        let reply = result.as_mut().ok().and_then(Option::as_mut);
        if self.control
            && (claim
                || reply
                    .as_ref()
                    .is_some_and(|r| r.str_at("type") == Some("rejected")))
        {
            let mut state = self.hub.lock();
            let mut code = "pending";
            if let Some(reply) = reply {
                if claim && matches!(reply.str_at("type"), Some("focus" | "rejected")) {
                    state.claim_denial(reply);
                }
                code = diagnostics::code(
                    reply
                        .str_at("error")
                        .or_else(|| reply.str_at("type"))
                        .unwrap_or(""),
                );
            }
            let stage = if presented {
                "presented"
            } else if message.bool_at("activate") == Some(true) {
                "activate"
            } else if message.bool_at("refresh") == Some(true) {
                "refresh"
            } else {
                "control"
            };
            state.record_request(
                stage,
                code,
                message.int_at("claim_id"),
                message.int_at("frameId"),
            );
        }
        result
    }

    pub(crate) fn rejection(&self, message: &Json, error: io::Error) -> Json {
        let mut state = self.hub.lock();
        let reason = if !self.lease.live()
            || (!state.authority.negotiated && state.frames.as_ref().is_none_or(|f| !f.live()))
        {
            "disconnected"
        } else if state.paused() || !(state.desktop_available)() {
            "protected"
        } else if state.viewer.view_only {
            "read_only"
        } else if state.viewer.paused {
            "media_paused"
        } else {
            match error.kind() {
                ErrorKind::WouldBlock => "claim_pending",
                ErrorKind::InvalidData | ErrorKind::InvalidInput => "invalid_request",
                ErrorKind::NotConnected => "disconnected",
                ErrorKind::TimedOut => "stale_frame",
                _ if message.get("leaseId").is_some() => "lease_revoked",
                _ => "invalid_binding",
            }
        };
        state.record("denied", reason, message.int_at("claim_id"));
        let mut reply = rejected(message, reason);
        if matches!(message.str_at("type"), Some("acquire" | "presented")) {
            state.claim_denial(&mut reply);
        }
        if let Some(active) = &state.active {
            let id = window_id(active.window);
            if message.str_at("windowId") == Some(&id) {
                reply.set("windowId", id.as_str().into());
            }
        }
        reply
    }

    fn handle_message(&self, message: &Json) -> io::Result<Option<Json>> {
        let kind = message.str_at("type").unwrap_or("");
        if self.control {
            let mut s = self.hub.lock();
            #[cfg(windows)]
            if kind == "end_remote" {
                let request = message
                    .str_at("requestId")
                    .filter(|id| {
                        !id.is_empty()
                            && id.len() <= 64
                            && id
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    })
                    .ok_or(ErrorKind::InvalidData)?;
                if !s.ratios
                    || !s.control_live(&self.lease)
                    || s.viewer.view_only
                    || message.as_object().is_none_or(|r| r.len() != 2)
                {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                let wire = s.geometry.clone().ok_or(ErrorKind::Unsupported)?;
                s.remote_ended = true;
                s.stop();
                s.media.retry_cleanup()?;
                let slots = wire
                    .owner
                    .windows
                    .lock()
                    .map_err(|_| ErrorKind::Other)?
                    .slots();
                let owned = slots
                    .iter()
                    .any(|slot| slot.run(|w| Ok(w.owned().is_some())).unwrap_or(false));
                let end = wire
                    .owner
                    .clock
                    .lock()
                    .map_err(|_| ErrorKind::Other)?
                    .end_remote(s.geometry_binding(), request, owned, wire.now())
                    .map_err(|_| ErrorKind::InvalidData)?;
                return Ok(Some(Json::object([
                    ("type", "remote_ended".into()),
                    ("requestId", request.into()),
                    ("restore", end.wire().into()),
                ])));
            }
            if s.remote_ended {
                return Err(ErrorKind::PermissionDenied.into());
            }
        }
        if self.control && kind == "hold" {
            let mut state = self.hub.lock();
            if state.authority.negotiated && state.control_live(&self.lease) {
                let now = state.now();
                state.refresh_target(now);
                if let Some(a) = state.active.as_mut().filter(|a| {
                    a.lease.is_some()
                        && a.gesture.is_some()
                        && a.lease.as_deref() == message.str_at("leaseId")
                        && a.gesture.as_deref() == message.str_at("gestureId")
                }) {
                    a.binding.held_until = Some(now + 3_000_000);
                }
            }
            return Ok(None);
        }
        if self.control && kind == "presented" {
            let mut claim = message.clone();
            if !self.hub.lock().authority.negotiated
                || number(message, "baseFrame")? != number(message, "frameId")?
            {
                return Ok(Some(rejected(message, "invalid_binding")));
            }
            claim.set("type", "acquire".into());
            return self.handle_message(&claim);
        }
        if self.control && kind == "wakeTrayApp" {
            let id = message
                .str_at("id")
                .filter(|id| id.len() <= 64)
                .ok_or(ErrorKind::InvalidData)?;
            let backend = self.hub.lock().backend.clone();
            let hub = self.hub.clone();
            let lease = self.lease.clone();
            let active = move || {
                let state = hub.lock();
                state.control_live(&lease)
                    && !state.viewer.paused
                    && !state.viewer.view_only
                    && state
                        .viewer
                        .deadline
                        .is_none_or(|deadline| state.now() < deadline)
            };
            let reply = self
                .hub
                .continuity
                .wake_request(backend.as_ref(), id, message, active)
                .map_err(|_| ErrorKind::InvalidData)?;
            return Ok(Some(reply));
        }
        if self.control && kind == "selectTarget" {
            return self.select_target(message);
        }
        if self.control && kind == "recoverCapture" {
            let epoch = media_epoch(message)?;
            let reset = number(message, "capture_reset")?;
            let mut state = self.hub.lock();
            let now = state.now();
            if !state.control_live(&self.lease)
                || !state.permitted()
                || state.viewer.paused
                || state
                    .viewer
                    .deadline
                    .is_some_and(|deadline| now >= deadline)
            {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let Some(active) = state.active.as_mut() else {
                return Ok(None);
            };
            if active.media_epoch != epoch
                || active.capture_reset != reset
                || message.str_at("windowId") != Some(window_id(active.window).as_str())
                || (message.get("epoch").is_some()
                    && number(message, "epoch")? != active.proof.session_epoch)
                || active
                    .last_recovery
                    .is_some_and(|at| now.saturating_sub(at) < 1_000_000)
            {
                return Ok(None);
            }
            // An image without a grant can request a fresh sample. Never
            // activate a window or reset a usable lease for a delayed probe.
            if message.bool_at("proofWait") == Some(true) {
                let window = active.window;
                if active.lease.is_some()
                    || active.activation.is_some()
                    || active.local_takeover
                    || message.int_at("epoch") != Some(active.proof.session_epoch as i64)
                    || active.target_visibility != "ready"
                    || !state.authority.negotiated
                    || state.viewer.view_only
                    || state.backend.input_block().is_some()
                    || state.backend.target_focus(window) == Some(false)
                    || state.backend.target_block(window).is_some()
                    || message
                        .int_at("sceneRev")
                        .is_some_and(|rev| rev != state.authority.scene_rev as i64)
                {
                    return Ok(None);
                }
                let active = state.active.as_mut().unwrap();
                active.last_recovery = Some(now);
                if message.bool_at("reopen") == Some(true) {
                    active.capture_reset = active.capture_reset.saturating_add(1);
                }
                active.mark_input_paused("capture_wait");
                active.input_resume_after = Some(now.saturating_add(1));
                active.next_at = now;
                state.media.recover_view();
                return Ok(None);
            }
            active.last_recovery = Some(now);
            if state.authority.negotiated
                && state
                    .active
                    .as_ref()
                    .is_some_and(|a| a.claimable_frame(None, now))
            {
                state.drop_pending_media(now, false);
                return Ok(None);
            }
            let active = state.active.as_mut().unwrap();
            if message.bool_at("reopen") == Some(true) {
                active.capture_reset = active.capture_reset.saturating_add(1);
                active.recent_paints.clear();
                state.suspend_media("capture_wait", now);
            } else {
                active.next_at = now;
                state.revoke_input("capture_wait");
                state.media.recover_view();
            }
            return Ok(None);
        }
        if self.control && kind == "viewport" {
            let epoch = media_epoch(message)?;
            let Some(view) = message.get("viewport").and_then(Viewport::parse) else {
                return Ok(None);
            };
            let mut state = self.hub.lock();
            if self.lease.live()
                && state.permitted()
                && state
                    .control
                    .as_ref()
                    .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
            {
                if let Some(active) = state
                    .active
                    .as_mut()
                    .filter(|active| active.media_epoch == epoch)
                {
                    if active
                        .viewport
                        .is_some_and(|previous| view.revision > previous.revision)
                    {
                        active.viewport = Some(view);
                        active.next_at = 0;
                    }
                }
            }
            return Ok(None);
        }
        if self.control && matches!(kind, "ping" | "windows" | "hideWindows") {
            let mut reply = response("pong");
            let mut state = self.hub.lock();
            if !self.lease.live() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let now = state.now();
            let protected = state.paused() || !(state.desktop_available)();
            if protected {
                state.target_status(&mut reply, true, now);
                state.stop();
                reply.set("mediaProtected", Json::Bool(true));
            } else {
                if message
                    .int_at("visibilitySeq")
                    .and_then(|seq| u64::try_from(seq).ok())
                    .is_some_and(|seq| state.viewer.visibility_seq == Some(seq))
                    && message.bool_at("visible") == Some(true)
                    && !state.viewer.paused
                    && state.viewer.deadline.is_some_and(|at| now < at)
                {
                    state.viewer.deadline = Some(now + VISIBILITY_LEASE_US);
                }
                state.refresh_target(now);
                if let Some(epoch) = state.target_gone {
                    reply.set("targetGone", Json::Int(epoch as i64));
                } else {
                    if state
                        .active
                        .as_ref()
                        .is_some_and(|active| active.media_epoch != 0 && active.lease.is_some())
                    {
                        #[cfg(windows)]
                        let focus = nx_win::in_process::input::heartbeat_focus(|| {
                            state.media.acquire_input_checked(true, || {
                                check_input_channels(&state.control, &state.frames)
                            })
                        });
                        #[cfg(not(windows))]
                        let focus = state.media.acquire_input_checked(true, || {
                            check_input_channels(&state.control, &state.frames)
                        });
                        if focus.is_err() {
                            state.revoke_input("focus_lost");
                        }
                    }
                    if let Some(active) = &state.active {
                        let reason = match active.input_paused {
                            reason if state.viewer.status_enabled => reason,
                            reason @ Some("focus_lost" | "stale_frame") => reason,
                            Some("local_input") if state.backend.input_block().is_none() => {
                                Some("focus_lost")
                            }
                            _ => None,
                        };
                        if let Some(reason) = reason {
                            reply.set(
                                "inputPaused",
                                wire_reason_for_client(state.authority.negotiated, reason).into(),
                            );
                            reply.set("media_epoch", Json::Int(active.media_epoch as i64));
                            reply.set("epoch", Json::Int(active.proof.session_epoch as i64));
                        }
                    }
                }
                state.target_status(&mut reply, false, now);
                state.record("probe", "heartbeat", None);
            }
            if let Some(nonce) = message.get("nonce") {
                reply.set("nonce", nonce.clone());
            }
            return Ok(Some(reply));
        }
        if !self.control && kind == "attach" {
            if self
                .hub
                .lock()
                .active
                .as_ref()
                .is_none_or(|active| active.phone)
            {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let proof = self.attach(
                message.str_at("windowId").ok_or(ErrorKind::InvalidData)?,
                false,
                None,
            )?;
            return Ok(Some(Json::object([
                ("type", Json::from("ack")),
                ("epoch", Json::Int(proof.session_epoch as i64)),
                ("targetRev", Json::Int(proof.target_rev as i64)),
            ])));
        }
        if !self.control && kind == "framePing" && self.lease.live() {
            return Ok(None);
        }
        if (!self.control && message.get("ack").is_some()) || (self.control && kind == "painted") {
            let mut state = self.hub.lock();
            let owner = if self.control {
                state.control.as_ref().map(|(_, lease)| lease)
            } else {
                state.frames.as_ref()
            };
            if self.control && state.authority.negotiated && state.frames.is_none() {
                return Ok(None);
            }
            if !owner.is_some_and(|lease| Arc::ptr_eq(lease, &self.lease)) || !state.permitted() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let now = state.now();
            state.check_deadline(now)?;
            let Some(active) = state.active.as_mut() else {
                return Ok(None);
            };
            let ack = number(message, "ack")?;
            if active.media_epoch != 0
                && (number(message, "media_epoch")? != active.media_epoch
                    || number(message, "epoch")? != active.proof.session_epoch)
            {
                return Ok(None);
            }
            if ack <= active.discarded_through
                || active.presented.is_some_and(|(proof, _)| ack <= proof.seq)
            {
                return Ok(None);
            }
            if !active.phone
                || active.ordered != self.control
                || (active.ordered
                    && (number(message, "epoch")? != active.proof.session_epoch
                        || message.str_at("windowId") != Some(&window_id(active.window))))
            {
                return Err(ErrorKind::InvalidData.into());
            }
            let action = match message.str_at("video") {
                Some("idr") => Some("idr"),
                Some("jpeg") => Some("jpeg"),
                None => None,
                _ => return Err(ErrorKind::InvalidData.into()),
            };
            state.phone_painted(PaintReceipt {
                ack,
                action,
                received: now,
            })?;
            return Ok(None);
        }
        if self.control {
            let mut state = self.hub.lock();
            if kind == "leave" {
                if !self.lease.live()
                    || !state
                        .control
                        .as_ref()
                        .is_some_and(|(_, c)| Arc::ptr_eq(c, &self.lease))
                {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                if let Some(active) = &state.active {
                    // A bare leave cannot distinguish owners after reacquisition.
                    let pending = active
                        .activation
                        .as_ref()
                        .and_then(|a| a.receipt.int_at("claim_id"));
                    let owner = pending.or_else(|| active.owner_claim.map(|id| id as i64));
                    let has_claim = message.contains_key("claim_id");
                    let claim_ok =
                        has_claim && owner.is_some() && message.int_at("claim_id") == owner;
                    let has_lease = message.contains_key("leaseId");
                    // A client may snapshot its lease before releasing input. Once
                    // released, only a matching owner can finish leaving the target.
                    let lease_ok = match active.lease.as_deref() {
                        Some(current) => message.str_at("leaseId") == Some(current),
                        None => claim_ok,
                    };
                    let mismatched = |key: &str, expected: u64| {
                        message.contains_key(key) && message.int_at(key) != Some(expected as i64)
                    };
                    if (active.media_epoch != 0 && media_epoch(message)? != active.media_epoch)
                        || mismatched("media_epoch", active.media_epoch)
                        || mismatched("mediaEpoch", active.media_epoch)
                        || (message.contains_key("windowId")
                            && message.str_at("windowId") != Some(&window_id(active.window)))
                        || ["epoch", "generation", "protection"]
                            .iter()
                            .any(|k| mismatched(k, active.proof.session_epoch))
                        || mismatched("sessionRev", state.authority.session_rev)
                        || mismatched("targetRev", state.authority.target_rev)
                        || mismatched("sceneRev", state.authority.scene_rev)
                        || (has_lease && !lease_ok)
                        || (has_claim && !claim_ok)
                        || ((active.next_lease > 1 || (pending.is_some() && active.next_lease > 0))
                            && !has_claim
                            && !has_lease)
                    {
                        return Ok(None);
                    }
                }
                state.release_capture("user_left");
                state.stop();
                state.selected_window = None;
                state.target_gone = None;
                if let Some(frames) = state.frames.take() {
                    frames.revoke();
                }
                let mut reply = response("released");
                reply.set("left", true.into());
                if state.media.cleanup_remaining() != 0 {
                    reply.set("error", "cleanup_pending".into());
                    BlockReason::CleanupPending.publish(&mut reply);
                }
                return Ok(Some(reply));
            }
            if matches!(
                kind,
                "mediaPause" | "mediaResume" | "viewOnly" | "restoreWindow" | "operationStatus"
            ) {
                let now = state.now();
                if !self.lease.live()
                    || !state
                        .control
                        .as_ref()
                        .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
                {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                if kind == "operationStatus" {
                    return state.with_operation(message, now).map(Some);
                }
                if kind == "restoreWindow" {
                    return state
                        .input_authorized(&self.lease, |state, now| {
                            state.refresh_target(now);
                            state.continuity_control(message, now)
                        })
                        .map(Some);
                }
                if state.paused() || !(state.desktop_available)() {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                state.refresh_target(now);
                return state.continuity_control(message, now).map(Some);
            }
            if state.active.as_ref().is_some_and(|active| active.phone) {
                // A deliberate first selection can also find a background
                // window. It needs the same post-activation paint as a retry.
                let initial_raise = message.bool_at("automatic") == Some(false)
                    && !message.contains_key("activate")
                    && state.active.as_ref().is_some_and(|a| {
                        a.media_epoch != 0
                            && a.next_lease == 0
                            && state.backend.target_focus(a.window) != Some(true)
                    });
                if kind == "acquire"
                    && (initial_raise
                        || message.bool_at("activate") == Some(true)
                        || message.bool_at("refresh") == Some(true))
                {
                    if state.paused() || !(state.desktop_available)() {
                        if !self.lease.live()
                            || !state
                                .control
                                .as_ref()
                                .is_some_and(|(_, owner)| Arc::ptr_eq(owner, &self.lease))
                        {
                            return Err(ErrorKind::PermissionDenied.into());
                        }
                        let mut reply = response("rejected");
                        if let Some(id) = message.int_at("claim_id") {
                            reply.set("claim_id", Json::Int(id));
                        }
                        let now = state.now();
                        state.target_status(&mut reply, true, now);
                        state.stop();
                        reply.set("error", "protected".into());
                        reply.set("mediaProtected", true.into());
                        return Ok(Some(reply));
                    }
                    return state.input_authorized(&self.lease, |state, now| {
                        state.active.as_mut().unwrap().next_status_probe = now;
                        state.refresh_target(now);
                        state.start_activation(message, now)
                    });
                }
                return state.input_authorized(&self.lease, |state, now| {
                    state.active.as_mut().unwrap().next_status_probe = now;
                    state.refresh_target(now);
                    let mut receipt = state.with_operation(message, now)?;
                    if receipt.get("blockReason").is_none() {
                        if let Some(
                            reason @ ("focus_lost" | "local_input" | "capture_wait" | "stale_frame"
                            | "foreground_busy"),
                        ) = receipt.str_at("error")
                        {
                            let code = diagnostics::code(reason);
                            BlockReason::Activation(code).publish(&mut receipt);
                        }
                    }
                    if state.media.cleanup_remaining() != 0 {
                        receipt.set("cleanupPending", true.into());
                        if receipt.get("protectionScope").is_none() {
                            BlockReason::CleanupPending.publish(&mut receipt);
                        }
                    }
                    state.record(
                        "input",
                        diagnostics::code(receipt.str_at("error").unwrap_or("executed")),
                        message.int_at("claim_id"),
                    );
                    // Only an unheld absolute move can be skipped. Never
                    // acknowledge it as executed or hide a drag failure.
                    if !state.authority.negotiated
                        && kind == "move"
                        && receipt.str_at("error") == Some("move_skipped")
                    {
                        return Ok(None);
                    }
                    Ok(Some(receipt))
                });
            }
        }
        let accepted = self.command(message)?;
        Ok(Some(if accepted {
            response("ack")
        } else {
            rejected(message, "invalid_binding")
        }))
    }

    pub(crate) fn deliver(
        &self,
        send: impl FnOnce(&[u8], DeliveryPermit) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.control {
            return Ok(());
        }
        let mut state = self.hub.lock();
        let now = state.now();
        if !self.lease.live()
            || !state
                .frames
                .as_ref()
                .is_some_and(|lease| Arc::ptr_eq(lease, &self.lease))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let generation = state.delivery_generation.clone();
        let result = (|| -> io::Result<_> {
            state.pump(now)?;
            // Reservations serialize one generation. A retired reservation
            // cannot hold the new binding's slot while its carrier unwinds.
            let Some(reservation) = self.lease.reserve_media(generation.current()) else {
                return Ok(None);
            };
            let permit = |proof, index, last| {
                DeliveryPermit::new(
                    &self.hub,
                    &self.lease,
                    &generation,
                    proof,
                    index,
                    last,
                    reservation,
                )
            };
            let Some(active) = state.active.as_mut() else {
                return Ok(None);
            };
            if let Some(fragments) = &active.fragments {
                let proof = active.delivered.ok_or(ErrorKind::InvalidData)?.0;
                let (packet, final_chunk) =
                    fragments.chunk(active.media_epoch, proof.session_epoch, proof.seq);
                return Ok(Some((
                    packet,
                    permit(proof, Some(fragments.index), final_chunk),
                )));
            }
            if active.draining || (active.sent_at.is_some() && !active.written) {
                return Ok(None);
            }
            let depth = active.delivery_depth(now);
            if let Some(frame) = state.media.next_windowed(now, depth) {
                let active = state.active.as_mut().ok_or(ErrorKind::NotConnected)?;
                let proof = frame.proof;
                let sampled = frame.sample_qpc_us;
                let payload = if active.phone {
                    frame.payload
                } else {
                    Message::Frame(frame)
                        .encode()
                        .map_err(|_| ErrorKind::InvalidData)?
                };
                let (packet, permit) = if active.viewport.is_some() {
                    let fragments = Fragments { payload, index: 0 };
                    let (packet, final_chunk) =
                        fragments.chunk(active.media_epoch, proof.session_epoch, proof.seq);
                    active.fragments = Some(fragments);
                    (packet, permit(proof, Some(0), final_chunk))
                } else {
                    (payload, permit(proof, None, true))
                };
                if let Some(sent) = active.sent_at {
                    let (previous, at) = active.delivered.ok_or(ErrorKind::InvalidData)?;
                    active.prior.push_back((previous, at, sent));
                }
                active.sent_at = Some(now);
                active.written = false;
                active.delivered = Some((proof, sampled));
                return Ok(Some((packet, permit)));
            }
            Ok(None)
        })();
        if result.is_err() {
            state.end_frames(now);
        }
        drop(state);
        if let Some((packet, permit)) = result? {
            send(&packet, permit)?;
        }
        Ok(())
    }

    pub(crate) fn send_frame(&self, stream: &mut TcpStream) -> io::Result<()> {
        let mut packet = None;
        self.deliver(|payload, permit| {
            packet = Some((payload.to_vec(), permit));
            Ok(())
        })?;
        if let Some((payload, permit)) = packet {
            match permit
                .write_fenced(|commit| crate::mobile_ws::send_media(stream, &payload, commit))
            {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                result => result?,
            }
        }
        Ok(())
    }
}

#[cfg_attr(test, derive(Clone))]
pub(crate) struct DeliveryPermit {
    hub: MediaChannels,
    frames: Arc<ChannelLease>,
    proof: Proof,
    generation: Arc<DeliveryGeneration>,
    issued: u64,
    cancellation: u64,
    chunk_index: Option<usize>,
    reservation: Arc<AtomicBool>,
    submitted: Arc<AtomicBool>,
    completion: Option<Arc<AtomicU8>>,
    final_chunk: bool,
}

pub(crate) struct FrameWrite {
    result: Arc<AtomicU8>,
    generation: Arc<DeliveryGeneration>,
    issued: u64,
    cancellation: u64,
    submitted: Arc<AtomicBool>,
}

impl FrameWrite {
    // A successful carrier write consumes the encrypted sequence even if the
    // binding was retired before the media state could accept the completion.
    pub(crate) fn result(&self) -> Option<bool> {
        match self.result.load(Ordering::Acquire) {
            0 if self.generation.current() != self.issued
                && !self.submitted.load(Ordering::Acquire) =>
            {
                Some(false)
            }
            0 => None,
            result => Some(result == 1),
        }
    }

    pub(crate) fn submitted(&self) -> bool {
        self.submitted.load(Ordering::Acquire)
    }

    pub(crate) fn cancelled_after_submit(&self) -> bool {
        self.generation.cancellation.load(Ordering::Acquire) != self.cancellation
            && self.submitted()
    }
}

pub(crate) struct MediaCommit<'a> {
    permit: &'a DeliveryPermit,
    control: &'a ChannelLease,
    pause: &'a AtomicBool,
    desktop_available: &'a DesktopAvailability,
    relay: Option<(&'a ChannelLease, &'a ChannelLease)>,
}

impl MediaCommit<'_> {
    fn route_live(&self) -> bool {
        self.relay
            .is_none_or(|(carrier, route)| carrier.live() && route.live())
    }

    fn live(&self) -> bool {
        self.route_live()
            && self.control.live()
            && self.permit.frames.live()
            && !self.pause.load(Ordering::Acquire)
            && !self.permit.hub.closing.load(Ordering::Acquire)
            && (self.desktop_available)()
    }

    fn finishing_record(&self) -> bool {
        self.permit.submitted.load(Ordering::Acquire)
            && self.permit.generation.cancellation.load(Ordering::Acquire)
                == self.permit.cancellation
    }

    pub(crate) fn may_finish(&self) -> bool {
        self.live() && self.finishing_record()
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        if !self.live() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if !self.permit.current() {
            return Err(ErrorKind::Interrupted.into());
        }
        Ok(())
    }

    /// Submit to a nonblocking transport or its bounded queue. Completion waits
    /// belong outside this gate so cancellation never waits for socket progress.
    pub(crate) fn submit<T>(&self, enqueue: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let enqueue = || {
            self.control.while_live(|| {
                self.permit.frames.while_live(|| {
                    let _submit = self.permit.generation.lock();
                    if self.pause.load(Ordering::Acquire)
                        || self.permit.hub.closing.load(Ordering::Acquire)
                    {
                        return Err(ErrorKind::PermissionDenied.into());
                    }
                    // A visibility pause discards new writes. Bytes already
                    // admitted to the same carrier may finish one record.
                    if !self.permit.current() && !self.finishing_record() {
                        return Err(ErrorKind::Interrupted.into());
                    }
                    if !(self.desktop_available)() {
                        return Err(ErrorKind::PermissionDenied.into());
                    }
                    let submitted = enqueue()?;
                    self.permit.submitted.store(true, Ordering::Release);
                    Ok(submitted)
                })
            })
        };
        match self.relay {
            Some((carrier, route)) => carrier.while_live(|| route.while_live(enqueue)),
            None => enqueue(),
        }
    }
}

impl Drop for DeliveryPermit {
    fn drop(&mut self) {
        if let Some(completion) = &self.completion {
            let _ = completion.compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}

impl DeliveryPermit {
    fn new(
        hub: &MediaChannels,
        frames: &Arc<ChannelLease>,
        generation: &Arc<DeliveryGeneration>,
        proof: Proof,
        chunk_index: Option<usize>,
        final_chunk: bool,
        reservation: Arc<AtomicBool>,
    ) -> Self {
        Self {
            hub: hub.clone(),
            frames: frames.clone(),
            proof,
            generation: generation.clone(),
            issued: generation.current(),
            cancellation: generation.cancellation.load(Ordering::Acquire),
            chunk_index,
            reservation,
            submitted: Arc::default(),
            completion: None,
            final_chunk,
        }
    }

    pub(crate) fn track(&mut self) -> FrameWrite {
        let result = Arc::new(AtomicU8::new(0));
        self.completion = Some(result.clone());
        FrameWrite {
            result,
            generation: self.generation.clone(),
            issued: self.issued,
            cancellation: self.cancellation,
            submitted: self.submitted.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn write(self, send: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        self.write_fenced(|commit| commit.submit(send))
    }

    pub(crate) fn write_fenced(
        self,
        send: impl FnOnce(&MediaCommit<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.write_on(None, send)
    }

    fn current(&self) -> bool {
        self.generation.current() == self.issued
    }

    fn is_current_delivery(&self, state: &State) -> bool {
        self.current()
            && state.active.as_ref().is_some_and(|active| {
                !active.written
                    && active
                        .delivered
                        .is_some_and(|(proof, _)| proof == self.proof)
                    && active.fragments.as_ref().map(|f| f.index) == self.chunk_index
            })
    }

    fn validate(&self, state: &State) -> io::Result<()> {
        if !state.permitted()
            || !state
                .frames
                .as_ref()
                .is_some_and(|frames| Arc::ptr_eq(frames, &self.frames))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if !self.is_current_delivery(state) {
            return Err(ErrorKind::Interrupted.into());
        }
        Ok(())
    }

    pub(crate) fn write_on(
        self,
        relay: Option<(&ChannelLease, &ChannelLease)>,
        send: impl FnOnce(&MediaCommit<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.reservation.swap(true, Ordering::AcqRel) {
            return Err(ErrorKind::WouldBlock.into());
        }
        let (control, pause, desktop_available) = {
            let mut state = self.hub.lock();
            self.validate(&state)?;
            let now = state.now();
            let active = state.active.as_mut().ok_or(ErrorKind::NotConnected)?;
            let (_, sampled) = active.delivered.ok_or(ErrorKind::NotConnected)?;
            if now
                .checked_sub(sampled)
                .is_none_or(|age| age > crate::remote_media::MAX_AGE_US)
            {
                if active.media_epoch != 0 {
                    state.delivery_timeout(now);
                    return Err(ErrorKind::Interrupted.into());
                }
                return Err(ErrorKind::TimedOut.into());
            }
            active.sending_final = self.final_chunk;
            let (_, control) = state.control.as_ref().ok_or(ErrorKind::PermissionDenied)?;
            (
                control.clone(),
                state.pause.clone(),
                state.desktop_available.clone(),
            )
        };
        let commit = MediaCommit {
            permit: &self,
            control: &control,
            pause: &pause,
            desktop_available: desktop_available.as_ref(),
            relay,
        };
        let written = commit.check().and_then(|()| send(&commit));

        let committed = (|| {
            let mut state = self.hub.lock();
            let deferred_paint = if self.is_current_delivery(&state) {
                let active = state.active.as_mut().ok_or(ErrorKind::NotConnected)?;
                active.sending_final = false;
                active.deferred_paint.take()
            } else {
                None
            };
            self.validate(&state)?;
            let now = state.now();
            state.check_deadline(now)?;
            self.validate(&state)?;
            let active = state.active.as_mut().ok_or(ErrorKind::NotConnected)?;
            if !commit.route_live() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            if written.is_ok() {
                if self.final_chunk {
                    active.fragments = None;
                    active.written = true;
                    active.resume = None;
                    if active.viewport.is_none() {
                        active.sent_at = Some(now);
                    }
                } else if let Some(fragments) = &mut active.fragments {
                    fragments.index += 1;
                }
                if let Some(receipt) = deferred_paint {
                    state.phone_painted(receipt)?;
                }
            }
            Ok(())
        })();
        if written.is_ok() {
            if let Some(completion) = &self.completion {
                completion.store(1, Ordering::Release);
            }
        }
        written.and(committed)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.lease.revoking.store(true, Ordering::Release);
        let mut state = self.hub.lock();
        if self.control
            && state
                .control
                .as_ref()
                .is_some_and(|(_, lease)| Arc::ptr_eq(lease, &self.lease))
        {
            #[cfg(windows)]
            state.disconnect_geometry();
            state.control = None;
            if let Some(lease) = state.frames.take() {
                lease.revoke();
            }
            state.stop();
            #[cfg(windows)]
            if state.media.retry_cleanup().is_ok() {
                state.physical = None;
            }
        } else if state
            .frames
            .as_ref()
            .is_some_and(|lease| Arc::ptr_eq(lease, &self.lease))
        {
            let now = state.now();
            state.end_frames(now);
        }
        self.lease.revoke();
    }
}

pub(crate) fn window_id(window: WindowId) -> String {
    if window.is_display() {
        return format!("display-{:x}-{:x}", window.hwnd, window.created_filetime);
    }
    format!(
        "{:x}-{:x}-{:x}",
        window.hwnd, window.pid, window.created_filetime
    )
}

fn parse_window_id(id: &str) -> Option<WindowId> {
    let (first, rest) = id.split_once('-')?;
    let (second, created) = rest.split_once('-')?;
    let (hwnd, pid) = if first == "display" {
        (second, "0")
    } else {
        (first, second)
    };
    let target = WindowId {
        hwnd: usize::from_str_radix(hwnd, 16).ok()? as isize,
        pid: u32::from_str_radix(pid, 16).ok()?,
        created_filetime: u64::from_str_radix(created, 16).ok()?,
    };
    (window_id(target) == id).then_some(target)
}

fn response(kind: &str) -> Json {
    Json::object([("type", Json::from(kind))])
}

fn media_epoch(value: &Json) -> io::Result<u64> {
    let epoch = number(value, "media_epoch")?;
    if !(1..=9_007_199_254_740_991).contains(&epoch) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(epoch)
}

fn number(value: &Json, name: &str) -> io::Result<u64> {
    value
        .get(name)
        .and_then(Json::as_i64)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| ErrorKind::InvalidData.into())
}

fn proof(value: &Json) -> io::Result<Proof> {
    Ok(Proof {
        session_epoch: number(value, "epoch")?,
        target_rev: number(value, "targetRev")?,
        seq: number(value, "frameSeq")?,
    })
}

fn event(value: &Json) -> io::Result<Event> {
    let coordinate = |name| {
        u16::try_from(number(value, name)?).map_err(|_| io::Error::from(ErrorKind::InvalidData))
    };
    let button = || -> io::Result<u8> {
        Ok(coordinate("button")?
            .try_into()
            .map_err(|_| ErrorKind::InvalidData)?)
    };
    Ok(match value.str_at("type") {
        Some("move") => Event::Move {
            x: coordinate("x")?,
            y: coordinate("y")?,
        },
        Some("mouse_down") => Event::Down(Held::Mouse(button()?)),
        Some("mouse_up") => Event::Up(Held::Mouse(button()?)),
        Some("click") => Event::Click(button()?),
        Some("drag") => Event::Drag {
            x: coordinate("x")?,
            y: coordinate("y")?,
            button: button()?,
        },
        Some("key_down") => Event::Down(Held::Key(coordinate("key")?)),
        Some("key_up") => Event::Up(Held::Key(coordinate("key")?)),
        Some("wheel") => Event::Wheel(
            value
                .get("delta")
                .and_then(Json::as_i64)
                .and_then(|delta| i16::try_from(delta).ok())
                .ok_or(ErrorKind::InvalidData)?,
        ),
        Some("text") => Event::Text(
            value
                .str_at("text")
                .filter(|text| text.len() <= 1024)
                .ok_or(ErrorKind::InvalidData)?
                .into(),
        ),
        _ => return Err(ErrorKind::InvalidData.into()),
    })
}

#[cfg(windows)]
#[derive(Clone, Default)]
struct Native {
    focus: EditProbe,
    scenes: SceneHistory,
    selected: Option<(WindowId, nx_win::in_process::WindowScene)>,
}

#[cfg(windows)]
type SceneHistory = Arc<Mutex<SceneMaps>>;
#[cfg(windows)]
#[derive(Default)]
struct SceneMaps {
    recent: VecDeque<(Proof, nx_win::in_process::WindowScene)>,
    pinned: Option<(Proof, nx_win::in_process::WindowScene)>,
}
#[cfg(windows)]
impl SceneMaps {
    fn iter(&self) -> impl DoubleEndedIterator<Item = &(Proof, nx_win::in_process::WindowScene)> {
        self.recent.iter().chain(self.pinned.iter())
    }
}
#[cfg(windows)]
#[derive(Clone, Copy)]
struct SharpFrame {
    digest: u64,
    revision: i64,
    seq: u64,
    sent: u64,
    requested_edge: usize,
}
#[cfg(windows)]
type EditProbe = Arc<Mutex<Option<(Proof, u64, nx_win::in_process::EditFocus)>>>;

#[cfg(windows)]
struct NativePipeline {
    focus: EditProbe,
    encoder: nx_win::in_process::MftEncoder,
    source: nx_win::in_process::WindowCapture,
    display_only: bool,
    scenes: SceneHistory,
    jpeg: Option<nx_win::in_process::JpegEncoder>,
    retained: Option<(nx_win::in_process::Surface, std::cell::OnceCell<u64>)>,
    stillness: quality::Stillness,
    sharp: Option<SharpFrame>,
    scroll_jpeg_edge: Option<usize>,
    reset_video: bool,
}

#[cfg(windows)]
impl MediaBackend for Native {
    fn tray_identity(&self, name: &str) -> (Option<String>, Option<String>) {
        nx_win::in_process::RunningArtwork::tray_sources(&[name.to_owned()])
            .get(name)
            .map(|source| (source.aumid(), source.exe()))
            .unwrap_or_default()
    }

    fn window_identity(&self, id: WindowId) -> (Option<String>, Option<String>) {
        nx_win::in_process::RunningArtwork::window_source(id)
            .map(|source| (source.aumid(), source.exe()))
            .unwrap_or_default()
    }

    fn tray_names(&self) -> Vec<String> {
        nx_win::in_process::tray::names().unwrap_or_default()
    }

    fn invoke_tray(&self, name: String, allowed: Box<dyn Fn() -> bool + Send>) -> io::Result<()> {
        nx_win::in_process::tray::invoke(name, allowed)
    }

    fn tray_batch(
        &self,
        names: Vec<String>,
    ) -> (
        crate::remote_continuity::TrayImages,
        Option<std::sync::mpsc::Receiver<crate::remote_continuity::TrayImages>>,
    ) {
        nx_win::in_process::tray::icon_batch(names).unwrap_or_default()
    }
    fn tray_icons(&self, names: Vec<String>) -> std::collections::BTreeMap<String, Vec<Vec<u8>>> {
        nx_win::in_process::tray::icons(names).unwrap_or_default()
    }

    fn app_details(&self, windows: &[WindowEntry]) -> Vec<(WindowId, String, Option<Vec<u8>>)> {
        let ids: Vec<_> = windows
            .iter()
            .filter(|row| !row.id.is_display())
            .take(64)
            .map(|row| row.id)
            .collect();
        let metadata = nx_win::in_process::window_details(ids.clone());
        ids.into_iter()
            .zip(metadata)
            .filter_map(|(id, row)| Some((id, row.app?, row.png)))
            .collect()
    }

    fn target_block(&self, window: WindowId) -> Option<&'static str> {
        use nx_win::in_process::input::elevation::{classify_window, Elevation};
        match classify_window(window) {
            Elevation::Ordinary => None,
            Elevation::Elevated => Some("elevated_window"),
            Elevation::Unknown => Some("identity_unknown"),
        }
    }
    fn physical_generation(&self) -> u64 {
        nx_win::in_process::input::physical::generation()
    }
    fn follow_candidate(&self, hwnd: isize) -> Option<WindowEntry> {
        nx_win::Desktop::follow_candidate(hwnd)
    }
    fn foreground_owner(&self) -> isize {
        nx_win::in_process::input::foreground_owner()
    }
    fn elevated_foreground(&self) -> bool {
        nx_win::in_process::input::foreground_class() == "elevated"
    }
    fn physical_input(&self) -> bool {
        self.input_block() == Some("local_input")
    }

    fn input_block(&self) -> Option<&'static str> {
        nx_win::in_process::input::physical::block_reason()
    }

    fn target_visibility(&self, target: WindowId) -> &'static str {
        if target.is_display() {
            return if self.verify_target(target).is_ok() {
                "ready"
            } else {
                "display_changed"
            };
        }
        match nx_win::Desktop::window_visibility(target) {
            Ok("ready") if nx_win::in_process::window_capture_protected(target) => "protected",
            Ok(visibility) => visibility,
            Err(error) if error.kind() == ErrorKind::NotFound => "destroyed",
            Err(_) => "hidden",
        }
    }

    fn target_focus(&self, target: WindowId) -> Option<bool> {
        Some(nx_win::in_process::input::focused(target))
    }

    fn restore_window(&self, target: WindowId) -> io::Result<&'static str> {
        nx_win::in_process::input::check_restore(target)?;
        nx_win::Desktop::restore_window(target)
    }

    fn pin_scene(&self, proof: Proof) -> bool {
        let Ok(mut maps) = self.scenes.lock() else {
            return true;
        };
        let Some(entry) = maps.recent.iter().rev().find(|(p, _)| *p == proof).cloned() else {
            return true;
        };
        let changed = maps
            .pinned
            .as_ref()
            .is_some_and(|(p, s)| p.session_epoch == proof.session_epoch && *s != entry.1);
        maps.pinned = Some(entry);
        changed
    }
    fn valid_scene(&self, window: WindowId, proof: Proof) -> bool {
        let scene = self.scenes.lock().ok().and_then(|history| {
            history
                .iter()
                .rev()
                .find(|(p, _)| *p == proof)
                .map(|(_, scene)| scene.clone())
        });
        scene.is_some_and(|scene| scene.validate(window).is_ok())
    }

    fn clear_focus(&self) {
        if let Ok(mut last) = self.focus.lock() {
            *last = None;
        }
    }

    fn probe_edit(&self, proof: Proof, seq: u64, point: [u16; 2]) {
        let scene = self.scenes.lock().ok().and_then(|history| {
            history
                .iter()
                .rev()
                .find(|(p, _)| *p == proof)
                .map(|(_, scene)| scene.clone())
        });
        if let Some(scene) = scene {
            let pending = nx_win::in_process::EditFocus::request(scene, point);
            if let Ok(mut last) = self.focus.lock() {
                *last = Some((proof, seq, pending));
            }
        }
    }

    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        use nx_win::WindowCatalog;
        let mut windows = nx_win::Desktop.enumerate()?;
        // Display sharing is always an explicit target, never a fallback
        // when capture of an application is unavailable.
        windows.extend(nx_win::in_process::displays().unwrap_or_default());
        Ok(windows)
    }

    fn verify_target(&self, target: WindowId) -> io::Result<()> {
        nx_win::in_process::verify_window(target)
    }

    fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        self.open_with_pointer(target, false)
    }

    fn cursor_position(&self, window: WindowId, proof: Proof) -> Option<(u16, u16)> {
        let scene = self
            .scenes
            .lock()
            .ok()?
            .iter()
            .rev()
            .find(|(p, _)| *p == proof)?
            .1
            .clone();
        nx_win::in_process::input::cursor_position_on(window, &scene)
    }

    fn open_with_pointer(
        &self,
        target: WindowId,
        overlay: bool,
    ) -> io::Result<Box<dyn CapturePipeline>> {
        Ok(Box::new(NativePipeline {
            focus: self.focus.clone(),
            encoder: nx_win::in_process::MftEncoder::default(),
            source: nx_win::in_process::WindowCapture::open_with_pointer(target, overlay)?,
            display_only: false,
            scenes: self.scenes.clone(),
            jpeg: None,
            retained: None,
            stillness: Default::default(),
            sharp: None,
            scroll_jpeg_edge: None,
            reset_video: false,
        }))
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct CaptureFailure(io::Error);

#[cfg(windows)]
impl std::fmt::Display for CaptureFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(windows)]
impl std::error::Error for CaptureFailure {}

#[cfg(windows)]
impl NativePipeline {
    // The first paint gates input and the first Annex IDR. Bound the entire
    // preview to two fragments, including room for binding and scene metadata.
    // Keep these fallbacks local: the next capture uses the negotiated tier.
    fn opening_jpeg(
        encoder: &nx_win::in_process::JpegEncoder,
        source: &nx_win::in_process::Surface,
        edge: usize,
    ) -> io::Result<Vec<u8>> {
        use nx_win::in_process::RasterFormat::Jpeg;
        let budget = 2 * quality::CHUNK_BYTES - 4096;
        for (cap, quality) in [(960, 82), (640, 72), (320, 66)] {
            match encoder.encode_raster(source, edge.min(cap), budget, &[Jpeg(quality)]) {
                Err(error) if error.kind() == ErrorKind::InvalidData => continue,
                result => return result.map(|(payload, _)| payload),
            }
        }
        Err(ErrorKind::InvalidData.into())
    }

    fn capture(&mut self, proof: Proof) -> io::Result<nx_win::in_process::Surface> {
        use nx_win::CaptureSource;
        self.display_only = false;
        let sample = self
            .source
            .capture(proof.target_rev, proof.seq)
            .map_err(|error| {
                if error.kind() == ErrorKind::WouldBlock {
                    error
                } else {
                    io::Error::new(error.kind(), CaptureFailure(error))
                }
            });
        if let Some(scene) = self.source.scene() {
            // Cover the bounded in-flight and painted frames, never retaining
            // the pixels. A failed send cannot be used as a proof of paint.
            let mut scenes = self
                .scenes
                .lock()
                .map_err(|_| ErrorKind::PermissionDenied)?;
            let scenes = &mut scenes.recent;
            if scenes.back().is_some_and(|(p, _)| *p == proof) {
                scenes.pop_back();
            }
            scenes.push_back((proof, scene.clone()));
            if scenes.len() > 8 {
                scenes.pop_front();
            }
        } else {
            self.retained = None;
            self.scroll_jpeg_edge = None;
            self.sharp = None;
            self.reset_video = true;
        }
        sample
    }
}

#[cfg(windows)]
impl CapturePipeline for NativePipeline {
    fn display_only(&self) -> bool {
        self.display_only
    }

    fn capture_failed(&self, error: &io::Error) -> bool {
        error
            .get_ref()
            .is_some_and(|cause| cause.is::<CaptureFailure>())
    }

    fn edit_focus(&self, proof: Proof) -> Option<(u64, Option<[i64; 2]>)> {
        let last = self.focus.try_lock().ok()?;
        let (prior, seq, probe) = last.as_ref()?;
        if prior.session_epoch != proof.session_epoch
            || prior.target_rev != proof.target_rev
            || proof.seq <= prior.seq
        {
            return None;
        }
        let scene = self.source.scene()?;
        let (image, _) = self.retained.as_ref()?;
        Some((*seq, probe.result(scene, [image.width, image.height])?))
    }

    fn scene_depth(&self) -> u8 {
        self.source.scene().map_or(0, |scene| scene.depth())
    }

    fn pointer_overlay(&self) -> bool {
        self.source.pointer_overlay()
    }

    fn viewport_frame(&mut self, request: ViewportCapture) -> io::Result<Frame> {
        use nx_win::in_process::Surface;
        use std::hash::{DefaultHasher, Hash, Hasher};

        let ViewportCapture {
            proof,
            now,
            idr,
            tier,
            annex,
            viewport,
            previous,
            require_sample,
            scrolling,
        } = request;
        let previous = previous.filter(|_| !require_sample);
        let fresh = match self.capture(proof) {
            Ok(surface) => {
                self.retained = Some((surface, Default::default()));
                true
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock && self.retained.is_some() => false,
            Err(error) => return Err(error),
        };
        if !fresh && require_sample {
            return Err(ErrorKind::WouldBlock.into());
        }
        let (source, cached_digest) = self.retained.as_ref().ok_or(ErrorKind::WouldBlock)?;
        let dimensions = [source.width, source.height];
        let size = dimensions.map(|n| n as i64);
        // A 4K BGRA image is over 30 MiB. During a scroll no still can be
        // selected, so defer this full memory pass until motion has stopped.
        // Compute it even for a retained sample once it becomes eligible.
        if !scrolling {
            self.scroll_jpeg_edge = None;
        }
        let digest = if scrolling {
            self.stillness.scrolling();
            0
        } else {
            *cached_digest.get_or_init(|| {
                let mut hash = DefaultHasher::new();
                dimensions.hash(&mut hash);
                source.bgra.hash(&mut hash);
                hash.finish()
            })
        };
        let sampled = source.sample_us;
        self.display_only =
            !fresh || now.saturating_sub(sampled) >= crate::remote_media::MAX_AGE_US;
        let still = !scrolling
            && self.stillness.ready(
                digest,
                viewport.revision,
                if fresh { now } else { sampled },
                now,
            )
            && previous.is_some();
        let (edge, bitrate, _) = viewport.plan(tier, annex.is_some());
        let visible = viewport.crop(dimensions);
        let still_edge =
            viewport.still_edge(visible.map_or(dimensions, |[_, _, w, h]| [w, h]), tier);
        // A retained image can repaint a resumed viewer, but cannot authorize input.
        // Suppress speculative encoding until there is an actual paint or a new sample.
        if !fresh && previous.is_some() && !still && !idr {
            return Err(ErrorKind::WouldBlock.into());
        }
        let output = |payload, image| {
            phone::encode_phone_packet(
                Frame {
                    proof,
                    sample_qpc_us: sampled,
                    config_rev: 1,
                    is_keyframe: true,
                    payload,
                },
                size,
                None,
                image,
                quality::FRAME_BYTES,
            )
        };
        if !still {
            self.sharp = None;
        }
        // A low-tier static frame must not pin the browser to that resolution
        // forever once the network has recovered. Never downgrade a good still.
        if let Some(sharp) = self.sharp.filter(|frame| {
            !idr && frame.digest == digest
                && frame.revision == viewport.revision
                && previous == Some(frame.seq)
                && frame.requested_edge >= still_edge
        }) {
            if now.saturating_sub(sharp.sent) < 350_000 {
                return Err(ErrorKind::WouldBlock.into());
            }
            // A delta-free output may use a real, freshly captured buffer.
            // Only that observed sample can refresh the input proof.
            self.display_only |= !fresh;
            let packet = output(
                Vec::new(),
                Json::object([
                    ("kind", "repeat".into()),
                    ("revision", Json::Int(viewport.revision)),
                    ("base", Json::Int(sharp.seq as i64)),
                    ("fallback", Json::Bool(annex.is_none())),
                ]),
            )?;
            self.sharp = Some(SharpFrame {
                seq: proof.seq,
                sent: now,
                ..sharp
            });
            return Ok(packet);
        }
        if still || annex.is_none() || previous.is_none() || (!fresh && idr) {
            use nx_win::in_process::RasterFormat::{self, Jpeg, Png};
            if self.jpeg.is_none() {
                self.jpeg = Some(nx_win::in_process::JpegEncoder::new()?);
            }
            if previous.is_none() || (!fresh && idr) {
                let payload = Self::opening_jpeg(
                    self.jpeg.as_ref().unwrap(),
                    source,
                    viewport.motion_edge(dimensions, edge),
                )?;
                self.reset_video = true;
                return output(
                    payload,
                    Json::object([
                        ("kind", "jpeg".into()),
                        ("revision", Json::Int(viewport.revision)),
                        ("fallback", Json::Bool(true)),
                    ]),
                );
            }
            let crop = visible.filter(|_| still);
            let region = crop.map(|[left, top, width, height]| {
                let mut bgra = Vec::with_capacity(width * height * 4);
                for row in top..top + height {
                    let offset = (row * source.width + left) * 4;
                    bgra.extend_from_slice(&source.bgra[offset..offset + width * 4]);
                }
                Surface {
                    width,
                    height,
                    sample_us: source.sample_us,
                    bgra,
                }
            });
            let raster = region.as_ref().unwrap_or(source);
            let encoder = self.jpeg.as_ref().unwrap();
            let (edge, jpeg_quality, motion_budget) = if scrolling {
                viewport.scrolling_jpeg(tier)
            } else {
                let (quality, budget) = viewport.motion_jpeg(tier);
                (edge, quality, budget)
            };
            let moving = [
                Jpeg(jpeg_quality),
                Jpeg(jpeg_quality.saturating_sub(8).max(73).min(jpeg_quality)),
            ];
            let mut formats: &[RasterFormat] = if !still {
                &moving
            } else if viewport.still_jpeg {
                &[Png, Jpeg(94), Jpeg(84)]
            } else {
                &[Png]
            };
            let (mut edge, budget) = if still {
                let budget = match tier {
                    Tier::Low if viewport.still_jpeg => 512 * 1024,
                    Tier::Medium if viewport.still_jpeg => 1024 * 1024,
                    _ => quality::FRAME_BYTES - 4096,
                };
                (still_edge, budget)
            } else {
                (viewport.motion_edge(dimensions, edge), motion_budget)
            };
            // Retain the fit during a wheel burst. Dense text can exceed the
            // budget at the largest edge even after reducing JPEG quality.
            // Repeating all failed resizes for every frame misses the deadline.
            if scrolling {
                if let Some(fit) = self.scroll_jpeg_edge {
                    if fit < edge {
                        edge = fit;
                        formats = &moving[1..];
                    }
                }
            }
            let (payload, format) = loop {
                match encoder.encode_raster(raster, edge, budget, formats) {
                    Err(error) if error.kind() == ErrorKind::InvalidData && edge > 480 => {
                        formats = &formats[formats.len() - 1..];
                        edge = (edge * if scrolling { 7 } else { 6 } / 8).max(480);
                    }
                    result => break result?,
                }
            };
            if scrolling {
                self.scroll_jpeg_edge = Some(if payload.len() < budget / 2 {
                    edge * 5 / 4
                } else {
                    edge
                });
            }
            let mut image = Json::object([
                ("kind", if format == Png { "png" } else { "jpeg" }.into()),
                ("revision", Json::Int(viewport.revision)),
                ("fallback", Json::Bool(annex.is_none())),
            ]);
            if still && format != Png {
                image.set("still", Json::Bool(true));
            }
            if let Some(crop) = crop {
                image.set(
                    "roi",
                    Json::Array(crop.map(|n| Json::Int(n as i64)).to_vec()),
                );
            }
            self.reset_video = true;
            if still {
                self.sharp = Some(SharpFrame {
                    digest,
                    revision: viewport.revision,
                    seq: proof.seq,
                    sent: now,
                    requested_edge: still_edge,
                });
            }
            return output(payload, image);
        }
        let mode = annex.ok_or(ErrorKind::Unsupported)?;
        let (level, limit, macroblocks) = match mode {
            AnnexMode::FullHd => (40, 1920, 8192),
            AnnexMode::Hd => (31, 1280, 3600),
            _ => return Err(ErrorKind::Unsupported.into()),
        };
        let mut edge = viewport.motion_edge(dimensions, edge.min(limit));
        while (dimensions[0] * edge / dimensions[0].max(dimensions[1]))
            .max(16)
            .div_ceil(16)
            * (dimensions[1] * edge / dimensions[0].max(dimensions[1]))
                .max(16)
                .div_ceil(16)
            > macroblocks
        {
            edge -= 16;
        }
        self.encoder.h264_level(Some(level));
        self.encoder.quality(edge, bitrate);
        let reset = std::mem::take(&mut self.reset_video);
        let mut frame = self.encoder.encode_surface(source, proof, idr || reset)?;
        while frame.payload.len() > quality::FRAME_BYTES - 4096 && edge > 640 {
            edge = (edge * 4 / 5).max(640);
            self.encoder.quality(edge, bitrate);
            frame = self.encoder.encode_surface(source, proof, true)?;
        }
        let (width, height) = self.encoder.encoded_size();
        phone::annex_packet_bounded(
            frame,
            size,
            [width as i64, height as i64],
            mode,
            quality::FRAME_BYTES,
        )
    }

    fn jpeg(&mut self, proof: Proof, _now: u64, tier: Tier) -> io::Result<(Frame, [i64; 2])> {
        let edge = match tier {
            Tier::Low => 720,
            Tier::Medium => 960,
            Tier::High => 1280,
        };
        let surface = self.capture(proof)?;
        if self.jpeg.is_none() {
            self.jpeg = Some(nx_win::in_process::JpegEncoder::new()?);
        }
        let encoder = self.jpeg.as_ref().unwrap();
        let mut edge = edge;
        let payload = loop {
            match encoder.encode(&surface, edge) {
                Err(error) if error.kind() == ErrorKind::InvalidData && edge > 480 => {
                    edge = match edge {
                        1280 => 960,
                        960 => 720,
                        _ => 480,
                    };
                }
                result => break result?,
            }
        };
        Ok((
            Frame {
                proof,
                sample_qpc_us: surface.sample_us,
                config_rev: 1,
                is_keyframe: true,
                payload,
            },
            [surface.width as i64, surface.height as i64],
        ))
    }

    fn annex(
        &mut self,
        proof: Proof,
        now: u64,
        idr: bool,
        tier: Tier,
        mode: AnnexMode,
    ) -> io::Result<Frame> {
        use nx_win::VideoEncoder;
        let (edge, bitrate) = match tier {
            Tier::Low => (480, 350_000),
            Tier::Medium => (720, 750_000),
            Tier::High => (960, 1_200_000),
        };
        if mode == AnnexMode::Hd {
            self.encoder.h264_level(Some(31));
        } else {
            self.encoder.quality(edge, bitrate);
            self.encoder.h264_level(None);
        }
        let surface = self.capture(proof)?;
        if mode == AnnexMode::Hd {
            let (mut edge, rate) = match tier {
                Tier::Low => (720, 1_100_000),
                Tier::Medium => (960, 1_900_000),
                Tier::High => (1280, 3_000_000),
            };
            // Level 3.1 allows 3600 macroblocks, including padding on portrait and square windows.
            let largest = surface.width.max(surface.height);
            while (surface.width * edge / largest).div_ceil(16)
                * (surface.height * edge / largest).div_ceil(16)
                > 3600
            {
                edge -= 16;
            }
            self.encoder.quality(edge, rate);
        }
        let size = [surface.width as i64, surface.height as i64];
        let force_idr = std::mem::take(&mut self.reset_video);
        let frame = self.encoder.encode(surface, proof, now, idr || force_idr)?;
        let (width, height) = self.encoder.encoded_size();
        annex_packet(frame, size, [width as i64, height as i64], mode)
    }

    fn frame(&mut self, proof: Proof, now: u64, idr: bool, tier: Tier) -> io::Result<Frame> {
        use nx_win::VideoEncoder;
        let (edge, bitrate) = match tier {
            Tier::Low => (640, 500_000),
            Tier::Medium => (960, 1_200_000),
            Tier::High => (1280, 2_000_000),
        };
        self.encoder.quality(edge, bitrate);
        let surface = self.capture(proof)?;
        let force_idr = std::mem::take(&mut self.reset_video);
        self.encoder.encode(surface, proof, now, idr || force_idr)
    }
}

#[cfg(windows)]
impl InputController for Native {
    fn atomic_press(&self) -> bool {
        true
    }

    fn acquire(&mut self, target: WindowId, automatic: bool) -> io::Result<()> {
        if self.target_block(target).is_some() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        nx_win::in_process::input::acquire(target, automatic)
    }

    fn select_frame(&mut self, target: WindowId, proof: Proof) -> io::Result<()> {
        self.selected = None;
        let scene = self
            .scenes
            .lock()
            .map_err(|_| ErrorKind::PermissionDenied)?
            .iter()
            .rev()
            .find(|(p, _)| *p == proof)
            .map(|(_, scene)| scene.clone())
            .ok_or(ErrorKind::WouldBlock)?;
        scene.validate(target)?;
        self.selected = Some((target, scene));
        Ok(())
    }

    fn execute(&mut self, target: WindowId, event: &Event) -> io::Result<()> {
        use nx_win::in_process::input;
        let (_, scene) = self
            .selected
            .as_ref()
            .filter(|(window, _)| target == *window)
            .ok_or(ErrorKind::PermissionDenied)?;
        if input::physical::blocked() && !matches!(event, Event::Up(_)) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let inject = || match event {
            Event::Move { x, y } => input::move_pointer(scene, *x, *y),
            Event::Down(Held::Mouse(button)) => input::mouse_button(Some(scene), *button, true),
            Event::Down(Held::Key(key)) => input::keyboard(Some(scene), *key, true),
            // A press may open or dismiss a popup before its matching up.
            // InputGuard only forwards releases of buttons we actually hold.
            Event::Up(_) => unreachable!("releases use the held-input ledger"),
            Event::Wheel(delta) => input::wheel(scene, *delta),
            Event::HorizontalWheel(delta) => input::horizontal_wheel(scene, *delta),
            Event::Text(text) => input::text(scene, text),
            Event::Click(_) | Event::Drag { .. } => Err(ErrorKind::InvalidInput.into()),
        };
        if let Event::Up(held) = event {
            return self.release(*held);
        }
        if self.target_block(target).is_some() {
            Err(ErrorKind::PermissionDenied.into())
        } else {
            inject()
        }
    }

    fn release(&mut self, held: Held) -> io::Result<()> {
        use nx_win::in_process::input;
        if !crate::mobile_ws::interactive_desktop() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        match held {
            Held::Mouse(button) => input::mouse_button(None, button, false),
            Held::Key(key) => input::keyboard(None, key, false),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
