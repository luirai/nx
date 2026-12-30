use super::*;

const WINDOW: WindowId = WindowId {
    hwnd: 1,
    pid: 2,
    created_filetime: 3,
};
const SECOND: WindowId = WindowId { hwnd: 5, ..WINDOW };
const PRIMARY_DISPLAY: WindowId = WindowId { pid: 0, ..SECOND };
const SECONDARY_DISPLAY: WindowId = WindowId { pid: 0, ..WINDOW };

struct Fixture;
impl MediaBackend for Fixture {
    fn app_details(&self, _: &[WindowEntry]) -> Vec<(WindowId, String, Option<Vec<u8>>)> {
        vec![(WINDOW, "Widget".into(), None)]
    }
    fn cursor_position(&self, _: WindowId, _: Proof) -> Option<(u16, u16)> {
        Some((13107, 52428))
    }

    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        Ok([WINDOW, SECOND, PRIMARY_DISPLAY, SECONDARY_DISPLAY]
            .into_iter()
            .map(|id| WindowEntry {
                id,
                title: "isolated fixture".into(),
            })
            .collect())
    }

    fn open(&self, _: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        Err(ErrorKind::Unsupported.into())
    }

    fn verify_target(&self, target: WindowId) -> io::Result<()> {
        self.windows()?
            .iter()
            .any(|entry| entry.id == target)
            .then_some(())
            .ok_or_else(|| ErrorKind::NotFound.into())
    }
}

impl InputController for Fixture {
    fn execute(&mut self, _: WindowId, _: &Event) -> io::Result<()> {
        Ok(())
    }

    fn release(&mut self, _: Held) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn notice_fixture() -> MediaChannels {
    MediaChannels::new(Fixture, Fixture)
}

pub(crate) fn fixture_status(media: &MediaChannels) -> Json {
    let (control, _frames, _permit) = channels(media);
    control.viewer_hello(&Json::object([("noticeFeedV1", true.into())]));
    assert!(control.uses_notice_feed());
    assert!(control.pending_notification().is_none());
    assert_eq!(media.watching(), Some(("fixture".into(), WINDOW)));
    let mut reply = response("targetStatus");
    let mut state = media.lock();
    let now = state.now();
    state.target_status(&mut reply, false, now);
    reply
}

fn channels(hub: &MediaChannels) -> (Connection, Connection, DeliveryPermit) {
    let control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    let proof = frames.attach(&window_id(WINDOW), true, None).unwrap();
    let mut state = hub.lock();
    let now = state.now();
    let active = state.active.as_mut().unwrap();
    active.delivered = Some((proof, now));
    active.sent_at = Some(now);
    let permit = DeliveryPermit::new(
        hub,
        &frames.lease,
        &state.delivery_generation,
        proof,
        None,
        true,
        Arc::default(),
    );
    (control, frames, permit)
}

#[test]
fn elevated_target_reports_protection_on_both_control_status_messages() {
    struct Elevated;
    impl MediaBackend for Elevated {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Fixture.windows()
        }

        fn open(&self, window: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
            Fixture.open(window)
        }

        fn target_block(&self, window: WindowId) -> Option<&'static str> {
            (window == WINDOW).then_some("elevated_window")
        }
    }
    let hub = MediaChannels::new(Elevated, Fixture);
    let (control, _frames, _permit) = channels(&hub);
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    let status = control.pending_status().unwrap();
    let ping = control.reply(&response("ping")).unwrap().unwrap();
    for (reply, kind) in [(status, "targetStatus"), (ping, "pong")] {
        let message = Json::parse_bytes(&reply.to_bytes().unwrap()).unwrap();
        assert_eq!(message.str_at("type"), Some(kind));
        assert_eq!(message.str_at("protection"), Some("elevated_window"));
        assert_eq!(message.str_at("protectionScope"), Some("target"));
        assert_eq!(message.str_at("blockReason"), Some("elevated_window"));
        assert_eq!(message.bool_at("inputReady"), Some(false));
        assert!(message.int_at("generation").is_some());
        assert_eq!(message.str_at("windowId"), Some(window_id(WINDOW).as_str()));
    }
}

fn continuity(kind: &str, seq: i64) -> Json {
    Json::object([
        ("type", kind.into()),
        ("windowId", window_id(WINDOW).into()),
        ("media_epoch", Json::Int(1)),
        ("visibilitySeq", Json::Int(seq)),
    ])
}

#[test]
fn dropping_frames_keeps_control_but_fences_queued_pixels() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = hub.test_hold(&[]);
    drop(frames);
    assert!(control.lease.live());
    assert!(permit
        .write(|| panic!("retired frame reached carrier"))
        .is_err());
    assert!(control.lease.live());
}

#[test]
fn visibility_sequences_fence_old_frames_and_expire_without_renewal() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = hub.test_hold(&[]);
    let (requests, captures) = mpsc::sync_channel(1);
    let (_output, frames_rx) = mpsc::channel();
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        active.annex = Some(AnnexMode::V1);
        state.worker = Some(Worker {
            cancel: Arc::default(),
            requests,
            frames: frames_rx,
        });
    }
    hub.lock().test_now = Some(0);
    let first = control
        .reply(&continuity("mediaPause", 1))
        .unwrap()
        .unwrap();
    let repeat = control
        .reply(&continuity("mediaPause", 1))
        .unwrap()
        .unwrap();
    assert_eq!(first.int_at("statusSeq"), repeat.int_at("statusSeq"));
    assert_eq!(first.bool_at("mediaPaused"), Some(true));
    assert!(permit
        .write(|| panic!("paused pixels reached carrier"))
        .is_err());
    frames
        .deliver(|_, _| panic!("paused viewer received pixels"))
        .unwrap();
    assert!(matches!(
        captures.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    let parked = hub.lock().worker.as_ref().unwrap().cancel.clone();
    let resume = control
        .reply(&continuity("mediaResume", 2))
        .unwrap()
        .unwrap();
    assert_eq!(resume.bool_at("mediaPaused"), Some(false));
    assert_eq!(
        resume.str_at("hostInstanceId"),
        first.str_at("hostInstanceId")
    );
    let stale = control
        .reply(&continuity("mediaPause", 1))
        .unwrap()
        .unwrap();
    assert_eq!(stale.bool_at("mediaPaused"), Some(false));
    let capture_reset = hub.lock().active.as_ref().unwrap().capture_reset;
    let proof = hub.lock().active.as_ref().unwrap().proof;
    for seq in 3..8 {
        control.reply(&continuity("mediaResume", seq)).unwrap();
        let state = hub.lock();
        assert!(Arc::ptr_eq(&state.worker.as_ref().unwrap().cancel, &parked));
        assert_eq!(state.active.as_ref().unwrap().capture_reset, capture_reset);
        assert_eq!(state.active.as_ref().unwrap().proof, proof);
    }
    frames
        .deliver(|_, _| panic!("resume reused prior pixels"))
        .unwrap();
    let first_capture = captures.try_recv().unwrap();
    assert_eq!(first_capture.window, WINDOW);
    assert!(first_capture.annex.is_none() && first_capture.previous.is_none());
    hub.lock().test_now = Some(4_000_000);
    let mut ping = continuity("ping", 7);
    ping.set("visible", Json::Bool(true));
    assert_eq!(
        control
            .reply(&ping)
            .unwrap()
            .unwrap()
            .bool_at("mediaPaused"),
        Some(false)
    );
    hub.lock().test_now = Some(9_000_000);
    assert_eq!(
        control
            .reply(&ping)
            .unwrap()
            .unwrap()
            .bool_at("mediaPaused"),
        Some(true)
    );
    hub.lock().test_now = Some(9_000_000 + VISIBILITY_GRACE_US);
    control.reply(&ping).unwrap();
    let state = hub.lock();
    assert!(state.worker.is_none() && parked.get() == Some(&"viewer_pause_expired"));
    assert!(state.active.as_ref().unwrap().presented.is_none());
    assert_eq!(state.active.as_ref().unwrap().window, WINDOW);
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn static_capture_and_encoder_backpressure_keep_one_worker_for_sixty_seconds() {
    let opens = Arc::new(AtomicU64::default());
    let failures = Arc::new(AtomicU64::default());
    struct CaptureBackend(Arc<AtomicU64>, Arc<AtomicU64>);
    struct Capture(Arc<AtomicU64>);
    impl MediaBackend for CaptureBackend {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Fixture.windows()
        }
        fn open(&self, _: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
            self.0.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(Capture(self.1.clone())))
        }
    }
    impl CapturePipeline for Capture {
        fn frame(&mut self, _: Proof, _: u64, _: bool, _: Tier) -> io::Result<Frame> {
            if self.0.swap(0, Ordering::AcqRel) != 0 {
                return Err(ErrorKind::Other.into());
            }
            Err(ErrorKind::WouldBlock.into())
        }
        fn jpeg(&mut self, proof: Proof, now: u64, tier: Tier) -> io::Result<(Frame, [i64; 2])> {
            self.frame(proof, now, true, tier)
                .map(|frame| (frame, [1, 1]))
        }
    }
    let worker = Worker::start(
        Arc::new(CaptureBackend(opens.clone(), failures.clone())),
        Arc::default(),
    )
    .unwrap();
    let poll = |now| {
        worker
            .requests
            .send(Request {
                window: WINDOW,
                capture_reset: 0,
                local_pointer: false,
                proof: Proof {
                    session_epoch: 1,
                    target_rev: 1,
                    seq: 1,
                },
                now,
                idr: true,
                phone: true,
                annex: None,
                tier: Tier::Low,
                media_epoch: 1,
                viewport: None,
                previous: None,
                require_sample: false,
                scrolling: false,
                route: "fixture",
                visibility_seq: 0,
            })
            .unwrap();
        worker
            .frames
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .result
            .unwrap_err()
            .kind()
    };
    for seconds in 0..=60 {
        assert_eq!(poll(seconds * 1_000_000), ErrorKind::WouldBlock);
    }
    assert_eq!(opens.load(Ordering::Acquire), 1);
    failures.store(1, Ordering::Release);
    assert_eq!(poll(60_001_000), ErrorKind::Other);
    for offset in [10_000, 50_000, 100_000, 200_000] {
        assert_eq!(poll(60_001_000 + offset), ErrorKind::WouldBlock);
    }
    assert_eq!(opens.load(Ordering::Acquire), 1);
    assert_eq!(poll(60_251_000), ErrorKind::WouldBlock);
    assert_eq!(opens.load(Ordering::Acquire), 2);
}

#[test]
fn viewer_visibility_can_pause_before_frames_attach() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    let pause = Json::object([
        ("type", "mediaPause".into()),
        ("visibilitySeq", Json::Int(5)),
    ]);
    let ack = control.reply(&pause).unwrap().unwrap();
    assert_eq!(ack.int_at("visibilitySeq"), Some(5));
    assert_eq!(ack.bool_at("mediaPaused"), Some(true));
    assert!(hub.lock().worker.is_none());
    let stale = Json::object([
        ("type", "mediaResume".into()),
        ("visibilitySeq", Json::Int(4)),
    ]);
    assert_eq!(
        control
            .reply(&stale)
            .unwrap()
            .unwrap()
            .bool_at("mediaPaused"),
        Some(true)
    );
}

#[test]
fn protection_revokes_both_channels_and_retains_the_verified_selection() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = hub.test_hold(&[]);
    paint_for_input(&hub);
    hub.protect();
    let status = control.lease.close_status().unwrap();
    assert_eq!(status.str_at("targetState"), Some("protected"));
    assert_eq!(status.bool_at("mediaProtected"), Some(true));
    assert_eq!(status.str_at("windowId"), Some(window_id(WINDOW).as_str()));
    assert!(!control.lease.live() && !frames.lease.live());
    assert!(permit
        .write(|| panic!("protected pixels reached carrier"))
        .is_err());
    let state = hub.lock();
    assert_eq!(state.selected_window.as_ref().unwrap().1.id, WINDOW);
    assert!(state.active.is_none());
}

#[derive(Clone, Default)]
struct WindowHealth {
    state: Arc<AtomicU8>,
    pipeline_live: Arc<AtomicBool>,
}

struct HealthCapture(Arc<AtomicBool>);

impl CapturePipeline for HealthCapture {
    fn frame(&mut self, _: Proof, _: u64, _: bool, _: Tier) -> io::Result<Frame> {
        Err(ErrorKind::WouldBlock.into())
    }

    fn jpeg(&mut self, _: Proof, _: u64, _: Tier) -> io::Result<(Frame, [i64; 2])> {
        Err(ErrorKind::WouldBlock.into())
    }
}

impl Drop for HealthCapture {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl MediaBackend for WindowHealth {
    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        Fixture.windows()
    }
    fn verify_target(&self, target: WindowId) -> io::Result<()> {
        Fixture.verify_target(target)
    }
    fn open(&self, _: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        assert!(!self.pipeline_live.swap(true, Ordering::AcqRel));
        Ok(Box::new(HealthCapture(self.pipeline_live.clone())))
    }
    fn target_visibility(&self, _: WindowId) -> &'static str {
        match self.state.load(Ordering::Acquire) {
            1 => "minimized",
            2 => "destroyed",
            _ => "ready",
        }
    }
    fn restore_window(&self, _: WindowId) -> io::Result<&'static str> {
        self.state.store(0, Ordering::Release);
        Ok("ready")
    }
    fn physical_input(&self) -> bool {
        self.state.load(Ordering::Acquire) == 3
    }
    fn input_block(&self) -> Option<&'static str> {
        match self.state.load(Ordering::Acquire) {
            3 => Some("local_input"),
            5 => Some("foreground_busy"),
            _ => None,
        }
    }
    fn target_focus(&self, _: WindowId) -> Option<bool> {
        Some(self.state.load(Ordering::Acquire) != 4)
    }
}

#[test]
fn target_status_and_restore_follow_only_the_selected_generation() {
    let backend = WindowHealth::default();
    let hub = MediaChannels::new(backend.clone(), Fixture);
    let (control, _frames, permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    backend.state.store(1, Ordering::Release);
    hub.lock().test_now = Some(1_000_000);
    let ping = response("ping");
    let minimized = control.reply(&ping).unwrap().unwrap();
    assert_eq!(minimized.str_at("targetState"), Some("minimized"));
    assert!(permit
        .write(|| panic!("minimized window released a stale frame"))
        .is_err());
    let mut restore = continuity("restoreWindow", 0);
    restore.set("generation", Json::Int(generation + 1));
    assert!(control.reply(&restore).is_err());
    restore.set("generation", Json::Int(generation));
    let restored = control.reply(&restore).unwrap().unwrap();
    assert_eq!(restored.str_at("restoreState"), Some("ready"));
    assert!(restored.int_at("statusSeq") > minimized.int_at("statusSeq"));
    backend.state.store(2, Ordering::Release);
    hub.lock().test_now = Some(2_000_000);
    let destroyed = control.reply(&ping).unwrap().unwrap();
    assert_eq!(destroyed.int_at("targetGone"), Some(1));
    assert_eq!(destroyed.str_at("targetState"), Some("destroyed"));
    assert_eq!(
        destroyed.str_at("windowId"),
        Some(window_id(WINDOW).as_str())
    );
}

#[test]
fn minimized_capture_retires_despite_visible_heartbeats_and_restores_input() {
    let backend = WindowHealth::default();
    let hub = MediaChannels::new(backend.clone(), Fixture);
    hub.lock().test_now = Some(0);
    let (control, frames, permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let cancel = hub.lock().worker.as_ref().unwrap().cancel.clone();
    control.reply(&continuity("mediaResume", 1)).unwrap();
    assert_eq!(
        control
            .reply(&submit("acquire", generation, ""))
            .unwrap()
            .unwrap()
            .str_at("type"),
        Some("acquired")
    );
    permit.write(|| Ok(())).unwrap();
    hub.lock().active.as_mut().unwrap().sent_at = None;
    frames
        .deliver(|_, _| panic!("fixture unexpectedly emitted a frame"))
        .unwrap();
    {
        let state = hub.lock();
        state
            .worker
            .as_ref()
            .unwrap()
            .frames
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
    }
    assert!(backend.pipeline_live.load(Ordering::Acquire));
    backend.state.store(1, Ordering::Release);
    let mut ping = continuity("ping", 1);
    ping.set("visible", true.into());
    hub.lock().test_now = Some(200_000);
    let minimized = control.reply(&ping).unwrap().unwrap();
    assert_eq!(minimized.str_at("inputPaused"), Some("minimized"));
    assert!(cancel.get().is_none());
    assert!(backend.pipeline_live.load(Ordering::Acquire));

    hub.lock().test_now = Some(200_000 + VISIBILITY_GRACE_US);
    assert_eq!(
        control
            .reply(&ping)
            .unwrap()
            .unwrap()
            .bool_at("mediaPaused"),
        Some(false)
    );
    assert!(hub.lock().worker.is_none());
    assert_eq!(cancel.get(), Some(&"target_hidden_expired"));
    let gate = hub.lock().worker_gate.clone();
    drop(gate.lock().unwrap());
    assert!(!backend.pipeline_live.load(Ordering::Acquire));

    let recovered_at = 400_000 + VISIBILITY_GRACE_US;
    backend.state.store(0, Ordering::Release);
    hub.lock().test_now = Some(recovered_at);
    assert_eq!(
        control.reply(&ping).unwrap().unwrap().bool_at("inputReady"),
        Some(false)
    );
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.presented = Some((active.proof, recovered_at));
        active.captured_at = Some(recovered_at);
    }
    let restored = control.reply(&ping).unwrap().unwrap();
    assert_eq!(restored.str_at("targetState"), Some("ready"));
    assert_eq!(restored.bool_at("inputReady"), Some(true));
    assert!(restored.get("inputPaused").is_none());
}

#[test]
fn visible_again_without_a_frame_route_does_not_extend_capture_parking() {
    let hub = MediaChannels::new(Fixture, Fixture);
    hub.lock().test_now = Some(0);
    let (control, frames, _) = hub.test_hold(&[]);
    paint_for_input(&hub);
    let cancel = hub.lock().worker.as_ref().unwrap().cancel.clone();
    control.reply(&continuity("mediaPause", 1)).unwrap();
    drop(frames);
    hub.lock().test_now = Some(100_000);
    control.reply(&continuity("mediaResume", 2)).unwrap();
    assert!(cancel.get().is_none());
    hub.lock().test_now = Some(100_000 + VISIBILITY_GRACE_US);
    let mut ping = continuity("ping", 2);
    ping.set("visible", true.into());
    assert_eq!(
        control
            .reply(&ping)
            .unwrap()
            .unwrap()
            .bool_at("mediaPaused"),
        Some(false)
    );
    assert!(hub.lock().worker.is_none());
    assert_eq!(cancel.get(), Some(&"frame_route_expired"));
}

#[test]
fn physical_activity_releases_remote_keys_while_media_stays_live() {
    let backend = WindowHealth::default();
    let log = Arc::new(Mutex::new(Vec::new()));
    let hub = MediaChannels::new(
        backend.clone(),
        CountedInput {
            log: log.clone(),
            gate: Arc::default(),
            interrupt_on_enter: false,
        },
    );
    hub.lock().test_now = Some(0);
    let (control, _frames, permit) = hub.test_hold(&[Held::Key(0x10)]);
    let generation = paint_for_input(&hub);
    let worker = hub.lock().worker.as_ref().unwrap().cancel.clone();
    hub.lock().active.as_mut().unwrap().lease = Some("fixture-lease".into());
    backend.state.store(3, Ordering::Release);
    let state = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(state.str_at("state"), Some("VIEWING"));
    assert_eq!(state.str_at("inputPaused"), Some("local_input"));
    assert_eq!(state.bool_at("inputReady"), Some(false));
    assert_eq!(
        *log.lock().unwrap(),
        [Event::Down(Held::Key(0x10)), Event::Up(Held::Key(0x10))]
    );
    permit.write(|| Ok(())).unwrap();
    assert_eq!(
        control
            .reply(&submit("acquire", generation, ""))
            .unwrap()
            .unwrap()
            .str_at("error"),
        Some("local_input")
    );
    backend.state.store(0, Ordering::Release);
    let paint_sample = |sampled, at| {
        let mut state = hub.lock();
        state.test_now = Some(at);
        let active = state.active.as_mut().unwrap();
        active.proof.seq += 1;
        active.presented = Some((active.proof, sampled));
        active.captured_at = Some(sampled);
        active.sent_at = None;
    };
    hub.lock().test_now = Some(1_000_000);
    let cooling = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(cooling.bool_at("inputReady"), Some(false));
    assert_eq!(cooling.str_at("inputPaused"), Some("local_input"));
    paint_sample(900_000, 1_100_000);
    let delayed = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(delayed.str_at("inputPaused"), Some("local_input"));
    assert_eq!(delayed.bool_at("inputReady"), Some(false));
    assert_eq!(
        control
            .reply(&submit("acquire", generation, ""))
            .unwrap()
            .unwrap()
            .str_at("error"),
        Some("local_input")
    );
    let recovered_claim = || {
        let frame = hub.lock().active.as_ref().unwrap().presented.unwrap().0.seq;
        let mut claim = submit("acquire", generation, "");
        claim.set("frameId", Json::Int(frame as i64));
        claim.set("claim_id", Json::Int(frame as i64));
        claim
    };
    paint_sample(2_000_000, 2_000_000);
    let state = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(state.str_at("state"), Some("VIEWING"));
    assert_eq!(state.str_at("inputPaused"), Some("local_input"));
    assert_eq!(state.bool_at("inputReady"), Some(false));
    assert_eq!(
        control
            .reply(&recovered_claim())
            .unwrap()
            .unwrap()
            .str_at("error"),
        Some("local_input")
    );
    let mut deliberate = recovered_claim();
    deliberate.set("activate", true.into());
    assert_eq!(
        control.reply(&deliberate).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
    backend.state.store(4, Ordering::Release);
    hub.lock().test_now = Some(2_200_000);
    let lost = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(lost.str_at("state"), Some("VIEWING"));
    assert_eq!(lost.str_at("targetState"), Some("focus_lost"));
    assert_eq!(lost.str_at("inputPaused"), Some("focus_lost"));
    assert_eq!(lost.bool_at("inputReady"), Some(false));
    backend.state.store(0, Ordering::Release);
    hub.lock().test_now = Some(2_350_000);
    let refocused = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(refocused.str_at("inputPaused"), Some("focus_lost"));
    assert_eq!(refocused.bool_at("inputReady"), Some(false));
    paint_sample(2_400_000, 2_400_000);
    let restored = control.reply(&response("ping")).unwrap().unwrap();
    assert!(restored.get("inputPaused").is_none());
    assert_eq!(restored.bool_at("inputReady"), Some(true));
    assert_eq!(
        control
            .reply(&recovered_claim())
            .unwrap()
            .unwrap()
            .str_at("type"),
        Some("acquired")
    );
    let state = hub.lock();
    assert!(Arc::ptr_eq(&state.worker.as_ref().unwrap().cancel, &worker));
    assert_eq!(state.active.as_ref().unwrap().capture_reset, 0);
}

#[test]
fn recently_transmitted_cached_picture_cannot_authorize_input() {
    let hub = MediaChannels::new(Fixture, Fixture);
    hub.lock().test_now = Some(0);
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.captured_at = Some(0);
        active.presented = None;
    }
    let claim = submit("acquire", generation, "");
    let ping = response("ping");
    let unpainted = control.reply(&ping).unwrap().unwrap();
    assert_eq!(unpainted.bool_at("inputReady"), Some(false));
    assert_eq!(
        control.pending_status().unwrap().int_at("statusSeq"),
        unpainted.int_at("statusSeq")
    );
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.presented = active.delivered;
        active.presented_visual_only = true;
    }
    let retained = control.reply(&ping).unwrap().unwrap();
    assert_eq!(retained.bool_at("inputReady"), Some(false));
    assert!(control.pending_status().is_none());
    let denied = control.reply(&claim).unwrap().unwrap();
    assert_eq!(denied.str_at("error"), Some("stale_frame"));
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    hub.lock().active.as_mut().unwrap().presented_visual_only = false;
    let fresh = control.pending_status().unwrap();
    assert_eq!(fresh.bool_at("inputReady"), Some(true));
    assert!(fresh.int_at("statusSeq") > retained.int_at("statusSeq"));
    hub.lock().test_now = Some(1_000_001);
    assert!(control.pending_status().is_none());
    assert_eq!(
        control.reply(&ping).unwrap().unwrap().bool_at("inputReady"),
        Some(true)
    );
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
}

fn paint_phone_sample(
    hub: &MediaChannels,
    control: &Connection,
    now: u64,
    sampled: u64,
    cached: bool,
) -> i64 {
    let (proof, window, media_epoch) = {
        let mut state = hub.lock();
        state.test_now = Some(now);
        let active = state.active.as_mut().unwrap();
        active.proof.seq += 1;
        let proof = active.proof;
        let window = active.window;
        let media_epoch = active.media_epoch;
        active.captured_at = Some(now);
        active.delivered = Some((proof, sampled));
        active.written = true;
        active.sent_at = Some(now);
        if cached {
            active.visual_only.push_back(proof);
        }
        assert!(state.media.submit(
            Frame {
                proof,
                sample_qpc_us: sampled,
                config_rev: 1,
                is_keyframe: true,
                payload: vec![1],
            },
            now,
        ));
        assert!(state.media.next_frame(now).is_some());
        (proof, window, media_epoch)
    };
    control
        .reply(&Json::object([
            ("type", "painted".into()),
            ("windowId", window_id(window).into()),
            ("media_epoch", Json::Int(media_epoch as i64)),
            ("epoch", Json::Int(proof.session_epoch as i64)),
            ("ack", Json::Int(proof.seq as i64)),
        ]))
        .unwrap();
    proof.seq as i64
}

#[derive(Clone, Default)]
struct ActivationWindow {
    focused: Arc<AtomicBool>,
    minimized: Arc<AtomicBool>,
    hidden: Arc<AtomicBool>,
    restoring: Arc<AtomicBool>,
    elevated: Arc<AtomicBool>,
    local: Arc<AtomicBool>,
    refused: Arc<AtomicBool>,
    delayed: Arc<AtomicBool>,
    unknown: Arc<AtomicBool>,
    disabled: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<Proof>>>,
    injections: Arc<AtomicU64>,
    foreground: Arc<AtomicU64>,
    elevated_owner: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
    destroyed_second: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    restores: Arc<AtomicU64>,
    activations: Arc<AtomicU64>,
}

impl MediaBackend for ActivationWindow {
    fn physical_generation(&self) -> u64 {
        self.activity.load(Ordering::Acquire)
    }
    fn cursor_position(&self, window: WindowId, proof: Proof) -> Option<(u16, u16)> {
        self.samples.lock().unwrap().push(proof);
        Fixture.cursor_position(window, proof)
    }
    fn foreground_owner(&self) -> isize {
        self.foreground.load(Ordering::Acquire) as isize
    }
    fn elevated_foreground(&self) -> bool {
        self.elevated_owner.load(Ordering::Acquire)
    }
    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        Fixture.windows()
    }
    fn verify_target(&self, window: WindowId) -> io::Result<()> {
        Fixture.verify_target(window)
    }
    fn open(&self, window: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        Fixture.open(window)
    }
    fn target_visibility(&self, id: WindowId) -> &'static str {
        if id == SECOND && self.destroyed_second.load(Ordering::Acquire) {
            return "destroyed";
        }
        if self.minimized.load(Ordering::Acquire) {
            "minimized"
        } else if self.hidden.load(Ordering::Acquire) {
            "hidden"
        } else {
            "ready"
        }
    }
    fn target_focus(&self, _: WindowId) -> Option<bool> {
        Some(self.focused.load(Ordering::Acquire))
    }
    fn physical_input(&self) -> bool {
        self.local.load(Ordering::Acquire)
    }
    fn target_block(&self, _: WindowId) -> Option<&'static str> {
        if self.unknown.load(Ordering::Acquire) {
            Some("identity_unknown")
        } else {
            self.elevated
                .load(Ordering::Acquire)
                .then_some("elevated_window")
        }
    }
    fn restore_window(&self, target: WindowId) -> io::Result<&'static str> {
        assert_eq!(target, WINDOW);
        if self.disabled.load(Ordering::Acquire) {
            return Err(ErrorKind::Unsupported.into());
        }
        if self.busy.load(Ordering::Acquire) {
            return Err(ErrorKind::ResourceBusy.into());
        }
        self.restores.fetch_add(1, Ordering::Relaxed);
        if !self.restoring.load(Ordering::Acquire) {
            self.minimized.store(false, Ordering::Release);
        }
        Ok(self.target_visibility(target))
    }
}

impl InputController for ActivationWindow {
    fn acquire(&mut self, target: WindowId, automatic: bool) -> io::Result<()> {
        assert_eq!(target, WINDOW);
        if !automatic {
            if self.busy.load(Ordering::Acquire) {
                return Err(ErrorKind::ResourceBusy.into());
            }
            self.activations.fetch_add(1, Ordering::Relaxed);
            if self.delayed.load(Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            #[cfg(windows)]
            if self.elevated_foreground() && self.refused.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    nx_win::in_process::input::ElevatedForeground,
                ));
            }
            self.focused
                .store(!self.refused.load(Ordering::Acquire), Ordering::Release);
        }
        self.focused
            .load(Ordering::Acquire)
            .then_some(())
            .ok_or(ErrorKind::PermissionDenied.into())
    }
    fn execute(&mut self, _: WindowId, event: &Event) -> io::Result<()> {
        self.injections.fetch_add(1, Ordering::Relaxed);
        if matches!(event, Event::Move { .. }) && self.busy.load(Ordering::Acquire) {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
    fn release(&mut self, _: Held) -> io::Result<()> {
        Ok(())
    }
}

fn activation_fixture() -> (
    MediaChannels,
    ActivationWindow,
    Connection,
    Connection,
    Json,
) {
    let window = ActivationWindow::default();
    window.focused.store(true, Ordering::Release);
    let hub = MediaChannels::new(window.clone(), window.clone());
    hub.lock().test_now = Some(0);
    let (control, frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.ordered = true;
        active.captured_at = Some(0);
        active.sent_at = None;
    }
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    let mut claim = submit("acquire", generation, "");
    claim.remove("seq");
    claim.remove("leaseId");
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
    claim.set("claim_id", Json::Int(2));
    window.focused.store(false, Ordering::Release);
    hub.lock().test_now = Some(200_000);
    let lost = control.pending_status().unwrap();
    assert_eq!(lost.str_at("state"), Some("VIEWING"));
    assert_eq!(lost.bool_at("inputReady"), Some(false));
    assert_eq!(lost.str_at("targetState"), Some("focus_lost"));
    claim.set("activate", true.into());
    (hub, window, control, frames, claim)
}

#[cfg(windows)]
#[test]
#[ignore = "one-shot helper for native_static_phone"]
fn foreground_probe_helper() {
    if std::env::var_os("NX_TEST_RAISE_HELPER").is_some() {
        std::process::exit(nx_win::in_process::input::foreground_child() as i32);
    }
}

// Opt in only on an interactive test desktop. The test peer owns
// the sole permissible HWND and carries packets over anonymous pipes.
#[cfg(windows)]
#[test]
#[ignore = "requires an interactive Windows desktop and Chrome"]
fn native_static_phone() {
    if std::env::var("NX_STATIC_PHONE").as_deref() != Ok("1") {
        return;
    }
    crate::shell::set_process_dpi_awareness();
    let rounds = if std::env::var_os("NX_BACKGROUND_PROBE").is_some() {
        1
    } else {
        3
    };
    for round in 1..=rounds {
        eprintln!("isolated round {round}/{rounds}");
        CAPTURE_OPENS.store(0, Ordering::Relaxed);
        static_phone_round();
    }
}

#[cfg(windows)]
fn static_phone_round() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/ui_remote_static_phone.py");
    let mut peer = Command::new("python")
        .args(["-B", "-X", "utf8"])
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = peer.stdin.take().unwrap();
    let mut lines = std::io::BufReader::new(peer.stdout.take().unwrap()).lines();
    let hwnd: u64 = lines.next().unwrap().unwrap().parse().unwrap();
    let hub = MediaChannels::native(Default::default(), Default::default());
    let entry = hub
        .windows()
        .unwrap()
        .into_iter()
        .find(|w| w.id.hwnd as u64 == hwnd && w.id.pid == peer.id() && !w.id.is_display())
        .expect("isolated peer window");
    if std::env::var_os("NX_BACKGROUND_PROBE").is_some() {
        for scenario in ["normal", "capture", "held", "disabled", "locked"] {
            writeln!(pipe, "{scenario}").unwrap();
            assert_eq!(lines.next().unwrap().unwrap(), scenario);
            let outcome = nx_win::in_process::input::probe_acquire(
                entry.id,
                false,
                "remote_media_channel::tests::foreground_probe_helper",
            );
            let result = match outcome {
                Ok(()) => "activated",
                Err(e) => activation_failure(&e),
            };
            writeln!(pipe, "{result}").unwrap();
        }
        assert!(peer.wait().unwrap().success());
        return;
    }
    let id = window_id(entry.id);
    writeln!(pipe, "{id}").unwrap();
    let ctl = hub
        .connect("static", Arc::new(ChannelLease::new()), true)
        .unwrap();
    ctl.viewer_hello(&Json::object([("continuity", "v1".into())]));
    let frames = hub
        .connect("static", Arc::new(ChannelLease::new()), false)
        .unwrap();
    let hello = Json::parse(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(hello.str_at("windowId"), Some(id.as_str()));
    frames.attach_phone(&hello, None, true).unwrap();
    let mut grants = 0;
    for line in lines {
        let batch = Json::parse(&line.unwrap()).unwrap();
        for msg in batch.as_array().unwrap() {
            assert!(matches!(
                msg.str_at("type"),
                Some(
                    "ping"
                        | "viewport"
                        | "painted"
                        | "acquire"
                        | "tap"
                        | "releaseTargetInput"
                        | "move"
                        | "cursor"
                )
            ));
            if let Some(reply) = ctl.reply(msg).unwrap() {
                grants += usize::from(reply.str_at("type") == Some("acquired"));
                writeln!(pipe, "{}", reply.to_compact().unwrap()).unwrap();
            }
        }
        if let Some(status) = ctl.pending_status() {
            grants += usize::from(status.str_at("type") == Some("acquired"));
            writeln!(pipe, "{}", status.to_compact().unwrap()).unwrap();
        }
        if grants == 1 && hub.lock().active.as_ref().unwrap().lease.is_some() {
            assert_eq!(CAPTURE_OPENS.load(Ordering::Relaxed), 1);
            assert_eq!(
                hub.lock().active.as_ref().unwrap().capture_reset,
                0,
                "static paint unexpectedly reopened"
            );
        }
        frames
            .deliver(|packet, permit| {
                permit.write(|| writeln!(pipe, "@{}", nx_vault::base64::encode(packet)))
            })
            .unwrap();
        writeln!(pipe).unwrap();
    }
    assert!(peer.wait().unwrap().success());
    assert_eq!(grants, 2);
    assert_eq!(CAPTURE_OPENS.load(Ordering::Relaxed), 2);
}

#[test]
fn r8_initial_input_block_respects_scene_negotiation() {
    for (continuity, scene) in [(false, false), (true, false), (true, true)] {
        let expected = if scene {
            "foreground_busy"
        } else {
            "input_retry"
        };
        for kind in ["acquire", "move", "ping", "targetStatus"] {
            let backend = WindowHealth::default();
            let hub = MediaChannels::new(backend.clone(), Fixture);
            let (control, _frames, _permit) = hub.test_hold(&[]);
            let generation = paint_for_input(&hub);
            let mut hello = response("hello");
            if continuity {
                hello.set("continuity", "v1".into());
            }
            if scene {
                hello.set("authority", "scene-v1".into());
            }
            control.viewer_hello(&hello);
            let mut request = submit(kind, generation, "fixture-lease");
            if kind == "acquire" {
                request.remove("leaseId");
                request.remove("seq");
                request.set("automatic", true.into());
            } else if kind == "move" {
                hub.lock().active.as_mut().unwrap().lease = Some("fixture-lease".into());
                request.set("x", Json::Int(1));
                request.set("y", Json::Int(1));
            }
            backend.state.store(5, Ordering::Release);
            let reply = if kind == "targetStatus" {
                if continuity {
                    control.pending_status().unwrap()
                } else {
                    // Bare clients receive no unsolicited status. Exercise its encoder directly.
                    assert!(control.pending_status().is_none());
                    let mut state = hub.lock();
                    state.refresh_target(0);
                    let mut status = response("targetStatus");
                    state.target_status(&mut status, false, 0);
                    status
                }
            } else {
                control.reply(&request).unwrap().unwrap()
            };
            if matches!(kind, "ping" | "targetStatus") {
                assert_eq!(
                    reply.str_at("inputPaused"),
                    Some(expected),
                    "{kind}: {reply:?}"
                );
                assert_eq!(
                    reply.str_at("targetState"),
                    Some(expected),
                    "{kind}: {reply:?}"
                );
            } else {
                assert_eq!(reply.str_at("type"), Some("rejected"));
                assert_eq!(reply.str_at("error"), Some(expected), "{kind}: {reply:?}");
            }
        }
    }
}

#[test]
fn r7_foreground_busy_is_a_legacy_retry_only_before_scene_negotiation() {
    for negotiated in [false, true] {
        let (hub, window, control, _frames, claim) = activation_fixture();
        hub.lock().authority.negotiated = negotiated;
        window.busy.store(true, Ordering::Release);
        let reply = control.reply(&claim).unwrap().unwrap();
        let expected = if negotiated {
            "foreground_busy"
        } else {
            "input_retry"
        };
        assert_eq!(reply.str_at("error"), Some(expected));
        assert_eq!(reply.str_at("state"), Some("VIEWING"));
        let state = hub.lock();
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.input_paused, Some(expected));
        assert!(!active.local_takeover && active.lease.is_none());
    }
}

#[test]
fn r7_skipped_buttonless_move_is_silent_only_for_legacy_clients() {
    for negotiated in [true, false] {
        let window = ActivationWindow::default();
        window.focused.store(true, Ordering::Release);
        let hub = MediaChannels::new(window.clone(), window.clone());
        let (control, _frames, _permit) = hub.test_hold(&[]);
        let generation = paint_for_input(&hub);
        let mut claim = submit("acquire", generation, "");
        claim.remove("leaseId");
        claim.remove("seq");
        let acquired = control.reply(&claim).unwrap().unwrap();
        let lease = acquired.str_at("leaseId").unwrap();
        hub.lock().authority.negotiated = negotiated;
        window.busy.store(true, Ordering::Release);
        let mut movement = submit("move", generation, lease);
        movement.set("x", Json::Int(1));
        movement.set("y", Json::Int(1));
        let receipt = control.reply(&movement).unwrap();
        if negotiated {
            assert_eq!(receipt.unwrap().str_at("error"), Some("move_skipped"));
        } else {
            assert!(receipt.is_none(), "legacy client received {receipt:?}");
        }
        window.busy.store(false, Ordering::Release);
        movement.set("seq", Json::Int(2));
        let ack = control.reply(&movement).unwrap().unwrap();
        assert_eq!(ack.str_at("type"), Some("ack"));
        assert_eq!(ack.str_at("leaseId"), Some(lease));
    }
}

#[test]
fn r5_busy_is_not_physical_takeover() {
    let (hub, window, control, _frames, mut claim) = activation_fixture();
    hub.lock().authority.negotiated = true;
    window.busy.store(true, Ordering::Release);
    let denial = control.reply(&claim).unwrap().unwrap();
    assert_eq!(denial.str_at("error"), Some("foreground_busy"));
    assert_eq!(denial.bool_at("retryable"), Some(true));
    assert!(!hub.lock().active.as_ref().unwrap().local_takeover);
    window.busy.store(false, Ordering::Release);
    window.focused.store(true, Ordering::Release);
    paint_phone_sample(&hub, &control, 300_000, 300_000, false);
    let id = paint_phone_sample(&hub, &control, 400_000, 400_000, false);
    claim.remove("activate");
    claim.set("automatic", true.into());
    claim.set("claim_id", Json::Int(3));
    claim.set("frameId", Json::Int(id));
    let grant = control.reply(&claim).unwrap().unwrap();
    assert_eq!(grant.str_at("type"), Some("acquired"), "{grant:?}");
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
    window.local.store(true, Ordering::Release);
    let _ = control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().local_takeover);
    window.local.store(false, Ordering::Release);
    claim.set("claim_id", Json::Int(4));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("error"),
        Some("local_input")
    );
}

#[test]
fn r5_silent_probe_requires_new_sample_and_cannot_reopen_after_grant() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    {
        let mut state = hub.lock();
        state.authority.negotiated = true;
        state.active.as_mut().unwrap().ordered = true;
    }
    let first = paint_phone_sample(&hub, &control, 10, 10, false);
    let mut probe = submit("recoverCapture", generation, "");
    probe.set("capture_reset", Json::Int(0));
    probe.set("proofWait", true.into());
    probe.set("reopen", false.into());
    assert!(control.reply(&probe).unwrap().is_none());
    assert!(!hub
        .lock()
        .active
        .as_ref()
        .unwrap()
        .claimable_frame(None, 11));
    probe.set("reopen", true.into());
    assert!(control.reply(&probe).unwrap().is_none());
    assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, 0);
    hub.lock().test_now = Some(2_100_010);
    assert!(control.reply(&probe).unwrap().is_none());
    assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, 1);
    let id = paint_phone_sample(&hub, &control, 2_200_000, 2_200_000, false);
    let mut claim = submit("acquire", generation, "");
    claim.set("frameId", Json::Int(first));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("type"),
        Some("focus")
    );
    claim.set("frameId", Json::Int(id));
    claim.set("claim_id", Json::Int(2));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
    hub.lock().test_now = Some(4_300_010);
    probe.set("capture_reset", Json::Int(1));
    assert!(control.reply(&probe).unwrap().is_none());
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.capture_reset, 1);
    assert!(active.lease.is_some());
}

#[test]
fn r5_scene_refresh_requests_a_single_reset() {
    let (hub, window, control, _frames, mut claim) = activation_fixture();
    hub.lock().authority.negotiated = true;
    window.focused.store(true, Ordering::Release);
    paint_phone_sample(&hub, &control, 300_000, 300_000, false);
    let id = paint_phone_sample(&hub, &control, 400_000, 400_000, false);
    let status = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(status.int_at("presentedFrameId"), Some(id));
    claim.remove("activate");
    claim.set("frameId", Json::Int(id));
    claim.set("refresh", true.into());
    hub.lock().test_now = Some(1_000_000);
    assert!(control.reply(&claim).unwrap().is_none());
    for (t, resets) in [(1_500_000, 0), (3_200_000, 1), (3_900_000, 1)] {
        hub.lock().test_now = Some(t);
        let _ = control.pending_status();
        assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, resets);
    }
    paint_phone_sample(&hub, &control, 3_950_000, 3_950_000, false);
    assert_eq!(
        control.pending_status().unwrap().str_at("type"),
        Some("acquired")
    );
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
}

#[test]
fn r5_presented_reports_current_scene_and_safe_diagnostics() {
    let (hub, window, control, _frames, mut claim) = activation_fixture();
    hub.lock().authority.negotiated = true;
    window.focused.store(true, Ordering::Release);
    claim.remove("activate");
    hub.lock().revoke_input("capture_wait");
    claim.set("type", "presented".into());
    claim.set("baseFrame", Json::Int(1));
    claim.set("frameId", Json::Int(1));
    let denial = control.reply(&claim).unwrap().unwrap();
    assert_eq!(denial.str_at("type"), Some("focus"));
    assert_eq!(denial.bool_at("inputReady"), Some(false));
    assert_eq!(denial.bool_at("retryable"), Some(true));
    assert_eq!(
        denial.int_at("sceneRev"),
        Some(hub.lock().authority.scene_rev as i64)
    );
    let events = hub.remote_diagnostic_snapshot();
    let event = events.last().unwrap();
    for field in [
        "presented",
        "scene_rev",
        "frame_delta",
        "physical",
        "claim_id: Some(2)",
        "recovery_ms",
    ] {
        assert!(event.contains(field), "{field} in {event}");
    }
    assert!(!event.contains(&window_id(WINDOW)));
    claim.set(
        "sceneRev",
        Json::Int(denial.int_at("sceneRev").unwrap() + 1),
    );
    let stale = control.reply(&claim).unwrap().unwrap();
    assert_eq!(stale.str_at("error"), Some("scene_changed"));
    assert_eq!(stale.int_at("sceneRev"), denial.int_at("sceneRev"));
    assert_eq!(stale.bool_at("retryable"), Some(true));
}

#[test]
fn static_refresh_reopens_once_and_requires_a_real_ack_without_raising() {
    let (hub, window, control, _frames, mut claim) = activation_fixture();
    window.focused.store(true, Ordering::Release);
    paint_phone_sample(&hub, &control, 300_000, 300_000, false);
    paint_phone_sample(&hub, &control, 400_000, 400_000, false);
    let status = control.reply(&response("ping")).unwrap().unwrap();
    claim.set(
        "frameId",
        Json::Int(status.int_at("presentedFrameId").unwrap()),
    );
    claim.remove("activate");
    claim.set("refresh", true.into());
    hub.lock().test_now = Some(60_000_000);
    assert!(control.reply(&claim).unwrap().is_none());
    for (t, count) in [(199_999, 0), (200_000, 1), (500_000, 1)] {
        hub.lock().test_now = Some(60_000_000 + t);
        assert_ne!(
            control.pending_status().and_then(|m| m.int_at("claim_id")),
            Some(2)
        );
        assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, count);
    }
    paint_phone_sample(&hub, &control, 60_510_000, 60_510_000, true);
    assert_ne!(
        control.pending_status().and_then(|m| m.int_at("claim_id")),
        Some(2)
    );
    paint_phone_sample(&hub, &control, 60_550_000, 60_550_000, false);
    let grant = control.pending_status().unwrap();
    assert_eq!(grant.str_at("type"), Some("acquired"));
    assert_eq!(grant.int_at("claim_id"), Some(2));
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
}

#[test]
fn static_refresh_rejects_unfocused_and_times_out_without_a_sample() {
    for focused in [false, true] {
        let (hub, window, control, _frames, mut claim) = activation_fixture();
        claim.remove("activate");
        claim.set("refresh", true.into());
        window.focused.store(focused, Ordering::Release);
        let denial = if focused {
            paint_phone_sample(&hub, &control, 300_000, 300_000, false);
            let shown = paint_phone_sample(&hub, &control, 400_000, 400_000, false);
            claim.set("frameId", Json::Int(shown));
            assert_eq!(
                control
                    .reply(&response("ping"))
                    .unwrap()
                    .unwrap()
                    .bool_at("inputReady"),
                Some(true)
            );
            hub.lock().test_now = Some(60_000_000);
            assert!(control.reply(&claim).unwrap().is_none());
            hub.lock().test_now = Some(60_200_000);
            control.pending_status();
            hub.lock().test_now = Some(63_000_000);
            control.pending_status().unwrap()
        } else {
            control.reply(&claim).unwrap().unwrap()
        };
        assert_eq!(
            denial.str_at("error"),
            Some(if focused { "stale_frame" } else { "focus_lost" })
        );
        assert_eq!(denial.int_at("claim_id"), Some(2));
        let state = hub.lock();
        let active = state.active.as_ref().unwrap();
        assert!(active.activation.is_none() && active.lease.is_none());
        assert_eq!(active.capture_reset, u64::from(focused));
        assert_eq!(window.activations.load(Ordering::Acquire), 0);
    }
}

#[test]
fn explicit_activation_waits_for_hidden_target_to_reappear() {
    let (hub, w, control, _frames, claim) = activation_fixture();
    w.hidden.store(true, Ordering::Release);
    w.restoring.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    assert_eq!(w.restores.load(Ordering::Acquire), 1);
    assert_eq!(w.activations.load(Ordering::Acquire), 0);
    w.hidden.store(false, Ordering::Release);
    hub.lock().test_now = Some(300_000);
    control.pending_status();
    assert_eq!(w.activations.load(Ordering::Acquire), 1);
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
}

#[test]
fn covered_window_handoff_waits_for_real_focus_and_a_fresh_frame() {
    let (hub, w, control, _frames, claim) = activation_fixture();
    w.foreground.store(10, Ordering::Release);
    w.delayed.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    w.foreground.store(0, Ordering::Release);
    w.focused.store(true, Ordering::Release); // heartbeat tolerates a NULL foreground
    hub.lock().test_now = Some(250_000);
    control.pending_status();
    assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, 0);
    w.foreground.store(WINDOW.hwnd as u64, Ordering::Release);
    control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    paint_phone_sample(&hub, &control, 300_000, 300_000, false);
    assert_eq!(
        control.pending_status().unwrap().str_at("type"),
        Some("acquired")
    );
    assert_eq!(w.restores.load(Ordering::Acquire), 0);
    assert_eq!(w.activations.load(Ordering::Acquire), 1);
}

#[test]
fn uipi_other_foreground_cancels_queued_restore_before_raise() {
    let (hub, w, control, _frames, claim) = activation_fixture();
    w.foreground.store(10, Ordering::Release);
    w.minimized.store(true, Ordering::Release);
    w.restoring.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    assert_eq!(w.restores.load(Ordering::Acquire), 1);
    w.foreground.store(11, Ordering::Release);
    w.minimized.store(false, Ordering::Release);
    hub.lock().test_now = Some(300_000);
    assert_eq!(
        control.pending_status().unwrap().str_at("blockReason"),
        Some("focus_lost")
    );
    assert_eq!(w.activations.load(Ordering::Acquire), 0);
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
}

#[cfg(windows)]
#[test]
fn elevated_foreground_denial_preserves_protection_and_releases_channel_locks() {
    for delayed in [false, true] {
        let (hub, w, control, frames, claim) = activation_fixture();
        w.foreground.store(10, Ordering::Release);
        w.elevated_owner.store(true, Ordering::Release);
        w.refused.store(true, Ordering::Release);
        w.delayed.store(delayed, Ordering::Release);
        let reply = control.reply(&claim).unwrap();
        let denied = if delayed {
            assert!(reply.is_none());
            assert!(hub.state.try_lock().is_ok());
            assert!(hub.input.try_lock().is_ok());
            assert!(control.lease.live.try_lock().is_ok());
            assert!(frames.lease.live.try_lock().is_ok());
            hub.lock().test_now = Some(800_000);
            control.pending_status().unwrap()
        } else {
            reply.unwrap()
        };
        assert_eq!(denied.str_at("blockReason"), Some("elevated_window"));
        assert_eq!(denied.str_at("protection"), Some("elevated_window"));
        assert_eq!(denied.str_at("protectionScope"), Some("target"));
        assert_eq!(denied.bool_at("inputReady"), Some(false));
        assert_ne!(denied.bool_at("mediaProtected"), Some(true));
        assert_eq!(w.activations.load(Ordering::Acquire), 1);
        assert_eq!(w.injections.load(Ordering::Acquire), 0);
        assert!(hub.lock().active.as_ref().unwrap().activation.is_none());
    }
}

#[test]
fn uipi_delayed_foreground_timeout_retires_intent() {
    let (hub, window, control, _frames, claim) = activation_fixture();
    window.delayed.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    // Another connection can still access the media state, input guard
    // and both lease locks while a native foreground claim is outstanding.
    assert!(hub.state.try_lock().is_ok());
    assert!(hub.input.try_lock().is_ok());
    assert!(control.lease.live.try_lock().is_ok());
    assert!(_frames.lease.live.try_lock().is_ok());
    hub.lock().test_now = Some(800_000);
    let result = control.pending_status().unwrap();
    assert_eq!(result.str_at("blockReason"), Some("activate_failed"));
    window.focused.store(true, Ordering::Release);
    control.pending_status();
    paint_phone_sample(&hub, &control, 850_000, 850_000, false);
    control.pending_status();
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert!(active.lease.is_none() && active.activation.is_none());
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
}

#[test]
fn first_selection_confirms_late_foreground_without_another_raise() {
    let (hub, window, control, _frames, mut claim) = activation_fixture();
    hub.lock().active.as_mut().unwrap().next_lease = 0;
    claim.remove("activate");
    claim.set("automatic", false.into());
    window.delayed.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    hub.lock().test_now = Some(550_000);
    control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().activation.is_some());
    window.focused.store(true, Ordering::Release);
    control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    paint_phone_sample(&hub, &control, 600_000, 600_000, false);
    assert_eq!(
        control.pending_status().unwrap().str_at("type"),
        Some("acquired")
    );
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
}

#[test]
fn uipi_delayed_confirmation_requires_new_paint() {
    let (hub, window, control, _frames, claim) = activation_fixture();
    window.delayed.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    for t in [210_000, 220_000] {
        hub.lock().test_now = Some(t);
        control.pending_status();
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    }
    window.focused.store(true, Ordering::Release);
    control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    paint_phone_sample(&hub, &control, 250_000, 219_000, false);
    control.pending_status();
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    paint_phone_sample(&hub, &control, 270_000, 270_000, false);
    assert_eq!(
        control.pending_status().unwrap().str_at("type"),
        Some("acquired")
    );
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
    assert_eq!(window.injections.load(Ordering::Acquire), 0);
}

#[test]
fn uipi_refusal_recovers_passively_unless_local_takeover() {
    for takeover in [false, true] {
        let (hub, window, control, _frames, mut claim) = activation_fixture();
        window.refused.store(true, Ordering::Release);
        let denied = control.reply(&claim).unwrap().unwrap();
        assert_eq!(denied.str_at("blockReason"), Some("foreground_locked"));
        assert_ne!(denied.bool_at("mediaProtected"), Some(true));
        for t in [400_000, 600_000] {
            hub.lock().test_now = Some(t);
            let ping = control.reply(&response("ping")).unwrap().unwrap();
            assert_eq!(ping.bool_at("inputReady"), Some(false));
        }
        window.focused.store(true, Ordering::Release);
        window.local.store(takeover, Ordering::Release);
        control.reply(&response("ping")).unwrap();
        window.local.store(false, Ordering::Release);
        hub.lock().test_now = Some(800_000);
        control.reply(&response("ping")).unwrap();
        claim.remove("activate");
        claim.set("claim_id", Json::Int(3));
        assert_ne!(
            control.reply(&claim).unwrap().unwrap().str_at("type"),
            Some("acquired")
        );
        let frame = paint_phone_sample(&hub, &control, 900_000, 900_000, false);
        claim.set("frameId", Json::Int(frame));
        claim.set("claim_id", Json::Int(4));
        let reply = control.reply(&claim).unwrap().unwrap();
        if takeover {
            assert_eq!(reply.str_at("error"), Some("local_input"));
        } else {
            assert_eq!(reply.str_at("type"), Some("acquired"));
        }
        assert_eq!(window.activations.load(Ordering::Acquire), 1);
        assert_eq!(window.injections.load(Ordering::Acquire), 0);
    }
}

#[test]
fn uipi_three_restore_paths_fail_closed_and_host_dominates() {
    for reason in [
        "elevated_window",
        "identity_unknown",
        "activate_failed",
        "foreground_busy",
    ] {
        for route in 0..3 {
            let (hub, w, control, _frames, claim) = activation_fixture();
            w.minimized.store(true, Ordering::Release);
            match reason {
                "elevated_window" => &w.elevated,
                "identity_unknown" => &w.unknown,
                "activate_failed" => &w.disabled,
                _ => &w.busy,
            }
            .store(true, Ordering::Release);
            hub.lock().authority.negotiated = true;
            match route {
                0 => {
                    hub.lock().restore_selected_window(200_000);
                    assert_eq!(
                        hub.lock().active.as_ref().unwrap().input_paused,
                        Some(reason)
                    );
                }
                1 => {
                    let mut request = claim.clone();
                    request.set("type", "restoreWindow".into());
                    let reply = control.reply(&request).unwrap().unwrap();
                    assert_eq!(reply.str_at("error"), Some(reason));
                }
                _ => {
                    let reply = control.reply(&claim).unwrap().unwrap();
                    assert_eq!(reply.str_at("blockReason"), Some(reason));
                }
            }
            if reason == "elevated_window" {
                let ping = control.reply(&response("ping")).unwrap().unwrap();
                assert_eq!(ping.str_at("protectionScope"), Some("target"));
                assert_eq!(ping.str_at("blockReason"), Some(reason));
                assert_ne!(ping.bool_at("mediaProtected"), Some(true));
                let mut host = response("pong");
                hub.lock().target_status(&mut host, true, 200_000);
                assert_eq!(host.str_at("protectionScope"), Some("host"));
                assert_eq!(host.bool_at("mediaProtected"), Some(true));
            }
            assert_eq!(w.restores.load(Ordering::Acquire), 0);
            assert_eq!(w.activations.load(Ordering::Acquire), 0);
            assert_eq!(w.injections.load(Ordering::Acquire), 0);
        }
    }
}

#[test]
fn uipi_cleanup_fences_old_grant_until_owned_releases_succeed() {
    struct Failing(Arc<Mutex<Vec<Held>>>, Arc<AtomicBool>);
    impl InputController for Failing {
        fn execute(&mut self, _: WindowId, _: &Event) -> io::Result<()> {
            Ok(())
        }
        fn release(&mut self, h: Held) -> io::Result<()> {
            self.0.lock().unwrap().push(h);
            if h == Held::Mouse(0) && self.1.load(Ordering::Acquire) {
                Err(ErrorKind::WouldBlock.into())
            } else {
                Ok(())
            }
        }
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let held = Arc::new(AtomicBool::new(true));
    let hub = MediaChannels::new(Fixture, Failing(log.clone(), held.clone()));
    hub.lock().test_now = Some(0);
    let (control, _frames, _) = hub.test_hold(&[Held::Key(17), Held::Mouse(0)]);
    let generation = paint_for_input(&hub);
    let grant = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    assert!(grant.str_at("leaseId").is_some());
    hub.lock().active.as_mut().unwrap().ordered = true;
    let selected = control
        .reply(&select(2, SECOND, "switch"))
        .unwrap()
        .unwrap();
    assert_eq!(selected.str_at("blockReason"), Some("cleanup_pending"));
    assert_eq!(*log.lock().unwrap(), [Held::Mouse(0), Held::Key(17)]);
    {
        let s = hub.lock();
        assert_eq!(s.media.cleanup_remaining(), 1);
        let a = s.active.as_ref().unwrap();
        assert_eq!(a.window, SECOND);
        assert!(a.lease.is_none() && a.binding.grant.is_none() && a.gesture.is_none());
    }
    let mut new = submit("acquire", selected.int_at("epoch").unwrap(), "");
    new.set("media_epoch", Json::Int(2));
    new.set("windowId", window_id(SECOND).into());
    assert_eq!(
        control.reply(&new).unwrap().unwrap().str_at("blockReason"),
        Some("cleanup_pending")
    );
    held.store(false, Ordering::Release);
    hub.lock().test_now = Some(300_000);
    control.reply(&response("ping")).unwrap();
    assert_eq!(hub.lock().media.cleanup_remaining(), 0);
    assert_eq!(
        *log.lock().unwrap(),
        [Held::Mouse(0), Held::Key(17), Held::Mouse(0)]
    );
    let frame = paint_phone_sample(&hub, &control, 400_000, 400_000, false);
    new.set("frameId", Json::Int(frame));
    assert_eq!(
        control.reply(&new).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
}

#[test]
fn uipi_old_leave_up_and_claim_cannot_revoke_reentered_owner() {
    let (hub, window, old, frames, old_claim) = activation_fixture();
    assert!(old.reply(&old_claim).unwrap().is_none());
    drop(frames);
    let (control, _frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let mut next = submit("acquire", generation, "");
    next.set("claim_id", Json::Int(5));
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    let grant = control.reply(&next).unwrap().unwrap();
    let lease = grant.str_at("leaseId").unwrap();
    for kind in [
        "leave",
        "mouse_up",
        "releaseTargetInput",
        "acquire",
        "painted",
    ] {
        let mut stale = old_claim.clone();
        stale.set("type", kind.into());
        stale.set("leaseId", "obsolete".into());
        stale.set("ack", Json::Int(1));
        let _ = old.reply(&stale);
        let _ = control.reply(&stale);
        assert_eq!(
            hub.lock().active.as_ref().unwrap().lease.as_deref(),
            Some(lease)
        );
    }
    assert_eq!(window.injections.load(Ordering::Acquire), 0);
}

#[test]
fn explicit_activation_waits_for_a_fresh_foreground_paint() {
    let (hub, window, control, _frames, claim) = activation_fixture();
    for t in [400_000, 600_000, 800_000] {
        hub.lock().test_now = Some(t);
        assert_eq!(
            control
                .reply(&response("ping"))
                .unwrap()
                .unwrap()
                .bool_at("inputReady"),
            Some(false)
        );
    }
    let mut passive = claim.clone();
    passive.remove("activate");
    assert_eq!(
        control.reply(&passive).unwrap().unwrap().str_at("error"),
        Some("focus_lost")
    );
    passive.set("activate", false.into());
    passive.set("automatic", false.into());
    assert_eq!(
        control.reply(&passive).unwrap().unwrap().str_at("error"),
        Some("focus_lost")
    );
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
    assert!(control.reply(&claim).unwrap().is_none());
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
    assert!(control.reply(&claim).unwrap().is_none());
    for (now, sampled, cached) in [(810_000, 790_000, false), (820_000, 820_000, true)] {
        paint_phone_sample(&hub, &control, now, sampled, cached);
        assert_ne!(
            control
                .pending_status()
                .as_ref()
                .and_then(|v| v.str_at("type")),
            Some("acquired")
        );
        let ping = control.reply(&response("ping")).unwrap().unwrap();
        assert_eq!(ping.str_at("state"), Some("VIEWING"));
        assert_eq!(ping.bool_at("inputReady"), Some(false));
    }
    paint_phone_sample(&hub, &control, 830_000, 830_000, false);
    let granted = control.pending_status().unwrap();
    assert_eq!(granted.str_at("type"), Some("acquired"));
    assert_eq!(granted.int_at("claim_id"), Some(2));
    assert_eq!(granted.str_at("inputAck"), Some("lease-v1"));
    assert!(granted.str_at("leaseId").is_some());
    assert_eq!(granted.str_at("state"), Some("CONTROLLING"));
    assert_eq!(granted.bool_at("inputReady"), Some(true));
    let ping = control.reply(&response("ping")).unwrap().unwrap();
    assert_eq!(ping.str_at("state"), Some("CONTROLLING"));
    assert_eq!(ping.bool_at("inputReady"), Some(true));
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
}

#[test]
fn explicit_activation_restores_once_and_handles_occlusion() {
    for reason in ["minimized", "occluded"] {
        let (hub, window, control, _frames, claim) = activation_fixture();
        if reason == "minimized" {
            window.minimized.store(true, Ordering::Release);
            window.restoring.store(true, Ordering::Release);
            hub.lock().test_now = Some(400_000);
            assert_eq!(
                control.pending_status().unwrap().str_at("targetState"),
                Some("minimized")
            );
        } else {
            window.focused.store(true, Ordering::Release);
            hub.lock().revoke_input("occluded");
        }
        assert!(control.reply(&claim).unwrap().is_none());
        if reason == "minimized" {
            assert_eq!(window.restores.load(Ordering::Acquire), 1);
            assert_eq!(window.activations.load(Ordering::Acquire), 0);
            window.minimized.store(false, Ordering::Release);
            hub.lock().test_now = Some(600_000);
            let _ = control.pending_status();
        }
        assert_eq!(window.activations.load(Ordering::Acquire), 1);
        paint_phone_sample(&hub, &control, 610_000, 610_000, false);
        assert_eq!(
            control.pending_status().unwrap().str_at("type"),
            Some("acquired")
        );
        assert_eq!(window.activations.load(Ordering::Acquire), 1);
    }
}

#[test]
fn explicit_activation_denies_hard_blocks_and_windows_refusal() {
    for reason in [
        "elevated_window",
        "local_input",
        "protected",
        "foreground_locked",
    ] {
        let (hub, window, control, _frames, claim) = activation_fixture();
        match reason {
            "elevated_window" => window.elevated.store(true, Ordering::Release),
            "local_input" => window.local.store(true, Ordering::Release),
            "protected" => hub.lock().desktop_available = Arc::new(|| false),
            _ => window.refused.store(true, Ordering::Release),
        }
        let denied = control.reply(&claim).unwrap().unwrap();
        assert_eq!(denied.str_at("error"), Some(reason));
        assert_eq!(denied.bool_at("inputReady"), Some(false));
        assert_eq!(denied.str_at("state"), Some("VIEWING"));
        assert_eq!(denied.int_at("claim_id"), Some(2));
        assert!(denied.get("leaseId").is_none());
        let _ = control.pending_status();
        assert_eq!(
            window.activations.load(Ordering::Acquire),
            u64::from(reason == "foreground_locked")
        );
        assert_eq!(window.restores.load(Ordering::Acquire), 0);
        assert!(hub
            .lock()
            .active
            .as_ref()
            .is_none_or(|active| active.lease.is_none()));
    }
}

#[test]
fn explicit_activation_expires_if_windows_keeps_the_window_minimized() {
    let (hub, window, control, _frames, claim) = activation_fixture();
    window.minimized.store(true, Ordering::Release);
    window.restoring.store(true, Ordering::Release);
    assert!(control.reply(&claim).unwrap().is_none());
    hub.lock().test_now = Some(200_000 + SELECT_RESTORE_GRACE_US);
    let failed = control.pending_status().unwrap();
    assert_eq!(failed.str_at("error"), Some("minimized"));
    assert_eq!(failed.bool_at("inputReady"), Some(false));
    assert_eq!(failed.int_at("claim_id"), Some(2));
    let _ = control.reply(&claim);
    window.minimized.store(false, Ordering::Release);
    hub.lock().test_now = Some(1_500_000);
    let _ = control.pending_status();
    assert_eq!(window.restores.load(Ordering::Acquire), 1);
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
}

#[test]
fn explicit_activation_never_survives_a_new_local_interruption_or_route() {
    for change in ["physical", "frames", "target", "timeout"] {
        let (hub, window, control, frames, claim) = activation_fixture();
        let mut wrong = claim.clone();
        wrong.set("windowId", window_id(SECOND).into());
        assert!(control.reply(&wrong).is_err());
        assert_eq!(window.activations.load(Ordering::Acquire), 0);
        assert!(control.reply(&claim).unwrap().is_none());
        match change {
            "physical" => {
                window.local.store(true, Ordering::Release);
                let _ = control.pending_status();
                window.local.store(false, Ordering::Release);
            }
            "frames" => {
                drop(frames);
                let replacement = hub
                    .connect("fixture", Arc::new(ChannelLease::new()), false)
                    .unwrap();
                replacement
                    .attach_phone(&select(2, WINDOW, "restore"), None, true)
                    .unwrap();
                paint_phone_sample(&hub, &control, 220_000, 220_000, false);
                let _ = control.pending_status();
                assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
                continue;
            }
            "target" => {
                control.reply(&select(2, SECOND, "change")).unwrap();
                paint_phone_sample(&hub, &control, 220_000, 220_000, false);
                let _ = control.pending_status();
                let state = hub.lock();
                let active = state.active.as_ref().unwrap();
                assert_eq!(active.window, SECOND);
                assert!(active.activation.is_none() && active.lease.is_none());
                continue;
            }
            _ => hub.lock().test_now = Some(4_000_000),
        }
        let _ = control.pending_status();
        paint_phone_sample(&hub, &control, 4_010_000, 4_010_000, false);
        assert_ne!(
            control
                .pending_status()
                .as_ref()
                .and_then(|v| v.str_at("type")),
            Some("acquired")
        );
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    }
}

fn check_unsequenced_reacquire(
    backend: WindowHealth,
    pause_reason: &'static str,
    interrupt: impl FnOnce(&MediaChannels, &Connection),
    recover: impl FnOnce(&MediaChannels, &Connection) -> u64,
) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let hub = MediaChannels::new(
        backend,
        CountedInput {
            log: log.clone(),
            gate: Arc::new(AtomicBool::new(true)),
            interrupt_on_enter: false,
        },
    );
    hub.lock().test_now = Some(0);
    let (control, _frames, _permit) = hub.test_hold(&[Held::Key(0x10)]);
    let generation = paint_for_input(&hub);
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.ordered = true;
        active.captured_at = Some(0);
        active.sent_at = None;
    }
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    let mut claim = submit("acquire", generation, "");
    claim.remove("seq");
    claim.remove("leaseId");
    let acquired = control.reply(&claim).unwrap().unwrap();
    assert_eq!(acquired.str_at("type"), Some("acquired"));
    let first_lease = acquired.str_at("leaseId").unwrap();
    let controlling = control.pending_status().unwrap();
    assert_eq!(controlling.str_at("state"), Some("CONTROLLING"));
    assert_eq!(controlling.bool_at("inputReady"), Some(true));

    interrupt(&hub, &control);
    let paused = control.pending_status().unwrap();
    let pong = control.reply(&response("ping")).unwrap().unwrap();
    let lease_revoked = hub.lock().active.as_ref().unwrap().lease.is_none();
    let released = log.lock().unwrap().clone();
    let now = recover(&hub, &control);
    let frame = paint_phone_sample(&hub, &control, now, now, false);
    claim.set("frameId", Json::Int(frame));
    claim.set("claim_id", Json::Int(2));
    let ready = control.pending_status().unwrap();
    let reacquired = control.reply(&claim);

    assert_eq!(
        paused.str_at("state"),
        Some("VIEWING"),
        "reacquire returned {reacquired:?}"
    );
    assert_eq!(paused.bool_at("inputReady"), Some(false));
    assert_eq!(paused.str_at("inputPaused"), Some(pause_reason));
    assert_eq!(pong.str_at("state"), Some("VIEWING"));
    assert_eq!(pong.bool_at("inputReady"), Some(false));
    assert_eq!(pong.str_at("inputPaused"), Some(pause_reason));
    assert!(lease_revoked);
    assert_eq!(
        released,
        [Event::Down(Held::Key(0x10)), Event::Up(Held::Key(0x10))]
    );
    assert_eq!(ready.str_at("state"), Some("VIEWING"));
    assert_eq!(ready.bool_at("inputReady"), Some(true));
    let reacquired = reacquired.unwrap().unwrap();
    assert_eq!(reacquired.str_at("type"), Some("acquired"));
    assert_ne!(reacquired.str_at("leaseId"), Some(first_lease));
}

#[test]
fn short_focus_loss_revokes_input_and_accepts_an_unsequenced_reacquire() {
    let backend = WindowHealth::default();
    let focus = backend.state.clone();
    check_unsequenced_reacquire(
        backend,
        "focus_lost",
        |hub, _| {
            hub.lock().test_now = Some(10_000);
            focus.store(4, Ordering::Release);
        },
        |hub, control| {
            hub.lock().test_now = Some(70_000);
            focus.store(0, Ordering::Release);
            let recovering = control.reply(&response("ping")).unwrap().unwrap();
            assert_eq!(recovering.bool_at("inputReady"), Some(false));
            71_000
        },
    );
}

#[test]
fn cached_paint_revokes_input_and_accepts_an_unsequenced_reacquire() {
    check_unsequenced_reacquire(
        WindowHealth::default(),
        "stale_frame",
        |hub, control| {
            paint_phone_sample(hub, control, 20_000, 0, true);
        },
        |_, _| 30_000,
    );
}

#[test]
fn stalled_capture_and_cancelled_claims_never_keep_or_restore_authority() {
    let (hub, window, control, _frames, claim) = activation_fixture();
    assert!(control.reply(&claim).unwrap().is_none());
    let mut cancel = claim.clone();
    cancel.set("type", "releaseTargetInput".into());
    assert_eq!(
        control.reply(&cancel).unwrap().unwrap().str_at("type"),
        Some("released")
    );
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("error"),
        Some("stale_claim")
    );
    assert_eq!(window.activations.load(Ordering::Acquire), 1);
    let frame = paint_phone_sample(&hub, &control, 500_000, 500_000, false);
    let mut next = claim.clone();
    next.remove("activate");
    next.set("claim_id", Json::Int(3));
    next.set("frameId", Json::Int(frame));
    assert_eq!(
        control.reply(&next).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
    assert!(control.reply(&cancel).is_err());
    let mut state = hub.lock();
    assert!(state.active.as_ref().unwrap().lease.is_some());
    state.waiting = true;
    state.capture_started = Some(500_000);
    state.check_deadline(1_500_000).unwrap();
    let active = state.active.as_ref().unwrap();
    assert!(active.lease.is_none() && active.presented.is_none());
    assert_eq!(active.input_paused, Some("capture_wait"));
}

#[test]
fn control_denials_are_correlated_and_diagnostics_are_scoped() {
    let (hub, window, control, frames, mut claim) = activation_fixture();
    claim.set("value", "never-log-this".into());
    window.local.store(true, Ordering::Release);
    let denied = control.reply(&claim).unwrap().unwrap();
    assert_eq!(denied.int_at("claim_id"), Some(2));
    assert_eq!(denied.str_at("error"), Some("local_input"));
    drop(frames);
    let error = control.reply(&claim).unwrap_err();
    let reply = control.rejection(&claim, error);
    assert_eq!(reply.int_at("claim_id"), Some(2));
    assert_eq!(reply.str_at("error"), Some("disconnected"));
    for _ in 0..600 {
        hub.lock().record("denied", "disconnected", Some(2));
    }
    let entries = hub.remote_diagnostic_snapshot();
    assert_eq!(entries.len(), 512);
    assert!(entries
        .iter()
        .all(|e| e.contains("disconnected") && !e.contains("never-log-this")));
    hub.lock().test_now = Some(61_000_000);
    assert!(hub.remote_diagnostic_snapshot().is_empty());
}

#[test]
fn uninterrupted_static_paint_survives_ten_minutes_and_claim_lag_is_bounded() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    hub.lock().active.as_mut().unwrap().ordered = true;
    let old = paint_phone_sample(&hub, &control, 0, 0, false);
    let mut claim = submit("acquire", generation, "");
    for i in 1..=24 {
        paint_phone_sample(&hub, &control, i * 70_000, i * 70_000, false);
    }
    claim.set("frameId", Json::Int(old + 50));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("error"),
        Some("stale_frame")
    );
    claim.set("frameId", Json::Int(old));
    claim.set("claim_id", Json::Int(2));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("type"),
        Some("acquired")
    );
    for now in [3_000_000, 60_000_000, 600_000_000] {
        hub.lock().test_now = Some(now);
        let pong = control.reply(&response("ping")).unwrap().unwrap();
        assert_eq!(pong.bool_at("inputReady"), Some(true));
        assert_eq!(pong.str_at("state"), Some("CONTROLLING"));
        assert_eq!(pong.get("inputPaused"), None);
    }
}

#[test]
fn b1_wheel_totals_ignore_duplicates_and_retired_directions() {
    let first = WheelSample {
        gesture: 7,
        direction: 1,
        sample: 1,
        total: 32,
        horizontal: false,
    };
    let final_sample = WheelSample {
        sample: 5,
        total: 900,
        ..first
    };
    let reverse = WheelSample {
        direction: 2,
        sample: 6,
        total: -72,
        ..first
    };
    assert_eq!(first.delta(None).unwrap(), 32);
    assert_eq!(final_sample.delta(Some(first)).unwrap(), 868);
    assert_eq!(final_sample.delta(Some(final_sample)).unwrap(), 0);
    assert_eq!(reverse.delta(Some(final_sample)).unwrap(), -72);
    assert_eq!(final_sample.delta(Some(reverse)).unwrap(), 0);
}

fn r2_scene() -> (
    MediaChannels,
    ActivationWindow,
    Connection,
    Connection,
    Json,
    Json,
) {
    let window = ActivationWindow::default();
    window.focused.store(true, Ordering::Release);
    let hub = MediaChannels::new(window.clone(), window.clone());
    let (control, frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    control.viewer_hello(&Json::object([
        ("continuity", "v1".into()),
        ("authority", "scene-v1".into()),
    ]));
    {
        let mut state = hub.lock();
        assert!(state.authority.negotiated);
        let active = state.active.as_mut().unwrap();
        active.ordered = true;
        active.local_pointer = true;
    }
    let seq = paint_phone_sample(&hub, &control, 0, 0, false);
    let mut packet = submit("acquire", generation, "");
    packet.set("frameId", Json::Int(seq));
    let grant = control.reply(&packet).unwrap().unwrap();
    assert_eq!(grant.str_at("type"), Some("acquired"));
    packet.set("leaseId", grant.get("leaseId").unwrap().clone());
    packet.set("type", "move".into());
    packet.set("x", Json::Int(0));
    packet.set("y", Json::Int(1));
    (hub, window, control, frames, packet, grant)
}

fn follow_probe(hub: &MediaChannels, now: u64) -> Json {
    let mut state = hub.lock();
    state.test_now = Some(now);
    state.refresh_target(now);
    let mut reply = response("targetStatus");
    state.target_status(&mut reply, false, now);
    reply
}

#[test]
fn follow_rejects_selection_after_original_click_deadline() {
    let (hub, window, control, _frames, mut tap, _) = r2_scene();
    hub.lock().test_now = Some(0);
    tap.set("type", "tap".into());
    tap.set("value", "left".into());
    control.reply(&tap).unwrap().unwrap();
    window.focused.store(false, Ordering::Release);
    window
        .foreground
        .store(SECOND.hwnd as u64, Ordering::Release);
    follow_probe(&hub, 3_300_000);
    let status = follow_probe(&hub, 3_460_000);
    let event = status.get("autoFollow").unwrap();
    let mut req = select(2, SECOND, "delayed");
    req.set("followSeq", event.get("seq").unwrap().clone());
    req.set("sessionRev", status.get("sessionRev").unwrap().clone());
    req.set("targetRev", status.get("targetRev").unwrap().clone());
    hub.lock().test_now = Some(3_499_999);
    assert!(hub.lock().accepts_follow(&req, Some(SECOND)));
    hub.lock().test_now = Some(3_500_001);
    assert_eq!(
        control.reply(&req).unwrap().unwrap().str_at("error"),
        Some("follow_cancelled")
    );
    assert_eq!(hub.lock().active.as_ref().unwrap().window, WINDOW);
}

#[test]
fn follow_click_revokes_before_suggestion_and_returns_after_destruction() {
    for destroyed in [false, true] {
        let (hub, window, control, _frames, mut tap, grant) = r2_scene();
        tap.set("type", "tap".into());
        tap.set("value", "left".into());
        assert_eq!(
            control.reply(&tap).unwrap().unwrap().str_at("type"),
            Some("ack")
        );
        window.focused.store(false, Ordering::Release);
        window
            .foreground
            .store(SECOND.hwnd as u64, Ordering::Release);
        let lost = follow_probe(&hub, 3_300_000);
        assert_eq!(lost.str_at("targetState"), Some("focus_lost"));
        assert!(lost.get("autoFollow").is_none());
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
        let status = follow_probe(&hub, 3_460_000);
        let event = status.get("autoFollow").unwrap();
        assert_eq!(event.str_at("sourceId"), Some(window_id(WINDOW).as_str()));
        assert_eq!(event.str_at("targetId"), Some(window_id(SECOND).as_str()));
        assert_eq!(event.int_at("epoch"), grant.int_at("epoch"));
        assert!(status.int_at("statusSeq") > lost.int_at("statusSeq"));
        assert!(follow_probe(&hub, 3_470_000).get("autoFollow").is_none());
        let mut req = select(2, SECOND, "follow");
        req.set("followSeq", event.get("seq").unwrap().clone());
        assert!(!hub.lock().accepts_follow(&req, Some(SECOND)));
        req.set("sessionRev", status.get("sessionRev").unwrap().clone());
        req.set("targetRev", status.get("targetRev").unwrap().clone());
        let selected = control.reply(&req).unwrap().unwrap();
        assert!(selected.get("error").is_none(), "{selected:?}");
        assert_ne!(selected.int_at("epoch"), grant.int_at("epoch"));
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
        assert_eq!(window.activations.load(Ordering::Acquire), 0);
        window.destroyed_second.store(destroyed, Ordering::Release);
        window.foreground.store(27, Ordering::Release);
        assert!(follow_probe(&hub, 3_700_000).get("sourceReady").is_none());
        assert!(follow_probe(&hub, 3_900_000).get("sourceReady").is_none());
        window
            .foreground
            .store(WINDOW.hwnd as u64, Ordering::Release);
        assert!(follow_probe(&hub, 4_000_000).get("sourceReady").is_none());
        let status = follow_probe(&hub, 4_200_000);
        let back = status.get("sourceReady").unwrap();
        assert_eq!(back.str_at("sourceId"), Some(window_id(WINDOW).as_str()));
        assert_eq!(back.str_at("targetId"), Some(window_id(SECOND).as_str()));
        assert_eq!(back.int_at("epoch"), selected.int_at("epoch"));
        let mut req = select(3, WINDOW, "back");
        req.set("followSeq", back.get("seq").unwrap().clone());
        req.set("sessionRev", status.get("sessionRev").unwrap().clone());
        req.set("targetRev", status.get("targetRev").unwrap().clone());
        let returned = control.reply(&req).unwrap().unwrap();
        assert!(returned.get("error").is_none(), "{returned:?}");
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
        assert_eq!(window.activations.load(Ordering::Acquire), 0);
    }
}

#[test]
fn follow_requires_primary_click_or_enter_and_expires_at_3500ms() {
    for (kind, value, eligible) in [
        ("tap", "left", true),
        ("tap", "right", false),
        ("key", "Tab", false),
        ("key", "Enter", true),
        ("move", "", false),
        ("mouse_down", "left", true),
        ("mouse_down", "right", false),
    ] {
        for delay in [500_000, 3_500_000, 3_600_000] {
            let (hub, window, control, _frames, mut packet, _) = r2_scene();
            packet.set("type", kind.into());
            packet.set("value", value.into());
            if kind == "mouse_down" {
                packet.set("gestureId", "hold".into());
                packet.set("button", value.into());
            }
            let ack = control.reply(&packet).unwrap().unwrap();
            assert_eq!(ack.str_at("type"), Some("ack"), "{kind} {ack:?}");
            if kind == "mouse_down" {
                packet.set("type", "mouse_up".into());
                packet.set("seq", Json::Int(2));
                assert_eq!(
                    control.reply(&packet).unwrap().unwrap().str_at("type"),
                    Some("ack")
                );
            }
            window.focused.store(false, Ordering::Release);
            window
                .foreground
                .store(SECOND.hwnd as u64, Ordering::Release);
            follow_probe(&hub, delay - 150_000);
            assert_eq!(
                follow_probe(&hub, delay).get("autoFollow").is_some(),
                eligible && delay < 3_500_000,
                "{kind} {value} {delay}"
            );
        }
    }
}

#[test]
fn follow_cancels_on_physical_takeover_or_elevated_foreground() {
    for cause in [
        "local",
        "between_probes",
        "elevated",
        "minimized",
        "before_select",
        "third",
    ] {
        let (hub, window, control, _frames, mut tap, _) = r2_scene();
        tap.set("type", "tap".into());
        tap.set("value", "left".into());
        control.reply(&tap).unwrap().unwrap();
        window
            .foreground
            .store(SECOND.hwnd as u64, Ordering::Release);
        window.focused.store(false, Ordering::Release);
        follow_probe(&hub, 150_000);
        match cause {
            "local" => window.local.store(true, Ordering::Release),
            "between_probes" => window.activity.store(1, Ordering::Release),
            "elevated" => window.elevated_owner.store(true, Ordering::Release),
            "minimized" => window.minimized.store(true, Ordering::Release),
            _ => {}
        }
        let status = follow_probe(&hub, 300_000);
        if matches!(cause, "before_select" | "third") {
            let mut request = select(2, SECOND, "race");
            request.set("sessionRev", status.get("sessionRev").unwrap().clone());
            request.set("targetRev", status.get("targetRev").unwrap().clone());
            request.set(
                "followSeq",
                status
                    .get("autoFollow")
                    .unwrap()
                    .get("seq")
                    .unwrap()
                    .clone(),
            );
            if cause == "third" {
                window.foreground.store(27, Ordering::Release)
            } else {
                window.activity.store(1, Ordering::Release)
            }
            assert_eq!(
                control.reply(&request).unwrap().unwrap().str_at("error"),
                Some("follow_cancelled")
            );
            assert_eq!(hub.lock().active.as_ref().unwrap().window, WINDOW);
        } else {
            assert!(status.get("autoFollow").is_none());
            window.local.store(false, Ordering::Release);
            assert!(follow_probe(&hub, 500_000).get("autoFollow").is_none());
            assert!(follow_probe(&hub, 700_000).get("autoFollow").is_none());
        }
    }
}

#[test]
fn r2_fence_frame_drop_before_state_lock_denies_old_input() {
    let (hub, window, control, frames, packet, _) = r2_scene();
    let mut state = hub.lock();
    let lease = frames.lease.clone();
    let dropping = std::thread::spawn(move || drop(frames));
    while !lease.revoking.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    assert!(*lease.live.lock().unwrap());
    let result = state.input_authorized(&control.lease, |state, now| {
        state.phone_control(&packet, now)
    });
    drop(state);
    dropping.join().unwrap();
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!(window.injections.load(Ordering::Acquire), 0);
}

#[test]
fn r2_fence_bare_leave_cannot_stop_same_generation_successor() {
    let (hub, _, control, _frames, mut packet, _) = r2_scene();
    packet.set("type", "leave".into());
    let mut late = packet.clone();
    late.remove("claim_id");
    late.remove("leaseId");
    late.remove("seq");
    packet.set("type", "release".into());
    assert_eq!(
        control.reply(&packet).unwrap().unwrap().str_at("type"),
        Some("released")
    );
    let seq = paint_phone_sample(&hub, &control, 2, 2, false);
    packet.set("type", "acquire".into());
    packet.set("claim_id", Json::Int(2));
    packet.set("frameId", Json::Int(seq));
    packet.remove("leaseId");
    let next = control.reply(&packet).unwrap().unwrap();
    let id = next.str_at("leaseId").unwrap();
    assert!(control.reply(&late).unwrap().is_none());
    assert_eq!(
        hub.lock().active.as_ref().unwrap().lease.as_deref(),
        Some(id)
    );
    late.set("leaseId", id.into());
    assert_eq!(
        control.reply(&late).unwrap().unwrap().bool_at("left"),
        Some(true)
    );
}

fn assert_left(hub: &MediaChannels, control: &Connection, frames: &Connection, leave: &Json) {
    let reply = control.reply(leave).unwrap().unwrap();
    assert_eq!(reply.str_at("type"), Some("released"));
    assert_eq!(reply.bool_at("left"), Some(true));
    let state = hub.lock();
    assert!(state.active.is_none() && state.selected_window.is_none());
    assert!(state.frames.is_none() && !frames.lease.live());
}

#[test]
fn r2_leave_after_target_release_accepts_owner_with_or_without_retired_lease() {
    for include_lease in [false, true] {
        let (hub, _, control, frames, mut packet, grant) = r2_scene();
        let lease = packet.remove("leaseId").unwrap();
        packet.remove("seq");
        packet.set("type", "releaseTargetInput".into());
        let released = control.reply(&packet).unwrap().unwrap();
        assert_eq!(released.str_at("type"), Some("released"));
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
        packet.set("type", "leave".into());
        packet.set("sessionRev", grant.get("sessionRev").unwrap().clone());
        let mut stale = packet.clone();
        stale.set("leaseId", lease.clone());
        stale.remove("claim_id");
        assert!(control.reply(&stale).unwrap().is_none());
        stale.set("claim_id", Json::Int(99));
        assert!(control.reply(&stale).unwrap().is_none());
        assert!(frames.lease.live());
        if include_lease {
            packet.set("leaseId", lease);
        }
        assert_left(&hub, &control, &frames, &packet);
    }
}

#[test]
fn r2_cancel_pending_restore_then_leave_never_raises_window() {
    let (hub, window, control, frames, mut packet) = activation_fixture();
    window.minimized.store(true, Ordering::Release);
    window.restoring.store(true, Ordering::Release);
    assert!(control.reply(&packet).unwrap().is_none());
    assert!(hub.lock().active.as_ref().unwrap().activation.is_some());
    assert_eq!(window.restores.load(Ordering::Acquire), 1);
    packet.remove("activate");
    packet.set("type", "releaseTargetInput".into());
    let mut bare = packet.clone();
    bare.remove("claim_id");
    assert_eq!(
        control.reply(&bare).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    bare.set("type", "leave".into());
    assert!(control.reply(&bare).unwrap().is_none());
    assert_eq!(
        control.reply(&packet).unwrap().unwrap().str_at("type"),
        Some("released")
    );
    window.minimized.store(false, Ordering::Release);
    hub.lock().test_now = Some(300_000);
    let _ = control.pending_status();
    packet.set("type", "leave".into());
    assert_left(&hub, &control, &frames, &packet);
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
}

#[test]
fn r2_reentered_owner_can_leave_by_claim_after_release() {
    let (hub, _, control, frames, mut packet, _) = r2_scene();
    packet.set("type", "leave".into());
    let old = packet.clone();
    packet.set("type", "release".into());
    assert_eq!(
        control.reply(&packet).unwrap().unwrap().str_at("type"),
        Some("released")
    );
    packet.set("type", "acquire".into());
    packet.remove("leaseId");
    packet.set("claim_id", Json::Int(2));
    packet.set(
        "frameId",
        Json::Int(paint_phone_sample(&hub, &control, 2, 2, false)),
    );
    let next = control.reply(&packet).unwrap().unwrap();
    let lease = next.get("leaseId").unwrap().clone();
    for (claim, id) in [
        (1, old.get("leaseId").unwrap()),
        (1, &lease),
        (2, old.get("leaseId").unwrap()),
    ] {
        let mut stale = old.clone();
        stale.set("claim_id", Json::Int(claim));
        stale.set("leaseId", id.clone());
        assert!(control.reply(&stale).unwrap().is_none());
    }
    packet.set("type", "release".into());
    packet.set("leaseId", lease);
    packet.remove("claim_id");
    assert_eq!(
        control.reply(&packet).unwrap().unwrap().str_at("type"),
        Some("released")
    );
    packet.set("type", "leave".into());
    packet.remove("leaseId");
    assert!(control.reply(&packet).unwrap().is_none());
    assert!(control.reply(&old).unwrap().is_none());
    packet.set("claim_id", Json::Int(2));
    assert_left(&hub, &control, &frames, &packet);
}

#[test]
fn r2_fence_tap_skips_sample_and_move_uses_presented_scene() {
    let (hub, window, control, _frames, mut packet, grant) = r2_scene();
    assert!(grant.get("cursor").is_some());
    let presented = hub.lock().active.as_ref().unwrap().presented.unwrap().0;
    packet.set("type", "tap".into());
    packet.set("value", "left".into());
    let tap = control.reply(&packet).unwrap().unwrap();
    assert_eq!(tap.str_at("type"), Some("ack"), "{tap:?}");
    assert!(tap.get("cursor").is_none());
    assert_eq!(*window.samples.lock().unwrap(), vec![presented]);
    hub.lock().active.as_mut().unwrap().delivered = Some((
        Proof {
            seq: presented.seq + 1,
            ..presented
        },
        0,
    ));
    packet.set("type", "move".into());
    packet.set("seq", Json::Int(2));
    let ack = control.reply(&packet).unwrap().unwrap();
    assert!(ack.get("cursor").is_some());
    assert_eq!(*window.samples.lock().unwrap(), vec![presented, presented]);
}

#[test]
fn b1_established_scene_retires_input_on_frame_disconnect() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    control.viewer_hello(&Json::object([
        ("continuity", "v1".into()),
        ("authority", "scene-v1".into()),
    ]));
    hub.lock().active.as_mut().unwrap().ordered = true;
    let seq = paint_phone_sample(&hub, &control, 0, 0, false);
    let mut claim = submit("acquire", generation, "");
    claim.set("frameId", Json::Int(seq));
    let grant = control.reply(&claim).unwrap().unwrap();
    let lease = grant.str_at("leaseId").unwrap();
    claim.set("type", "presented".into());
    claim.set("baseFrame", Json::Int(seq));
    assert_eq!(
        control.reply(&claim).unwrap().unwrap().str_at("leaseId"),
        Some(lease)
    );
    drop(frames);
    assert_eq!(
        control
            .rejection(&claim, ErrorKind::InvalidData.into())
            .str_at("error"),
        Some("invalid_request")
    );
    for now in [60_000_000, 600_000_000] {
        hub.lock().test_now = Some(now);
        let status = control.reply(&response("ping")).unwrap().unwrap();
        assert_eq!(status.bool_at("inputReady"), Some(false));
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
        let tap = submit("tap", generation, lease);
        assert!(control.reply(&tap).is_err());
    }
}

#[test]
fn same_owner_replaces_frames_and_control_without_claiming_takeover() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (old_control, old_frames, permit) = hub.test_hold(&[]);
    let new_frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    assert!(!old_frames.lease.live() && old_control.lease.live());
    drop(old_frames);
    assert!(new_frames.lease.live());
    assert!(permit
        .write(|| panic!("retired frame route reached the carrier"))
        .is_err());
    let new_control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    assert!(!old_control.lease.live() && !new_frames.lease.live());
    assert!(!old_control.lease.taken_over());
    drop(old_control);
    assert!(new_control.lease.live());
}

#[test]
fn takeover_fences_the_old_control_and_its_frame_route() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = hub.test_hold(&[Held::Key(0x10)]);
    let candidate = Arc::new(ChannelLease::new());
    let rejected = hub.connect_with_takeover("other", candidate.clone(), true, false);
    assert!(matches!(rejected, Err(e) if e.kind() == ErrorKind::AlreadyExists));
    assert!(control.lease.live() && frames.lease.live());
    let successor = hub
        .connect_with_takeover("other", candidate, true, true)
        .unwrap();
    assert!(!control.lease.live() && !frames.lease.live());
    assert!(control.lease.taken_over());
    assert!(permit
        .write(|| panic!("old route wrote after takeover"))
        .is_err());
    assert!(successor.lease.live());
    assert!(hub.lock().active.is_none());
}

struct CountedInput {
    log: Arc<Mutex<Vec<Event>>>,
    gate: Arc<AtomicBool>,
    interrupt_on_enter: bool,
}

impl InputController for CountedInput {
    fn execute(&mut self, _: WindowId, event: &Event) -> io::Result<()> {
        self.log.lock().unwrap().push(event.clone());
        if self.interrupt_on_enter && *event == Event::Down(Held::Key(0x0d)) {
            self.gate.store(false, Ordering::Release);
        }
        Ok(())
    }

    fn release(&mut self, key: Held) -> io::Result<()> {
        self.log.lock().unwrap().push(Event::Up(key));
        Ok(())
    }
}

fn submit(kind: &str, generation: i64, lease: &str) -> Json {
    Json::object([
        ("type", kind.into()),
        ("windowId", window_id(WINDOW).into()),
        ("media_epoch", Json::Int(1)),
        ("generation", Json::Int(generation)),
        ("epoch", Json::Int(generation)),
        ("protection", Json::Int(generation)),
        ("frameId", Json::Int(1)),
        ("claim_id", Json::Int(1)),
        ("seq", Json::Int(1)),
        ("leaseId", lease.into()),
    ])
}

fn paint_for_input(hub: &MediaChannels) -> i64 {
    let mut state = hub.lock();
    state.test_now = Some(0);
    let active = state.active.as_mut().unwrap();
    active.media_epoch = 1;
    active.presented = active.delivered;
    active.proof.session_epoch as i64
}

#[test]
fn geometry_rejections_preserve_request_identity_across_scene_changes() {
    struct Scene;
    impl MediaBackend for Scene {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Fixture.windows()
        }
        fn open(&self, id: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
            Fixture.open(id)
        }
        fn verify_target(&self, id: WindowId) -> io::Result<()> {
            Fixture.verify_target(id)
        }
        fn pin_scene(&self, proof: Proof) -> bool {
            proof.seq == 42
        }
    }
    let hub = MediaChannels::new(Scene, Fixture);
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    {
        let mut state = hub.lock();
        state.authority.negotiated = true;
        let active = state.active.as_mut().unwrap();
        active.ordered = true;
        active.proof.seq = 40;
    }
    let paint = |id: u64| {
        let now = id * 1000;
        assert_eq!(
            paint_phone_sample(&hub, &control, now, now, false),
            id as i64
        );
    };
    paint(41);
    let mut claim = submit("acquire", generation, "");
    claim.set("frameId", Json::Int(41));
    let grant = control.reply(&claim).unwrap().unwrap();
    let lease = grant.str_at("leaseId").unwrap();
    let rev = hub.lock().authority.scene_rev;
    paint(42);
    assert_eq!(hub.lock().authority.scene_rev, rev + 1);
    let check = |reply: &Json, request: &Json| {
        assert_eq!(reply.str_at("type"), Some("rejected"));
        for field in ["windowId", "leaseId", "seq"] {
            assert_eq!(reply.get(field), request.get(field), "{field}");
        }
        assert_eq!(reply.str_at("action"), request.str_at("type"));
    };
    for (index, action) in [
        "resize_window",
        "apply_ratio",
        "restore_window",
        "save_app_ratio",
        "delete_app_ratio",
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = submit(action, generation, lease);
        request.remove("claim_id");
        request.set("sceneRev", Json::Int(rev as i64));
        request.set("frameId", Json::Int(41));
        request.set("seq", Json::Int(index as i64 + 1));
        let stale = control.reply(&request).unwrap().unwrap();
        assert_eq!(stale.str_at("error"), Some("stale_frame"));
        check(&stale, &request);
        check(&rejected(&request, "read_only"), &request);
        check(
            &control.rejection(&request, ErrorKind::InvalidData.into()),
            &request,
        );
    }
    paint(43);
    assert_eq!(
        hub.lock().active.as_ref().unwrap().lease.as_deref(),
        Some(lease)
    );
}

#[cfg(windows)]
#[test]
fn resize_ack_retires_frame_41_before_a_new_grant_for_frame_43() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let claim = |frame| {
        let mut request = submit("acquire", generation, "");
        request.set("frameId", Json::Int(frame));
        request.set("claim_id", Json::Int(frame));
        control.reply(&request).unwrap().unwrap()
    };
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.ordered = true;
        active.proof.seq = 41;
        active.presented = Some((active.proof, 0));
    }
    let first = claim(41);
    let old = first.str_at("leaseId").unwrap();
    let mut ack = submit("ack", generation, old);
    ack.set("action", "resize_window".into());
    ack.set("frameId", Json::Int(41));
    hub.lock().geometry_changed(&mut ack, 0);
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    assert_eq!(ack.bool_at("leaseRevoked"), Some(true));
    assert_eq!(ack.str_at("leaseId"), Some(old));
    let mut stale = submit("save_app_ratio", generation, old);
    stale.set("frameId", Json::Int(41));
    stale.remove("claim_id");
    let denied = control.rejection(&stale, control.reply(&stale).unwrap_err());
    assert_eq!(denied.str_at("error"), Some("lease_revoked"));
    assert_eq!(denied.str_at("leaseId"), Some(old));
    assert_eq!(denied.str_at("action"), Some("save_app_ratio"));
    for action in ["resize_window", "apply_ratio", "restore_window"] {
        stale.set("type", action.into());
        let denied = control.rejection(&stale, control.reply(&stale).unwrap_err());
        assert_eq!(denied.str_at("error"), Some("lease_revoked"));
        assert_eq!(denied.str_at("windowId"), stale.str_at("windowId"));
        assert_eq!(denied.int_at("seq"), Some(1));
        assert_eq!(denied.str_at("leaseId"), Some(old));
        assert_eq!(denied.str_at("action"), Some(action));
    }
    assert_eq!(
        paint_phone_sample(&hub, &control, 10_000, 10_000, false),
        43
    );
    control.reply(&response("ping")).unwrap();
    let fresh = claim(43);
    assert_eq!(fresh.str_at("type"), Some("acquired"), "{fresh:?}");
    assert_ne!(fresh.str_at("leaseId"), Some(old));
    stale.set("type", "resize_window".into());
    let late = control.rejection(&stale, control.reply(&stale).unwrap_err());
    assert_eq!(late.str_at("leaseId"), Some(old));
    assert_eq!(
        hub.lock().active.as_ref().unwrap().lease.as_deref(),
        fresh.str_at("leaseId")
    );
}

#[cfg(windows)]
#[test]
fn window_controls_reject_wrong_lease_and_invalid_dimensions() {
    let hub = MediaChannels::new(
        Fixture,
        CountedInput {
            log: Arc::new(Mutex::new(Vec::new())),
            gate: Arc::new(AtomicBool::new(true)),
            interrupt_on_enter: false,
        },
    );
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let acquired = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    for kind in ["resize_window", "clipboard_read"] {
        assert!(control.reply(&submit(kind, generation, "wrong")).is_err());
    }
    let mut resize = submit(
        "resize_window",
        generation,
        acquired.str_at("leaseId").unwrap(),
    );
    resize.set("width", Json::Int(-1));
    resize.set("height", Json::Int(640));
    assert_eq!(
        control.reply(&resize).unwrap().unwrap().str_at("type"),
        Some("rejected")
    );
}

#[test]
fn explicit_text_receipt_survives_ack_loss_and_duplicate_submission() {
    let gate = Arc::new(AtomicBool::new(true));
    let log = Arc::new(Mutex::new(Vec::new()));
    let hub = MediaChannels::new(
        Fixture,
        CountedInput {
            log: log.clone(),
            gate,
            interrupt_on_enter: false,
        },
    );
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let acquired = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    let mut text = submit("text", generation, acquired.str_at("leaseId").unwrap());
    text.set("value", "\u{4e2d}\u{6587}\n\u{1f642}".into());
    text.set("operationId", "draft-1".into());
    text.set("segmentIndex", Json::Int(0));
    assert_eq!(
        control.reply(&text).unwrap().unwrap().str_at("type"),
        Some("ack")
    );
    assert_eq!(
        control.reply(&text).unwrap().unwrap().str_at("type"),
        Some("operationReceipt")
    );
    let mut query = operation_query(generation);
    query.set("segmentIndex", Json::Int(0));
    let result = control.reply(&query).unwrap().unwrap();
    assert_eq!(result.str_at("operationStatus"), Some("recorded"));
    assert_eq!(log.lock().unwrap().len(), 1);
    let mut key = submit("key", generation, acquired.str_at("leaseId").unwrap());
    key.set("value", "Shift+Enter".into());
    key.set("operationId", "draft-1".into());
    key.set("segmentIndex", Json::Int(0));
    key.set("seq", Json::Int(2));
    assert_eq!(
        control
            .reply(&key)
            .unwrap()
            .unwrap()
            .str_at("operationStatus"),
        Some("conflict")
    );
    key.set("segmentIndex", Json::Int(1));
    assert_eq!(
        control.reply(&key).unwrap().unwrap().str_at("type"),
        Some("ack")
    );
    assert_eq!(
        control.reply(&key).unwrap().unwrap().str_at("type"),
        Some("operationReceipt")
    );
    assert_eq!(log.lock().unwrap().len(), 5);
    hub.lock().test_now = Some(OPERATION_TTL_US);
    assert_eq!(
        control
            .reply(&query)
            .unwrap()
            .unwrap()
            .str_at("operationStatus"),
        Some("unknown")
    );
}

fn operation_query(generation: i64) -> Json {
    Json::object([
        ("type", "operationStatus".into()),
        ("operationId", "draft-1".into()),
        ("windowId", window_id(WINDOW).into()),
        ("media_epoch", Json::Int(1)),
        ("generation", Json::Int(generation)),
    ])
}

fn record_operation_text(control: &Connection, generation: i64) -> Json {
    let acquired = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    let mut text = submit("text", generation, acquired.str_at("leaseId").unwrap());
    text.set("value", "draft".into());
    text.set("operationId", "draft-1".into());
    let receipt = control.reply(&text).unwrap().unwrap();
    assert_eq!(receipt.str_at("type"), Some("ack"));
    receipt
}

#[test]
fn operation_status_requires_current_binding_when_id_is_reused() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _permit) = hub.test_hold(&[]);
    let old_generation = paint_for_input(&hub);
    let old_query = operation_query(old_generation);
    let old_receipt = record_operation_text(&control, old_generation);
    assert_eq!(
        control.reply(&old_query).unwrap().unwrap().get("receipt"),
        Some(&old_receipt)
    );

    // The phone can reattach the same window with the same media epoch.
    let proof = frames
        .attach_phone(&continuity("hello", 0), None, false)
        .unwrap();
    let generation = proof.session_epoch as i64;
    assert_ne!(generation, old_generation);
    {
        let mut state = hub.lock();
        assert!(state.media.submit(
            Frame {
                proof,
                sample_qpc_us: 0,
                config_rev: 1,
                is_keyframe: true,
                payload: vec![1],
            },
            0,
        ));
        state.media.next_frame(0).unwrap();
        assert!(state.media.presented(proof));
        state.active.as_mut().unwrap().presented = Some((proof, 0));
    }
    let receipt = record_operation_text(&control, generation);
    let query = operation_query(generation);
    assert_eq!(
        control.reply(&query).unwrap().unwrap().get("receipt"),
        Some(&receipt)
    );
    assert!(control.reply(&old_query).is_err());
    for field in ["generation", "media_epoch"] {
        let mut incomplete = query.clone();
        incomplete.remove(field);
        assert!(control.reply(&incomplete).is_err(), "missing {field}");
    }
    let mut stale_media = query;
    stale_media.set("media_epoch", Json::Int(2));
    assert!(control.reply(&stale_media).is_err());
}

#[test]
fn operation_status_does_not_cross_control_sessions_when_id_is_reused() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _permit) = hub.test_hold(&[]);
    let old_generation = paint_for_input(&hub);
    let old_query = operation_query(old_generation);
    let old_receipt = record_operation_text(&control, old_generation);
    assert_eq!(
        control.reply(&old_query).unwrap().unwrap().get("receipt"),
        Some(&old_receipt)
    );

    drop(control);
    drop(frames);
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    assert_ne!(generation, old_generation);
    let query = operation_query(generation);
    let empty = control.reply(&query).unwrap().unwrap();
    assert_eq!(empty.str_at("operationStatus"), Some("unknown"));
    assert!(empty.get("receipt").is_none());

    let receipt = record_operation_text(&control, generation);
    assert_ne!(old_receipt, receipt);
    assert_eq!(
        control.reply(&query).unwrap().unwrap().get("receipt"),
        Some(&receipt)
    );
    assert!(control.reply(&old_query).is_err());
}

#[test]
fn visibility_pause_preserves_binding_after_unacknowledged_frame_route_closes() {
    let hub = MediaChannels::new(Fixture, Fixture);
    hub.lock().test_now = Some(0);
    let (control, frames, mut permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.annex = Some(AnnexMode::V1);
        active.presented = None;
    }
    let write = permit.track();
    std::thread::scope(|scope| {
        let (submitted, pending) = mpsc::sync_channel(0);
        let (finish, completion) = mpsc::channel();
        let writer = scope.spawn(move || {
            permit.write_fenced(|commit| {
                commit.submit(|| Ok(()))?;
                submitted.send(()).unwrap();
                completion.recv().unwrap();
                assert!(commit.may_finish());
                Ok(())
            })
        });
        pending.recv().unwrap();
        let pause = control.reply(&continuity("mediaPause", 1));
        let pending = (write.result(), write.cancelled_after_submit());
        finish.send(()).unwrap();
        assert_eq!(
            writer.join().unwrap().unwrap_err().kind(),
            ErrorKind::Interrupted
        );
        assert_eq!(pause.unwrap().unwrap().bool_at("mediaPaused"), Some(true));
        assert_eq!(pending, (None, false));
    });
    assert_eq!(write.result(), Some(true));
    drop(frames);
    hub.lock().test_now = Some(1_600_000);
    hub.revoke_expired();
    let resume = control
        .reply(&continuity("mediaResume", 2))
        .unwrap()
        .unwrap();
    assert_eq!(resume.bool_at("mediaPaused"), Some(false));
    assert_eq!(resume.int_at("generation"), Some(generation));
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    let proof = frames
        .attach_phone(&continuity("hello", 0), Some(AnnexMode::V1), false)
        .unwrap();
    assert_eq!(proof.session_epoch, generation as u64);
    let (requests, captures) = mpsc::sync_channel(1);
    let (_output, frames_rx) = mpsc::channel();
    hub.lock().worker = Some(Worker {
        cancel: Arc::default(),
        requests,
        frames: frames_rx,
    });
    frames
        .deliver(|_, _| panic!("previous frame reached replacement route"))
        .unwrap();
    let first = captures.try_recv().unwrap();
    assert_eq!(first.window, WINDOW);
    assert!(first.annex.is_none() && first.previous.is_none());
}

#[test]
fn interrupted_shift_enter_releases_pressed_keys_in_reverse_order() {
    let gate = Arc::new(AtomicBool::new(true));
    let desktop = gate.clone();
    let log = Arc::new(Mutex::new(Vec::new()));
    let hub = MediaChannels::with_gates(
        Fixture,
        CountedInput {
            log: log.clone(),
            gate,
            interrupt_on_enter: true,
        },
        Arc::default(),
        move || desktop.load(Ordering::Acquire),
    );
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let acquired = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    let mut chord = submit("key", generation, acquired.str_at("leaseId").unwrap());
    chord.set("value", "Shift+Enter".into());
    assert_eq!(
        control.reply(&chord).unwrap().unwrap().str_at("type"),
        Some("rejected")
    );
    assert_eq!(
        *log.lock().unwrap(),
        [
            Event::Down(Held::Key(0x10)),
            Event::Down(Held::Key(0x0d)),
            Event::Up(Held::Key(0x0d)),
            Event::Up(Held::Key(0x10)),
        ]
    );
}

#[test]
fn view_only_denies_acquire_with_a_fresh_painted_frame() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _permit) = hub.test_hold(&[]);
    let generation = paint_for_input(&hub);
    let mut mode = continuity("viewOnly", 0);
    mode.set("viewOnly", Json::Bool(true));
    assert_eq!(
        control.reply(&mode).unwrap().unwrap().bool_at("viewOnly"),
        Some(true)
    );
    let rejected = control
        .reply(&submit("acquire", generation, ""))
        .unwrap()
        .unwrap();
    assert_eq!(rejected.str_at("error"), Some("view_only"));
    assert!(hub.lock().active.as_ref().unwrap().presented.is_some());
}

#[cfg(windows)]
#[test]
fn opening_jpeg_fits_two_fragments_even_for_dense_pixels() {
    use nx_win::in_process::{JpegEncoder, Surface};
    let encoder = JpegEncoder::new().unwrap();
    let mut seed = 1_u32;
    let source = Surface {
        width: 960,
        height: 960,
        sample_us: 0,
        bgra: (0..960 * 960 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect(),
    };
    let preview = NativePipeline::opening_jpeg(&encoder, &source, 1920).unwrap();
    assert!(preview.starts_with(&[0xff, 0xd8]) && preview.ends_with(&[0xff, 0xd9]));
    assert!(preview.len() + 4096 <= 2 * quality::CHUNK_BYTES);
}

#[test]
fn fragmented_delivery_keeps_control_available_and_expires_the_old_frame() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _) = channels(&hub);
    let payload = vec![0x71; 800 * 1024];
    let seed = || {
        let mut state = hub.lock();
        let now = state.now();
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        active.sent_at = Some(now);
        active.written = false;
        active.delivered = Some((active.proof, now));
        active.fragments = Some(Fragments {
            payload: payload.clone(),
            index: 0,
        });
        active.next_at = u64::MAX;
    };
    seed();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut direct, _) = listener.accept().unwrap();
    let mut receiver = crate::mobile_ws::Frames::new(false, quality::CHUNK_BYTES + 34);
    let mut joined = Vec::new();
    while joined.len() < payload.len() {
        frames.send_frame(&mut direct).unwrap();
        let ping = Json::object([("type", "ping".into())]);
        assert_eq!(
            control.reply(&ping).unwrap().unwrap().str_at("type"),
            Some("pong")
        );
        let chunk = receiver
            .recv(
                &mut phone,
                std::time::Instant::now() + std::time::Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(chunk.opcode, 2);
        assert_eq!(&chunk.body[..4], b"NXF1");
        joined.extend_from_slice(&chunk.body[34..]);
    }
    assert_eq!(joined, payload);
    assert!(hub.lock().active.as_ref().unwrap().written);

    seed();
    let mut stale = None;
    frames
        .deliver(|_, permit| {
            stale = Some(permit);
            Ok(())
        })
        .unwrap();
    {
        let mut state = hub.lock();
        let expired = state.now() + crate::remote_media::MAX_AGE_US;
        state.check_deadline(expired).unwrap();
        assert!(state.active.as_ref().unwrap().fragments.is_none());
    }
    assert_eq!(
        stale
            .take()
            .unwrap()
            .write(|| panic!("expired fragment was sent"))
            .unwrap_err()
            .kind(),
        ErrorKind::Interrupted
    );
    assert!(control.lease.live() && frames.lease.live());

    seed();
    frames
        .deliver(|_, permit| {
            stale = Some(permit);
            Ok(())
        })
        .unwrap();
    control
        .reply(&select(2, SECOND, "fragment-switch"))
        .unwrap();
    assert_eq!(
        stale
            .unwrap()
            .write(|| panic!("old epoch was sent"))
            .unwrap_err()
            .kind(),
        ErrorKind::Interrupted
    );
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn cursor_samples_require_negotiation_and_the_current_lease() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (_control, _frames, _permit) = channels(&hub);
    let mut state = hub.lock();
    let active = state.active.as_mut().unwrap();
    let mut ack = Json::object(std::iter::empty::<(&str, Json)>());
    active.local_pointer = true;
    active.sample_pointer(&Fixture, &mut ack);
    assert!(ack.get("cursor").is_none());
    active.local_pointer = false;
    active.lease = Some("lease-test".into());
    active.sample_pointer(&Fixture, &mut ack);
    assert!(ack.get("cursor").is_none());
    active.local_pointer = true;
    active.presented = active.delivered;
    active.sequence = 5;
    active.sample_pointer(&Fixture, &mut ack);
    let sample = ack.get("cursor").unwrap();
    assert_eq!(sample.str_at("leaseId"), Some("lease-test"));
    assert_eq!(sample.get("seq"), Some(&Json::Int(5)));
    assert_eq!(sample.get("x"), Some(&Json::Float(0.2)));
    assert_eq!(sample.get("y"), Some(&Json::Float(0.8)));
}

#[test]
fn blocked_fragment_does_not_delay_input_or_target_switch() {
    use std::io::Read;
    use std::net::{Shutdown, TcpListener};
    use std::time::Duration;

    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, seed) = hub.test_hold(&[]);
    let proof = seed.proof;
    drop(seed);
    let epoch = Json::Int(proof.session_epoch as i64);
    let mut input = Json::object([
        ("type", "acquire".into()),
        ("windowId", window_id(WINDOW).into()),
        ("media_epoch", Json::Int(1)),
        ("epoch", epoch.clone()),
        ("generation", epoch.clone()),
        ("protection", epoch),
        ("frameId", Json::Int(1)),
        ("claim_id", Json::Int(1)),
    ]);
    {
        let mut state = hub.lock();
        let now = state.now();
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        active.presented = Some((proof, now));
        active.delivered = Some((Proof { seq: 2, ..proof }, now));
        active.proof.seq = 3;
        active.fragments = Some(Fragments {
            payload: vec![0x71; 800 * 1024],
            index: 0,
        });
        active.next_at = u64::MAX;
    }
    let lease = control.reply(&input).unwrap().unwrap();
    assert_eq!(lease.str_at("type"), Some("acquired"));
    input.set("type", "move".into());
    input.set("leaseId", lease.get("leaseId").unwrap().clone());
    input.set("seq", Json::Int(1));
    input.set("x", Json::Int(0));
    input.set("y", Json::Int(1));

    let mut packet = None;
    frames
        .deliver(|bytes, permit| {
            assert_eq!(bytes.len(), quality::CHUNK_BYTES + 34);
            packet = Some((bytes.to_vec(), permit));
            Ok(())
        })
        .unwrap();
    let (old_packet, mut permit) = packet.unwrap();
    let write = permit.track();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut carrier, _) = listener.accept().unwrap();
    let mut old_carrier = carrier.try_clone().unwrap();
    let mut receiver = crate::mobile_ws::Frames::new(false, quality::CHUNK_BYTES + 34);
    let (entered, writing) = mpsc::sync_channel(0);
    let (release, blocked) = mpsc::channel();
    let (ack, receipts) = mpsc::channel();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            permit.write_fenced(|commit| {
                entered.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(3)).unwrap();
                crate::mobile_ws::send_media(&mut old_carrier, &old_packet, commit)
            })
        });
        writing.recv().unwrap();
        let control = &control;
        let controller = scope.spawn(move || {
            let movement = control.reply(&input);
            let ping = control.reply(&Json::object([("type", "ping".into())]));
            let selected = control.reply(&select(2, SECOND, "concurrent-switch"));
            ack.send((movement, ping, selected)).unwrap();
        });
        let before_release = receipts.recv_timeout(Duration::from_millis(500));
        let mut new_write = None;
        if before_release.is_ok() {
            {
                let mut state = hub.lock();
                let now = state.now();
                let active = state.active.as_mut().unwrap();
                active.delivered = Some((active.proof, now));
                active.sent_at = Some(now);
                active.fragments = Some(Fragments {
                    payload: vec![0x72; 16],
                    index: 0,
                });
                active.next_at = u64::MAX;
            }
            frames
                .deliver(|bytes, permit| {
                    new_write = Some(permit.write_fenced(|commit| {
                        crate::mobile_ws::send_media(&mut carrier, bytes, commit)
                    }));
                    Ok(())
                })
                .unwrap();
        }
        let before_old_finished =
            receiver.recv(&mut phone, Instant::now() + Duration::from_millis(500));
        let cancelled_before_old_finished = write.result();
        let _ = release.send(());
        let write_result = writer.join().unwrap();
        controller.join().unwrap();
        let (movement, ping, selected) = before_release.expect("control stalled behind media I/O");
        let movement = movement.unwrap().unwrap();
        assert_eq!(movement.str_at("type"), Some("ack"));
        assert!(movement.get("error").is_none());
        assert_eq!(ping.unwrap().unwrap().str_at("type"), Some("pong"));
        assert_eq!(selected.unwrap().unwrap().int_at("media_epoch"), Some(2));
        new_write
            .expect("new binding was held behind the old reservation")
            .unwrap();
        let new_packet = before_old_finished.unwrap();
        assert_eq!(new_packet.opcode, 2);
        assert_eq!(&new_packet.body[..4], b"NXF1");
        assert_eq!(&new_packet.body[4..12], &2u64.to_be_bytes());
        assert_eq!(cancelled_before_old_finished, Some(false));
        carrier.shutdown(Shutdown::Write).unwrap();
        phone
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut unexpected = Vec::new();
        phone.read_to_end(&mut unexpected).unwrap();
        assert!(unexpected.is_empty(), "retired binding committed bytes");
        assert_eq!(write_result.unwrap_err().kind(), ErrorKind::Interrupted);
        assert_eq!(write.result(), Some(false));
    });
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        assert_eq!(active.window, SECOND);
        assert!(active.fragments.is_none() && active.written);
        active.next_at = u64::MAX;
    }
    frames
        .deliver(|_, _| panic!("a fragment from the old binding was still queued"))
        .unwrap();
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn paint_during_final_write_is_applied_only_when_the_write_succeeds() {
    for completed in [true, false] {
        let hub = MediaChannels::new(Fixture, Fixture);
        let (control, frames, seed) = channels(&hub);
        let proof = seed.proof;
        drop(seed);
        frames.ordered_frames().unwrap();
        {
            let mut state = hub.lock();
            let now = state.now();
            let active = state.active.as_mut().unwrap();
            active.media_epoch = 1;
            active.delivered = None;
            active.sent_at = None;
            active.next_at = u64::MAX;
            assert!(state.media.submit(
                Frame {
                    proof,
                    sample_qpc_us: now,
                    config_rev: 1,
                    is_keyframe: true,
                    payload: vec![1],
                },
                now
            ));
        }
        let mut permit = None;
        frames
            .deliver(|_, queued| {
                permit = Some(queued);
                Ok(())
            })
            .unwrap();
        let ack = Json::object([
            ("type", "painted".into()),
            ("windowId", window_id(WINDOW).into()),
            ("media_epoch", Json::Int(1)),
            ("epoch", Json::Int(proof.session_epoch as i64)),
            ("ack", Json::Int(proof.seq as i64)),
        ]);
        assert!(control.reply(&ack).is_err());
        let write = permit.unwrap().write_fenced(|commit| {
            assert!(hub.state.try_lock().is_ok());
            assert!(control.reply(&ack).unwrap().is_none());
            assert!(hub.lock().active.as_ref().unwrap().presented.is_none());
            commit.submit(|| {
                if completed {
                    Ok(())
                } else {
                    Err(ErrorKind::WouldBlock.into())
                }
            })
        });
        assert_eq!(write.is_ok(), completed);
        let state = hub.lock();
        let active = state.active.as_ref().unwrap();
        assert_eq!(
            active.presented.map(|(proof, _)| proof),
            completed.then_some(proof)
        );
        assert!(active.deferred_paint.is_none() && !active.sending_final);
    }
}

#[test]
fn queued_media_cannot_write_after_revocation_or_reconnect() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (old_control, old_frames, old_permit) = channels(&hub);
    // Model the carrier queue with an explicit handoff before revoking.
    let (queued, pending) = mpsc::sync_channel(1);
    queued.send(old_permit).unwrap();
    hub.revoke();
    let (_control, _frames, current) = channels(&hub);
    drop((old_control, old_frames));
    assert_eq!(
        pending
            .recv()
            .unwrap()
            .write(|| panic!("retired frame wrote on the carrier"))
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    current.write(|| Ok(())).unwrap();
}

#[test]
fn revocation_invalidates_a_blocked_write_without_waiting_for_io() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = channels(&hub);
    let (entered, writing) = mpsc::sync_channel(0);
    let (finish, finishing) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            permit.write_fenced(|commit| {
                entered.send(()).unwrap();
                finishing.recv().unwrap();
                commit.submit(|| panic!("revoked frame reached the carrier"))
            })
        });
        writing.recv().unwrap();
        let locks_free = hub.state.try_lock().is_ok()
            && control.lease.live.try_lock().is_ok()
            && frames.lease.live.try_lock().is_ok();
        if locks_free {
            hub.revoke();
        }
        finish.send(()).unwrap();
        assert!(locks_free);
        assert_eq!(
            writer.join().unwrap().unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    });
    assert!(!frames.lease.live());
}

#[test]
fn input_execution_holds_both_expiring_channel_leases() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _permit) = channels(&hub);
    hub.lock()
        .input_authorized(&control.lease, |_, _| {
            assert!(control.lease.live.try_lock().is_err());
            assert!(frames.lease.live.try_lock().is_err());
            Ok(())
        })
        .unwrap();
    frames.lease.revoke();
    assert!(hub
        .lock()
        .input_authorized(&control.lease, |_, _| {
            panic!("expired frames lease allowed input")
        })
        .map(|_: ()| ())
        .is_err());
}

#[cfg(windows)]
#[test]
fn carrier_and_frame_route_shutdown_block_queued_final_sends() {
    for close_carrier in [false, true] {
        let hub = MediaChannels::new(Fixture, Fixture);
        let (_control, _frames, permit) = channels(&hub);
        let carrier = ChannelLease::new();
        let route = ChannelLease::new();
        let (queued, next) = mpsc::sync_channel(1);
        queued
            .send(crate::relay_winhttp::QueuedFrame {
                raw: vec![1],
                permit,
            })
            .ok()
            .unwrap();
        if close_carrier {
            carrier.revoke();
        } else {
            route.revoke();
        }
        crate::relay_winhttp::write_frames(&carrier, &route, &next, |_, _| {
            panic!("closed relay path wrote a queued frame")
        });
        assert!(next.try_recv().is_ok());
    }
}

#[cfg(windows)]
#[test]
fn relay_route_revocation_does_not_wait_for_blocked_socket() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (_control, _frames, mut permit) = channels(&hub);
    let write = permit.track();
    let carrier = ChannelLease::new();
    let route = ChannelLease::new();
    let (queued, next) = mpsc::sync_channel(1);
    queued
        .try_send(crate::relay_winhttp::QueuedFrame {
            raw: vec![1],
            permit,
        })
        .ok()
        .unwrap();
    drop(queued);
    let (entered, writing) = mpsc::sync_channel(0);
    let (finish, finishing) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let (worker_carrier, worker_route) = (&carrier, &route);
        scope.spawn(move || {
            crate::relay_winhttp::write_frames(worker_carrier, worker_route, &next, |commit, _| {
                entered.send(()).unwrap();
                finishing.recv().unwrap();
                commit.submit(|| Ok(()))
            })
        });
        writing.recv().unwrap();
        let locks_free = carrier.live.try_lock().is_ok() && route.live.try_lock().is_ok();
        if locks_free {
            route.revoke();
        }
        finish.send(()).unwrap();
        assert!(locks_free);
    });
    assert!(carrier.live() && !route.live());
    assert_eq!(write.result(), Some(false));
    assert!(!hub.lock().active.as_ref().unwrap().written);
}

#[test]
fn final_writer_rejects_old_sample_before_ack_deadline() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (_control, _frames, permit) = channels(&hub);
    hub.lock().clock -= std::time::Duration::from_millis(1100);
    assert_eq!(
        permit
            .write(|| panic!("stale capture reached the socket"))
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
}

#[test]
fn ordered_paint_and_move_follow_the_visible_frame() {
    use nx_win::{SyntheticEncoder, VideoEncoder};
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = channels(&hub);
    frames.ordered_frames().unwrap();
    let proof = permit.proof;
    let epoch = proof.session_epoch as i64;
    let mut message = Json::object([
        ("windowId", Json::from(window_id(WINDOW).as_str())),
        ("epoch", Json::Int(epoch)),
        ("generation", Json::Int(epoch)),
        ("protection", Json::Int(epoch)),
        ("x", Json::Int(0)),
        ("y", Json::Int(1)),
    ]);
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.annex = Some(AnnexMode::V1);
        active.next_at = u64::MAX;
        active.delivered = None;
        active.sent_at = None;
    }
    let send = |seq| {
        let mut state = hub.lock();
        let now = state.now();
        let frame = SyntheticEncoder
            .encode([0; 16], Proof { seq, ..proof }, now, seq <= 2)
            .unwrap();
        assert!(state.media.submit(frame, now));
        drop(state);
        let mut pending = None;
        frames
            .deliver(|_, p| {
                pending = Some(p);
                Ok(())
            })
            .unwrap();
        pending.unwrap().write(|| Ok(())).unwrap();
    };
    send(1);
    for seq in 1..=4 {
        message.set("type", Json::from("painted"));
        message.set("ack", Json::Int(seq));
        control.reply(&message).unwrap();
        message.set("frameId", Json::Int(seq));
        if seq == 1 {
            message.set("type", Json::from("acquire"));
            let grant = control.reply(&message).unwrap().unwrap();
            message.set("leaseId", grant.get("leaseId").unwrap().clone());
            for next in 2..=4 {
                send(next);
            }
        } else {
            message.set("type", Json::from("move"));
            message.set("seq", Json::Int(seq - 1));
            let reply = control.reply(&message).unwrap().unwrap();
            assert_eq!(reply.str_at("type"), Some("ack"));
        }
    }
}

#[test]
fn ordered_phone_paint_requires_written_fifo_and_epoch() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = channels(&hub);
    frames.ordered_frames().unwrap();
    let proof = permit.proof;
    let ack = |seq, epoch| {
        Json::object([
            ("type", Json::from("painted")),
            ("windowId", Json::from(window_id(WINDOW).as_str())),
            ("epoch", Json::Int(epoch)),
            ("ack", Json::Int(seq)),
        ])
    };
    let epoch = proof.session_epoch as i64;
    assert!(control.reply(&ack(1, epoch)).is_err());
    permit.write(|| Ok(())).unwrap();
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.prior.push_back((proof, 0, 0));
        active.delivered = Some((Proof { seq: 2, ..proof }, 0));
    }
    assert!(frames.reply(&ack(1, epoch)).is_err());
    assert!(control.reply(&ack(2, epoch)).is_err());
    assert!(control.reply(&ack(1, epoch + 1)).is_err());
    let mut lost = ack(1, epoch);
    lost.set("video", Json::from("idr"));
    control.reply(&lost).unwrap();
    assert!(hub.lock().active.as_ref().unwrap().draining);
    control.reply(&ack(2, epoch)).unwrap();
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert!(!active.draining && active.presented.is_none() && active.sent_at.is_none());
}

#[test]
fn stale_phone_claim_keeps_viewer_without_a_lease() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = channels(&hub);
    permit.write(|| Ok(())).unwrap();
    let mut state = hub.lock();
    let epoch = state.active.as_ref().unwrap().proof.session_epoch as i64;
    let msg = Json::object([
        ("type", Json::from("acquire")),
        ("windowId", Json::from(window_id(WINDOW).as_str())),
        ("epoch", Json::Int(epoch)),
        ("generation", Json::Int(epoch)),
        ("protection", Json::Int(epoch)),
        ("frameId", Json::Int(1)),
    ]);
    let now = state.now() + 1_100_000;
    let reply = state.phone_control(&msg, now).unwrap();
    assert_eq!(reply.str_at("error"), Some("stale_frame"));
    assert!(state.active.as_ref().unwrap().lease.is_none());
    assert!(control.lease.live() && frames.lease.live());
    drop(state);
}

#[test]
fn late_ack_throttles_capture_without_retiring_viewer() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, permit) = channels(&hub);
    permit.write(|| Ok(())).unwrap();
    {
        let mut state = hub.lock();
        state.clock -= std::time::Duration::from_secs(2);
        state.active.as_mut().unwrap().proof.seq = 2;
    }
    let ack = Json::object([("ack", Json::Int(1))]);
    assert!(frames.reply(&ack).unwrap().is_none());
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.tier, Tier::Low);
    assert!(!active.written && active.sent_at.is_none());
    assert!(control.lease.live() && frames.lease.live());
}

fn select(epoch: i64, target: WindowId, request_id: &str) -> Json {
    Json::object([
        ("type", "selectTarget".into()),
        ("request_id", request_id.into()),
        ("windowId", window_id(target).into()),
        ("media_epoch", Json::Int(epoch)),
    ])
}

#[derive(Clone)]
struct MinimizedSelection {
    minimized: Arc<AtomicBool>,
    restores: Arc<AtomicU64>,
    accepts_restore: bool,
}

impl MinimizedSelection {
    fn new(accepts_restore: bool) -> Self {
        Self {
            minimized: Arc::new(AtomicBool::new(true)),
            restores: Arc::default(),
            accepts_restore,
        }
    }
}

impl MediaBackend for MinimizedSelection {
    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        Fixture.windows()
    }

    fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        Fixture.open(target)
    }

    fn verify_target(&self, target: WindowId) -> io::Result<()> {
        Fixture.verify_target(target)
    }

    fn target_visibility(&self, target: WindowId) -> &'static str {
        if target == SECOND && self.minimized.load(Ordering::Acquire) {
            "minimized"
        } else {
            "ready"
        }
    }

    fn target_focus(&self, target: WindowId) -> Option<bool> {
        Some(self.target_visibility(target) == "ready")
    }

    fn restore_window(&self, target: WindowId) -> io::Result<&'static str> {
        assert_eq!(target, SECOND);
        self.restores.fetch_add(1, Ordering::AcqRel);
        if self.accepts_restore {
            // Windows has queued the restore, but the HWND is still iconic.
            Ok("minimized")
        } else {
            Err(ErrorKind::PermissionDenied.into())
        }
    }
}

#[test]
fn initial_phone_choice_raises_once_even_after_carrier_replacement() {
    let window = ActivationWindow::default();
    let hub = MediaChannels::new(window.clone(), window.clone());
    let control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    for epoch in [1, 2] {
        let frames = hub
            .connect("fixture", Arc::new(ChannelLease::new()), false)
            .unwrap();
        let hello = Json::object([
            ("windowId", window_id(WINDOW).into()),
            ("media_epoch", Json::Int(epoch)),
            ("activate", true.into()),
        ]);
        frames.attach_phone(&hello, None, true).unwrap();
        assert_eq!(window.activations.load(Ordering::Acquire), 1);
        assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    }
}

#[test]
fn stale_selection_cannot_raise_or_retire_the_current_binding() {
    let window = ActivationWindow::default();
    let hub = MediaChannels::new(window.clone(), window.clone());
    let (control, _frames, _permit) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    for key in ["sessionRev", "targetRev"] {
        for invalid in [Json::Int(-1), Json::Null] {
            let mut req = select(2, WINDOW, "stale");
            req.set("activate", true.into());
            req.set(key, invalid);
            assert_eq!(
                control.reply(&req).unwrap().unwrap().str_at("error"),
                Some("target_invalid")
            );
            assert_eq!(hub.lock().active.as_ref().unwrap().media_epoch, 1);
        }
    }
    assert_eq!(window.activations.load(Ordering::Acquire), 0);
}

#[test]
fn selection_raises_once_before_paint_without_authorizing_input() {
    for reason in [
        "",
        "local_input",
        "elevated_window",
        "identity_unknown",
        "view_only",
    ] {
        let window = ActivationWindow::default();
        let hub = MediaChannels::new(window.clone(), window.clone());
        let (control, _frames, _permit) = channels(&hub);
        hub.lock().active.as_mut().unwrap().media_epoch = 1;
        window
            .local
            .store(reason == "local_input", Ordering::Release);
        window
            .elevated
            .store(reason == "elevated_window", Ordering::Release);
        window
            .unknown
            .store(reason == "identity_unknown", Ordering::Release);
        hub.lock().viewer.view_only = reason == "view_only";
        let mut req = select(2, WINDOW, "raise");
        req.set("activate", true.into());
        let reply = control.reply(&req).unwrap().unwrap();
        assert_eq!(reply.bool_at("activationHandled"), Some(true));
        assert_eq!(reply.str_at("blockReason").unwrap_or(""), reason);
        assert_eq!(control.reply(&req).unwrap(), Some(reply));
        assert!(control
            .reply(&select(1, WINDOW, "stale"))
            .unwrap()
            .is_none());
        assert_eq!(
            window.activations.load(Ordering::Acquire),
            u64::from(reason.is_empty())
        );
        let state = hub.lock();
        let active = state.active.as_ref().unwrap();
        assert!(
            active.activation.is_none() && active.lease.is_none() && active.presented.is_none()
        );
        assert_eq!(window.injections.load(Ordering::Acquire), 0);
    }
}

#[test]
fn select_target_restores_a_minimized_window_and_allows_control() {
    let backend = MinimizedSelection::new(true);
    let hub = MediaChannels::new(backend.clone(), Fixture);
    hub.lock().test_now = Some(0);
    let (control, _frames, _permit) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));

    let request = select(2, SECOND, "select-minimized");
    let selected = control.reply(&request).unwrap().unwrap();
    assert!(selected.get("error").is_none());
    assert_eq!(control.reply(&request).unwrap().unwrap(), selected);
    let restoring = control.pending_status().unwrap();
    assert_eq!(restoring.str_at("targetState"), Some("capture_wait"));
    assert_eq!(restoring.bool_at("inputReady"), Some(false));
    assert_eq!(backend.restores.load(Ordering::Acquire), 1);

    backend.minimized.store(false, Ordering::Release);
    hub.lock().test_now = Some(150_000);
    control.reply(&response("ping")).unwrap();
    hub.lock().active.as_mut().unwrap().ordered = true;
    let frame = paint_phone_sample(&hub, &control, 160_000, 160_000, false);
    let ready = control.pending_status().unwrap();
    assert_eq!(ready.str_at("targetState"), Some("ready"));
    assert_eq!(ready.bool_at("inputReady"), Some(true));

    let mut claim = submit("acquire", selected.int_at("epoch").unwrap(), "");
    claim.set("windowId", window_id(SECOND).into());
    claim.set("media_epoch", 2.into());
    claim.set("frameId", frame.into());
    let acquired = control.reply(&claim).unwrap().unwrap();
    assert_eq!(acquired.str_at("type"), Some("acquired"));
}

#[test]
fn select_target_reports_minimized_when_windows_refuses_or_stays_iconic() {
    for accepts_restore in [false, true] {
        let backend = MinimizedSelection::new(accepts_restore);
        let hub = MediaChannels::new(backend.clone(), Fixture);
        hub.lock().test_now = Some(0);
        let (control, _frames, _permit) = channels(&hub);
        hub.lock().active.as_mut().unwrap().media_epoch = 1;
        control.viewer_hello(&Json::object([("continuity", "v1".into())]));

        let selected = control
            .reply(&select(2, SECOND, "blocked-restore"))
            .unwrap()
            .unwrap();
        assert!(selected.get("error").is_none());
        assert_eq!(backend.restores.load(Ordering::Acquire), 1);
        if accepts_restore {
            assert_eq!(
                control.pending_status().unwrap().str_at("targetState"),
                Some("capture_wait")
            );
            hub.lock().test_now = Some(SELECT_RESTORE_GRACE_US);
        }
        let minimized = control.pending_status().unwrap();
        assert_eq!(minimized.str_at("targetState"), Some("minimized"));
        assert_eq!(minimized.bool_at("inputReady"), Some(false));
        assert_eq!(minimized.str_at("state"), Some("VIEWING"));
    }
}

#[test]
fn first_phone_binding_restores_once_and_same_target_reconnect_does_not_restore() {
    let backend = MinimizedSelection::new(true);
    let hub = MediaChannels::new(backend.clone(), Fixture);
    hub.lock().test_now = Some(0);
    let control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    control.viewer_hello(&Json::object([("continuity", "v1".into())]));
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    frames
        .attach_phone(&select(1, SECOND, "first-choice"), None, true)
        .unwrap();
    assert_eq!(
        control.pending_status().unwrap().str_at("targetState"),
        Some("capture_wait")
    );
    assert_eq!(backend.restores.load(Ordering::Acquire), 1);

    drop(frames);
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    frames
        .attach_phone(&select(2, SECOND, "reconnect"), None, true)
        .unwrap();
    assert_eq!(backend.restores.load(Ordering::Acquire), 1);
}

#[test]
fn displays_are_distinct_and_legacy_channels_cannot_open_them() {
    let display = WindowId { pid: 0, ..SECOND };
    let id = window_id(display);
    assert_eq!(parse_window_id(&id), Some(display));
    assert_eq!(parse_window_id("5-0-3"), None);
    assert_eq!(parse_window_id("display-0-3"), None);
    assert_eq!(parse_window_id("display-5-0"), None);
    assert_eq!(parse_window_id(&window_id(SECOND)), Some(SECOND));
    let hub = MediaChannels::new(Fixture, Fixture);
    let (_control, frames, _) = channels(&hub);
    assert!(frames.attach(&id, true, None).is_err());
    assert!(frames.attach(&id, false, None).is_err());
    assert_eq!(hub.lock().active.as_ref().unwrap().window, WINDOW);
}

#[test]
fn scrolling_requires_negotiated_order_and_stops_at_backpressure() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (_control, _frames, seed) = channels(&hub);
    let mut state = hub.lock();
    let active = state.active.as_mut().unwrap();
    active.media_epoch = 1;
    active.ordered = true;
    active.viewport = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":220,"dpr":300,"zoom":100,"revision":1,"preset":"auto"}"#).unwrap());
    active.lease = Some("scroll".into());
    active.annex = Some(AnnexMode::Hd);
    active.note_scroll(0, true);
    active.sent_at = Some(0);
    active.written = true;
    assert_eq!(active.delivery_depth(0), 1);
    active.paint_window = true;
    assert_eq!(active.delivery_depth(0), 1, "bootstrap is serialized");
    active.presented = Some((seed.proof, 0));
    assert_eq!(active.delivery_depth(0), 1, "wait for the previous bitmap");
    active.delivered = Some((
        Proof {
            seq: seed.proof.seq + 1,
            ..seed.proof
        },
        0,
    ));
    assert_eq!(active.delivery_depth(0), 3);
    assert!(!active.capture_blocked(0, false));
    assert!(active.capture_blocked(0, true));
    active.written = false;
    assert!(active.capture_blocked(0, false));
    active.written = true;
    active.prior.push_back((seed.proof, 0, 0));
    active.sent_at = Some(50_000);
    assert!(!active.capture_blocked(83_999, false));
    assert!(active.capture_blocked(84_000, false));
    active.prior.clear();
    active.tier = Tier::Low;
    assert_eq!(active.delivery_depth(110_000), 1);
    active.tier = Tier::Medium;
    active.sent_at = None;
    assert!(active.scrolling(104_999));
    assert!(!active.scrolling(105_000));
    assert_eq!(active.delivery_depth(105_000), 1);
    active.note_scroll(500_000, false);
    active.lease = None;
    assert_eq!(active.delivery_depth(500_000), 1);
}

#[test]
fn scrolling_sustains_thirty_hz_with_bounded_ordered_frames() {
    // Exercise the real pump, fragment writer, paint queue and input
    // proof checks. Only the clock, capture worker and wire are synthetic.
    fn run(annex: Option<AnnexMode>, negotiated: bool, ack_us: u64) -> (usize, usize) {
        let hub = MediaChannels::new(Fixture, Fixture);
        hub.lock().test_now = Some(0);
        let (control, frames, seed) = hub.test_hold(&[]);
        let proof = seed.proof;
        drop(seed);
        let (requests, capture) = mpsc::sync_channel(1);
        let (output, captured) = mpsc::sync_channel(1);
        {
            let mut state = hub.lock();
            state.worker = Some(Worker {
                cancel: Arc::default(),
                requests,
                frames: captured,
            });
            let active = state.active.as_mut().unwrap();
            active.media_epoch = 1;
            active.ordered = true;
            active.paint_window = negotiated;
            active.viewport = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":220,"dpr":300,"zoom":100,"revision":1,"preset":"auto"}"#).unwrap());
            assert!(active.viewport.is_some());
            active.annex = annex;
            active.presented = Some((proof, 0));
            active.sent_at = None;
            active.written = true;
            active.proof.seq += 1;
            active.lease = Some("scroll".into());
        }
        let epoch = Json::Int(proof.session_epoch as i64);
        let mut wheel = Json::object([
            ("type", "wheel".into()),
            ("windowId", window_id(WINDOW).into()),
            ("media_epoch", Json::Int(1)),
            ("epoch", epoch.clone()),
            ("generation", epoch.clone()),
            ("protection", epoch),
            ("leaseId", "scroll".into()),
            ("value", Json::Int(1)),
            ("x", Json::Int(0)),
            ("y", Json::Int(1)),
        ]);
        let mut encoding: Option<Request> = None;
        let mut pending = std::collections::VecDeque::<(u64, u64)>::new();
        let (mut painted, mut peak) = (0, 0);
        // 4 ms service ticks, 12 ms encode, 200 ms warm-up and 3 seconds
        // measured from paint receipts, not capture requests.
        for now in (0..3_200_000u64).step_by(4_000) {
            hub.lock().test_now = Some(now);
            while pending.front().is_some_and(|&(at, _)| now >= at) {
                let (_, ack) = pending.pop_front().unwrap();
                hub.lock()
                    .phone_painted(PaintReceipt {
                        ack,
                        action: None,
                        received: now,
                    })
                    .unwrap();
                painted += (now >= 200_000) as usize;
            }
            if now % 100_000 == 0 {
                let shown = hub.lock().active.as_ref().unwrap().presented.unwrap().0;
                wheel.set("frameId", Json::Int(shown.seq as i64));
                wheel.set("seq", Json::Int((1 + now / 100_000) as i64));
                let receipt = control.reply(&wheel).unwrap().unwrap();
                assert_eq!(receipt.str_at("type"), Some("ack"));
            }
            if encoding.as_ref().is_some_and(|req| now >= req.now + 12_000) {
                let request = encoding.take().unwrap();
                assert!(request.scrolling);
                let size = if annex.is_some() { 16_384 } else { 65_536 };
                output
                    .send(Captured {
                        capture_fault: false,
                        capture_reset: 0,
                        display_only: false,
                        proof: request.proof,
                        annex,
                        result: Ok(Frame {
                            proof: request.proof,
                            sample_qpc_us: request.now,
                            config_rev: 1,
                            is_keyframe: request.idr || annex.is_none(),
                            payload: vec![0; size],
                        }),
                    })
                    .unwrap();
            }
            frames
                .deliver(|_, permit| {
                    if permit.final_chunk {
                        pending.push_back((now + ack_us, permit.proof.seq));
                    }
                    permit.write(|| Ok(()))
                })
                .unwrap();
            if let Ok(request) = capture.try_recv() {
                assert!(encoding.replace(request).is_none());
            }
            peak = peak.max(pending.len());
        }
        (painted, peak)
    }
    let video = run(Some(AnnexMode::Hd), true, 72_000);
    let jpeg = run(None, true, 40_000);
    let legacy = run(Some(AnnexMode::Hd), false, 72_000);
    eprintln!(
        "scrolling (3s painted, peak in-flight): H264 {video:?}, JPEG {jpeg:?}, old {legacy:?}"
    );
    assert_eq!(video, (90, 3));
    assert_eq!(jpeg, (90, 2));
    assert!(legacy.0 < 40 && legacy.1 == 1);
}

#[test]
fn versioned_display_round_trip_retires_pending_frames_and_input_leases() {
    use nx_win::{SyntheticEncoder, VideoEncoder};

    let hub = MediaChannels::new(Fixture, Fixture);
    let control = hub
        .connect("fixture", Arc::new(ChannelLease::new()), true)
        .unwrap();
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    let mut hello = select(1, WINDOW, "start");
    hello.set("mediaFragments", "frame-v1".into());
    hello.set("paintWindow", "ordered-v1".into());
    hello.set(
        "viewport",
        Json::object([
            ("cssWidth", Json::Int(390)),
            ("cssHeight", Json::Int(240)),
            ("dpr", Json::Int(300)),
            ("zoom", Json::Int(100)),
            ("preset", "auto".into()),
            ("revision", Json::Int(1)),
        ]),
    );
    frames.attach_phone(&hello, None, true).unwrap();
    let deliver = |seq| {
        let mut state = hub.lock();
        let now = state.now();
        let active = state.active.as_mut().unwrap();
        active.next_at = u64::MAX;
        let proof = Proof {
            seq,
            ..active.proof
        };
        let frame = SyntheticEncoder.encode([0; 16], proof, now, true).unwrap();
        assert!(state.media.submit(frame, now));
        drop(state);
        let mut pending = None;
        frames
            .deliver(|_, permit| {
                pending = Some(permit);
                Ok(())
            })
            .unwrap();
        pending.unwrap()
    };
    for (version, next) in [(2, PRIMARY_DISPLAY), (3, SECONDARY_DISPLAY), (4, WINDOW)] {
        let first = deliver(1);
        let epoch = first.proof.session_epoch as i64;
        let current = hub.lock().active.as_ref().unwrap().window;
        let mut message = Json::object([
            ("type", "acquire".into()),
            ("windowId", window_id(current).into()),
            ("media_epoch", Json::Int(version - 1)),
            ("epoch", Json::Int(epoch)),
            ("generation", Json::Int(epoch)),
            ("protection", Json::Int(epoch)),
            ("frameId", Json::Int(1)),
            ("claim_id", Json::Int(version)),
        ]);
        first.write(|| Ok(())).unwrap();
        let denied = control.reply(&message).unwrap().unwrap();
        assert_eq!(denied.str_at("error"), Some("stale_frame"));
        let mut painted = message.clone();
        painted.set("type", "painted".into());
        painted.set("ack", Json::Int(1));
        control.reply(&painted).unwrap();
        let lease = control.reply(&message).unwrap().unwrap();
        assert_eq!(lease.str_at("type"), Some("acquired"));
        message.set("type", "mouse_down".into());
        message.set("leaseId", lease.get("leaseId").unwrap().clone());
        message.set("gestureId", "drag".into());
        message.set("button", "left".into());
        message.set("seq", Json::Int(1));
        message.set("x", Json::Int(0));
        message.set("y", Json::Int(1));
        let down = control.reply(&message).unwrap().unwrap();
        assert_eq!(down.str_at("type"), Some("ack"));
        let pending = deliver(2);
        let change = select(version, next, &format!("switch-{version}"));
        let reply = control.reply(&change).unwrap().unwrap();
        assert!(reply.get("error").is_none());
        assert_eq!(reply.int_at("media_epoch"), Some(version));
        assert_eq!(
            pending
                .write(|| panic!("retired frame written"))
                .unwrap_err()
                .kind(),
            ErrorKind::Interrupted
        );
        painted.set("ack", Json::Int(2));
        assert!(control.reply(&painted).unwrap().is_none());
        message.set("type", "move".into());
        message.set("seq", Json::Int(2));
        assert_eq!(
            control.reply(&message).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        let state = hub.lock();
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.window, next);
        assert!(active.proof.session_epoch > epoch as u64);
        assert!(active.delivered.is_none() && active.presented.is_none());
        assert!(active.fragments.is_none() && active.sent_at.is_none());
        assert!(active.lease.is_none() && active.gesture.is_none());
        assert_eq!(active.sequence, 0);
        assert!(active.paint_window && active.scroll_until == 0);
        assert!(control.lease.live() && frames.lease.live());
    }
}

#[test]
fn capture_recovery_is_scoped_and_idempotent() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _old) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    let mut reset = control
        .reply(&select(2, SECOND, "recover"))
        .unwrap()
        .unwrap();
    assert_eq!(reset.bool_at("captureRecovery"), Some(true));
    reset.set("type", "recoverCapture".into());
    reset.set("reopen", true.into());
    reset.set("media_epoch", Json::Int(1));
    control.reply(&reset).unwrap();
    assert_eq!(hub.lock().active.as_ref().unwrap().capture_reset, 0);
    reset.set("media_epoch", Json::Int(2));
    control.reply(&reset).unwrap();
    control.reply(&reset).unwrap();
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.capture_reset, 1);
    assert!(active.lease.is_none() && active.presented.is_none());
}

#[test]
fn versioned_switch_is_idempotent_and_keeps_both_carriers() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, mut old) = channels(&hub);
    {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        active.lease = Some("old".into());
        active.gesture = Some("drag".into());
    }
    let write = old.track();
    let change = select(2, SECOND, "switch");
    let reply = control.reply(&change).unwrap().unwrap();
    assert_eq!(reply.str_at("request_id"), Some("switch"));
    assert_eq!(reply.int_at("media_epoch"), Some(2));
    assert_eq!(control.reply(&change).unwrap(), Some(reply));
    assert!(control
        .reply(&select(2, WINDOW, "same-version"))
        .unwrap()
        .is_none());
    assert!(control
        .reply(&select(1, WINDOW, "delayed"))
        .unwrap()
        .is_none());
    assert_eq!(
        old.write(|| panic!("old pixels reached the carrier"))
            .unwrap_err()
            .kind(),
        ErrorKind::Interrupted
    );
    assert_eq!(write.result(), Some(false));
    let state = hub.lock();
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.window, SECOND);
    assert!(active.lease.is_none() && active.gesture.is_none() && active.presented.is_none());
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn selection_retries_a_live_catalog_gap_and_only_commits_confirmed_destruction() {
    struct Catalog(Arc<AtomicU8>);
    impl MediaBackend for Catalog {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Ok(Fixture
                .windows()?
                .into_iter()
                .filter(|entry| entry.id != SECOND || self.0.load(Ordering::Acquire) == 1)
                .collect())
        }

        fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
            Fixture.open(target)
        }

        fn verify_target(&self, target: WindowId) -> io::Result<()> {
            assert_eq!(target, SECOND);
            match self.0.load(Ordering::Acquire) {
                2 => Err(ErrorKind::NotFound.into()),
                3 => Err(ErrorKind::PermissionDenied.into()),
                _ => Ok(()),
            }
        }
    }

    let catalog = Arc::new(AtomicU8::new(0));
    let hub = MediaChannels::new(Catalog(catalog.clone()), Fixture);
    let (control, frames, old) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    let change = select(3, SECOND, "switch");
    let retry = || control.reply(&change).unwrap().unwrap();
    assert_eq!(retry().str_at("error"), Some("target_pending"));
    assert!(control.reply(&select(2, WINDOW, "late")).unwrap().is_none());
    assert_eq!(hub.lock().active.as_ref().unwrap().window, WINDOW);
    old.write(|| Ok(())).unwrap();
    catalog.store(3, Ordering::Release);
    assert_eq!(retry().str_at("error"), Some("target_pending"));
    catalog.store(1, Ordering::Release);
    let committed = retry();
    assert!(committed.get("error").is_none());
    assert_eq!(committed, retry());
    assert_eq!(hub.lock().active.as_ref().unwrap().window, SECOND);

    control.reply(&select(4, WINDOW, "back")).unwrap();
    catalog.store(2, Ordering::Release);
    let closed = select(5, SECOND, "closed");
    let denied = control.reply(&closed).unwrap().unwrap();
    assert_eq!(denied.str_at("error"), Some("target_gone"));
    assert_eq!(control.reply(&closed).unwrap(), Some(denied));
    assert_eq!(hub.lock().active.as_ref().unwrap().window, WINDOW);
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn failed_switch_reports_the_latest_committed_binding_even_before_its_receipt_arrives() {
    struct Catalog;
    impl MediaBackend for Catalog {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Fixture.windows()
        }
        fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
            Fixture.open(target)
        }
        fn verify_target(&self, _: WindowId) -> io::Result<()> {
            Err(ErrorKind::NotFound.into())
        }
    }

    let hub = MediaChannels::new(Catalog, Fixture);
    let (control, _frames, _) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    let late = control.reply(&select(2, SECOND, "b")).unwrap().unwrap();
    let closed = select(3, WindowId { hwnd: 23, ..WINDOW }, "c");
    let failed = control.reply(&closed).unwrap().unwrap();
    assert_eq!(failed.str_at("error"), Some("target_gone"));
    let binding = failed.get("binding").unwrap();
    assert_eq!(binding.int_at("media_epoch"), Some(2));
    assert_eq!(binding.int_at("epoch"), late.int_at("epoch"));
    assert_eq!(binding.str_at("windowId"), Some(window_id(SECOND).as_str()));
    assert_eq!(
        binding.str_at("title"),
        hub.windows()
            .unwrap()
            .iter()
            .find(|row| row.id == SECOND)
            .map(|row| row.title.as_str())
    );
    assert_eq!(control.reply(&closed).unwrap(), Some(failed));

    let mut invalid = select(4, SECOND, "invalid");
    invalid.set("windowId", "malformed".into());
    let reply = control.reply(&invalid).unwrap().unwrap();
    assert_eq!(reply.str_at("error"), Some("target_invalid"));
    assert_eq!(reply.get("binding").unwrap().int_at("media_epoch"), Some(2));
    hub.lock().stop();
    let replay = control.reply(&invalid).unwrap().unwrap();
    assert_eq!(replay.get("binding"), Some(&Json::Null));
}

#[test]
fn route_replacement_retains_target_and_requires_new_presented_frame() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, frames, _) = channels(&hub);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    control.reply(&select(2, SECOND, "switch")).unwrap();
    let stale = hub.lock().active.as_ref().unwrap().proof;
    drop(frames);
    let frames = hub
        .connect("fixture", Arc::new(ChannelLease::new()), false)
        .unwrap();
    let proof = frames
        .attach_phone(&select(3, SECOND, "restore"), None, true)
        .unwrap();
    assert_eq!(proof.session_epoch, stale.session_epoch);
    assert!(
        proof.seq > stale.seq,
        "route replacement fences the prior proof"
    );
    let ack = Json::object([
        ("type", "painted".into()),
        ("windowId", window_id(SECOND).into()),
        ("media_epoch", Json::Int(2)),
        ("epoch", Json::Int(stale.session_epoch as i64)),
        ("ack", Json::Int(1)),
    ]);
    assert!(control.reply(&ack).unwrap().is_none());
    let epoch = Json::Int(proof.session_epoch as i64);
    let acquire = Json::object([
        ("type", "acquire".into()),
        ("windowId", window_id(SECOND).into()),
        ("media_epoch", Json::Int(3)),
        ("epoch", epoch.clone()),
        ("generation", epoch.clone()),
        ("protection", epoch),
        ("frameId", Json::Int(1)),
        ("claim_id", Json::Int(8)),
    ]);
    {
        let mut state = hub.lock();
        let now = state.now();
        let active = state.active.as_mut().unwrap();
        active.written = true;
        active.delivered = Some((proof, now));
    }
    let receipt = control.reply(&acquire).unwrap().unwrap();
    assert_eq!(receipt.str_at("error"), Some("stale_frame"));
    assert_eq!(receipt.int_at("claim_id"), Some(8));
    assert!(control.lease.live() && frames.lease.live());
}

#[test]
fn protected_desktop_invalidates_queued_pixels_and_active_input() {
    let locked = Arc::new(AtomicBool::new(false));
    let gate = locked.clone();
    let hub = MediaChannels::with_gates(Fixture, Fixture, Arc::default(), move || {
        !gate.load(Ordering::Acquire)
    });
    let (control, _frames, permit) = hub.test_hold(&[Held::Key(27)]);
    hub.lock().active.as_mut().unwrap().media_epoch = 1;
    locked.store(true, Ordering::Release);
    assert_eq!(
        permit
            .write(|| panic!("locked pixels reached the carrier"))
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    let pong = control
        .reply(&Json::object([("type", "ping".into())]))
        .unwrap()
        .unwrap();
    assert_eq!(pong.bool_at("mediaProtected"), Some(true));
    let state = hub.lock();
    assert!(state.active.is_none() && !state.media.active());
}

#[test]
fn protected_desktop_after_preflight_rejects_carrier_write() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::time::Duration;

    let locked = Arc::new(AtomicBool::new(false));
    let gate = locked.clone();
    let hub = MediaChannels::with_gates(Fixture, Fixture, Arc::default(), move || {
        !gate.load(Ordering::Acquire)
    });
    let (_control, _frames, mut permit) = channels(&hub);
    let write = permit.track();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut carrier, _) = listener.accept().unwrap();
    let timeout = Duration::from_secs(3);
    phone.set_read_timeout(Some(timeout)).unwrap();

    let (entered, writing) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let result = std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            permit.write_fenced(|commit| {
                entered.send(()).unwrap();
                blocked.recv_timeout(timeout).unwrap();
                crate::mobile_ws::send_media(&mut carrier, b"captured frame", commit)
            })
        });
        writing.recv_timeout(timeout).unwrap();
        locked.store(true, Ordering::Release);
        release.send(()).unwrap();
        writer.join().unwrap()
    });
    let mut received = Vec::new();
    phone.read_to_end(&mut received).unwrap();
    assert!(
        received.is_empty(),
        "protected desktop submitted {} bytes",
        received.len()
    );
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!(write.result(), Some(false));
}

#[test]
fn oversized_capture_stops_worker_and_reports_target_status() {
    let hub = MediaChannels::new(Fixture, Fixture);
    let (control, _frames, _) = channels(&hub);
    {
        let mut state = hub.lock();
        state.viewer.status_enabled = true;
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        let proof = active.proof;
        let (requests, _receive) = mpsc::sync_channel(1);
        let (output, captured) = mpsc::sync_channel(1);
        state.worker = Some(Worker {
            cancel: Arc::default(),
            requests,
            frames: captured,
        });
        output
            .send(Captured {
                proof,
                annex: None,
                capture_fault: true,
                capture_reset: 0,
                display_only: false,
                result: Err(io::Error::new(ErrorKind::FileTooLarge, "window_too_large")),
            })
            .unwrap();
        let now = state.now();
        state.pump(now).unwrap();
        assert!(state.active.is_none() && state.worker.is_none());
    }
    let reply = control.pending_status().unwrap();
    assert_eq!(reply.str_at("targetState"), Some("window_too_large"));
    assert_eq!(reply.bool_at("inputReady"), Some(false));
}

#[test]
fn capture_resize_rebinds_in_place_but_target_destruction_is_reported() {
    struct Foreground(Arc<Mutex<(WindowId, Vec<bool>)>>);
    impl InputController for Foreground {
        fn acquire(&mut self, target: WindowId, automatic: bool) -> io::Result<()> {
            let mut desktop = self.0.lock().unwrap();
            desktop.1.push(automatic);
            if automatic && desktop.0 != target {
                return Err(ErrorKind::PermissionDenied.into());
            }
            desktop.0 = target;
            Ok(())
        }

        fn execute(&mut self, _: WindowId, _: &Event) -> io::Result<()> {
            Ok(())
        }

        fn release(&mut self, _: Held) -> io::Result<()> {
            Ok(())
        }
    }

    let desktop = Arc::new(Mutex::new((SECOND, Vec::new())));
    let hub = MediaChannels::new(Fixture, Foreground(desktop.clone()));
    let (control, frames, _) = channels(&hub);
    let (output, resized) = {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        active.media_epoch = 1;
        active.lease = Some("before-resize".into());
        let old = active.proof;
        let (requests, _receive) = mpsc::sync_channel(1);
        let (output, captured) = mpsc::sync_channel(1);
        state.worker = Some(Worker {
            cancel: Arc::default(),
            requests,
            frames: captured,
        });
        output
            .send(Captured {
                capture_fault: false,
                capture_reset: 0,
                display_only: false,
                proof: old,
                annex: None,
                result: Err(ErrorKind::Interrupted.into()),
            })
            .unwrap();
        let now = state.now();
        state.pump(now).unwrap();
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.window, WINDOW);
        assert_eq!(active.media_epoch, 1);
        assert!(active.proof.session_epoch > old.session_epoch && active.lease.is_none());
        assert_eq!(active.capture_reset, 1);
        let resized = active.proof;
        assert!(state.media.submit(
            Frame {
                proof: resized,
                sample_qpc_us: now,
                config_rev: 1,
                is_keyframe: true,
                payload: vec![1],
            },
            now
        ));
        assert!(state.media.next_frame(now).is_some());
        assert!(state.media.presented(resized));
        state.active.as_mut().unwrap().presented = Some((resized, now));
        (output, resized)
    };
    // There has been no focus or heartbeat message since the resize.
    let epoch = Json::Int(resized.session_epoch as i64);
    let mut acquire = Json::object([
        ("type", "acquire".into()),
        ("windowId", window_id(WINDOW).into()),
        ("media_epoch", Json::Int(1)),
        ("epoch", epoch.clone()),
        ("generation", epoch.clone()),
        ("protection", epoch),
        ("frameId", Json::Int(resized.seq as i64)),
        ("claim_id", Json::Int(1)),
    ]);
    assert_eq!(
        control.reply(&acquire).unwrap().unwrap().str_at("type"),
        Some("focus")
    );
    acquire.set("automatic", Json::Bool(true));
    acquire.set("claim_id", Json::Int(2));
    assert_eq!(
        control.reply(&acquire).unwrap().unwrap().str_at("type"),
        Some("focus")
    );
    assert!(hub.lock().active.as_ref().unwrap().lease.is_none());
    assert_eq!(*desktop.lock().unwrap(), (SECOND, vec![true, true]));
    acquire.set("automatic", Json::Bool(false));
    acquire.set("claim_id", Json::Int(3));
    assert!(control.reply(&acquire).unwrap().is_none());
    assert_eq!(*desktop.lock().unwrap(), (WINDOW, vec![true, true, false]));
    let fresh = {
        let mut state = hub.lock();
        let active = state.active.as_mut().unwrap();
        assert!(active.lease.is_none());
        active.ordered = true;
        active.input_resume_after.unwrap()
    };
    paint_phone_sample(&hub, &control, fresh, fresh, false);
    assert_eq!(
        control.pending_status().unwrap().str_at("type"),
        Some("acquired")
    );
    assert_eq!(
        *desktop.lock().unwrap(),
        (WINDOW, vec![true, true, false, true])
    );

    {
        let mut state = hub.lock();
        let active = state.active.as_ref().unwrap();
        output
            .send(Captured {
                capture_fault: false,
                capture_reset: active.capture_reset,
                proof: active.proof,
                annex: None,
                display_only: false,
                result: Err(ErrorKind::NotFound.into()),
            })
            .unwrap();
        let now = state.now();
        state.pump(now).unwrap();
        assert!(state.active.is_none());
    }
    let pong = control
        .reply(&Json::object([("type", "ping".into())]))
        .unwrap()
        .unwrap();
    assert_eq!(pong.int_at("targetGone"), Some(1));
    assert!(control.lease.live() && frames.lease.live());
}
