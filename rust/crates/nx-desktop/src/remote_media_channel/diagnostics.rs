//! In-process event recorder. Never retain request strings, HWNDs or lease values.
use super::{State, VecDeque};

const LIMIT: usize = 512;
const WINDOW_US: u64 = 60_000_000;

#[derive(Default)]
pub(super) struct Ring {
    start: Option<u64>,
    paused: Option<(u64, u64, u64)>,
    events: VecDeque<Event>,
}

#[derive(Debug)]
#[allow(dead_code)] // Fields are read by the local Debug formatter only.
struct Event {
    ms: u64,
    route: &'static str,
    target: u64,
    media_epoch: u64,
    capture_epoch: u64,
    capture_reset: u64,
    status_seq: u64,
    claim_id: Option<i64>,
    scene_rev: u64,
    frame_delta: Option<i64>,
    physical: bool,
    recovery_ms: Option<u64>,
    frame: Option<u64>,
    age_ms: Option<u64>,
    kind: &'static str,
    input_ready: bool,
    input_paused: Option<&'static str>,
    lease: bool,
    target_class: &'static str,
    focused: Option<bool>,
    cleanup_remaining: usize,
    #[cfg(windows)]
    native: nx_win::in_process::input::InputTrace,
    stage: &'static str,
    reason: &'static str,
}

pub(super) fn code(raw: &str) -> &'static str {
    [
        "acquired",
        "executed",
        "cleanup_pending",
        "identity_unknown",
        "pending",
        "rejected",
        "focus_lost",
        "activate_failed",
        "foreground_locked",
        "foreground_busy",
        "observer_unavailable",
        "capture_wait",
        "scene_changed",
        "local_input",
        "occluded",
        "elevated_window",
        "protected",
        "minimized",
        "hidden",
        "media_paused",
        "view_only",
        "read_only",
        "stale_frame",
        "lease_revoked",
        "input_retry",
        "move_skipped",
        "display_panel_blocked",
        "display_target_blocked",
        "disconnected",
        "invalid_request",
        "invalid_binding",
        "claim_pending",
        "stale_claim",
    ]
    .into_iter()
    .find(|s| *s == raw)
    .unwrap_or("other")
}

impl Ring {
    pub(super) fn snapshot(&self, now: u64) -> Vec<String> {
        let elapsed = now.saturating_sub(self.start.unwrap_or(now));
        let cutoff = elapsed.saturating_sub(WINDOW_US) / 1000;
        self.events
            .iter()
            .filter(|e| e.ms >= cutoff)
            .map(|e| format!("{e:?}"))
            .collect()
    }
}

impl State {
    pub(super) fn record(&mut self, stage: &'static str, reason: &'static str, claim: Option<i64>) {
        self.record_request(stage, reason, claim, None);
    }

    pub(super) fn record_request(
        &mut self,
        stage: &'static str,
        reason: &'static str,
        claim: Option<i64>,
        requested: Option<i64>,
    ) {
        let now = self.now();
        let a = self.active.as_ref();
        let scope = (self.authority.session_rev, self.authority.target_rev);
        let mut recovery_ms = None;
        if reason == "acquired" {
            if let Some((session, target, start)) = self.diagnostics.paused.take() {
                if scope == (session, target) {
                    recovery_ms = Some(now.saturating_sub(start) / 1000);
                }
            }
        } else if (stage == "pause"
            || matches!(
                reason,
                "foreground_busy" | "capture_wait" | "scene_changed" | "stale_frame"
            ))
            && !self
                .diagnostics
                .paused
                .is_some_and(|(s, t, _)| scope == (s, t))
        {
            self.diagnostics.paused = Some((scope.0, scope.1, now));
        }
        let paint = a.and_then(|a| a.presented);
        let route = self
            .frames
            .as_ref()
            .or_else(|| self.control.as_ref().map(|(_, lease)| lease))
            .map_or("none", |lease| lease.route());
        let event = Event {
            ms: now.saturating_sub(*self.diagnostics.start.get_or_insert(now)) / 1000,
            route: match route {
                "wifi" | "direct" | "tailscale" | "relay" => route,
                _ => "none",
            },
            target: a.map_or(0, |a| {
                if a.media_epoch != 0 {
                    a.media_epoch
                } else {
                    a.proof.target_rev
                }
            }),
            media_epoch: a.map_or(0, |a| a.media_epoch),
            capture_epoch: a.map_or(0, |a| a.proof.session_epoch),
            capture_reset: a.map_or(0, |a| a.capture_reset),
            status_seq: self.status_seq,
            claim_id: claim.or_else(|| {
                a.and_then(|a| {
                    a.activation
                        .as_ref()
                        .and_then(|p| p.receipt.int_at("claim_id"))
                        .or(a.owner_claim.map(|id| id as i64))
                })
            }),
            scene_rev: self.authority.scene_rev,
            physical: self.backend.input_block() == Some("local_input"),
            frame_delta: paint
                .zip(requested)
                .map(|((p, _), n)| (p.seq as i64).saturating_sub(n)),
            recovery_ms,
            frame: paint.map(|(p, _)| p.seq),
            age_ms: paint.map(|(_, sampled)| now.saturating_sub(sampled) / 1000),
            kind: if paint.is_none() {
                "none"
            } else if a.is_some_and(|a| a.presented_visual_only) {
                "retained"
            } else if stage == "painted" {
                "fresh"
            } else {
                "still"
            },
            input_ready: self.status.as_ref().is_some_and(|s| s.input_ready),
            input_paused: a.and_then(|a| a.input_paused),
            lease: a.is_some_and(|a| a.lease.is_some()),
            target_class: a.map_or("none", |a| {
                if a.window.is_display() {
                    "display"
                } else {
                    self.backend.target_block(a.window).unwrap_or("ordinary")
                }
            }),
            focused: a.and_then(|a| self.backend.target_focus(a.window)),
            cleanup_remaining: self.media.cleanup_remaining(),
            #[cfg(windows)]
            native: {
                let mut trace = nx_win::in_process::input::take_trace();
                if self.native_clock
                    && matches!(stage, "activate" | "input" | "denied" | "grant" | "pause")
                {
                    trace
                        .foreground
                        .get_or_insert_with(nx_win::in_process::input::foreground_class);
                }
                trace
            },
            stage,
            reason,
        };
        let ring = &mut self.diagnostics.events;
        while ring.len() >= LIMIT
            || ring
                .front()
                .is_some_and(|e| event.ms.saturating_sub(e.ms) > 60_000)
        {
            ring.pop_front();
        }
        ring.push_back(event);
    }
}
