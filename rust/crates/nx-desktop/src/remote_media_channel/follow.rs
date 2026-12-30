//! Suggestions never activate an HWND. A fresh selection checks the foreground
//! and physical-input generation again before opening the new capture.
use super::*;

const CAUSE_US: u64 = 3_500_000;
const STABLE_US: u64 = 120_000;

#[derive(Clone, Copy)]
struct Cause {
    source: WindowId,
    epoch: u64,
    expires: u64,
}

#[derive(Clone, Copy)]
struct Offer {
    from: WindowId,
    to: WindowId,
    epoch: u64,
    back: bool,
    expires: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Carrier {
    pub annex: Option<AnnexMode>,
    pub ordered: bool,
    pub viewport: Option<Viewport>,
    pub paint_window: bool,
    pub local_pointer: bool,
}

#[derive(Default)]
pub(super) struct Follow {
    seq: u64,
    physical: Option<u64>,
    cause: Option<Cause>,
    candidate: Option<(WindowId, u64)>,
    offer: Option<Offer>,
    // Store only verified edges of successful selections, never lease data.
    history: Vec<(WindowId, WindowId)>,
    pub gone: Option<Carrier>,
}

impl Follow {
    pub(super) fn arm(&mut self, source: WindowId, epoch: u64, physical: u64, now: u64) {
        self.physical = Some(physical);
        self.candidate = None;
        self.offer = None;
        self.cause = Some(Cause {
            source,
            epoch,
            expires: now.saturating_add(CAUSE_US),
        });
    }

    pub(super) fn cancel(&mut self) {
        self.cause = None;
        self.candidate = None;
        self.offer = None;
        // Physical takeover ends all automatic transitions. Keep the verified
        // history so an explicit Back gesture still works after destruction.
        self.physical = None;
    }

    pub(super) fn stop(&mut self, active: Option<&Active>, gone: Option<u64>) {
        self.cause = None;
        if let Some(a) = active {
            self.gone =
                (gone == Some(a.media_epoch) && !self.history.is_empty()).then_some(Carrier {
                    annex: a.annex,
                    ordered: a.ordered,
                    viewport: a.viewport,
                    paint_window: a.paint_window,
                    local_pointer: a.local_pointer,
                });
        }
        if gone.is_none() {
            self.cancel();
            self.history.clear();
            self.gone = None;
        }
    }

    pub(super) fn rebind(&mut self, id: WindowId) {
        self.cause = None;
        self.candidate = None;
        self.offer = None;
        self.gone = None;
        if self.history.last().is_some_and(|&(_, target)| target != id) {
            self.history.clear();
        }
    }

    pub(super) fn selected(&mut self, message: &Json, id: WindowId) {
        if message.contains_key("followSeq") {
            if let Some(o) = self.offer {
                if o.back {
                    self.history.pop();
                } else {
                    // Dropping only the duplicate would leave a disconnected edge.
                    if let Some(i) = self.history.iter().position(|&(source, _)| source == id) {
                        self.history.drain(..=i);
                    }
                    self.history.push((o.from, id));
                }
            }
        } else if message.bool_at("jumpBack") == Some(true)
            && self.history.last().is_some_and(|&(source, _)| source == id)
        {
            self.history.pop();
        } else {
            self.history.clear();
        }
    }
}

impl State {
    fn safe_foreground(&self, id: WindowId) -> bool {
        !id.is_display()
            && id.pid != std::process::id()
            && self.backend.verify_target(id).is_ok()
            && self.backend.target_visibility(id) == "ready"
            && self.backend.target_block(id).is_none()
            && !self.backend.elevated_foreground()
            && self.backend.foreground_owner() == id.hwnd
            && self.backend.input_block().is_none()
            && Some(self.backend.physical_generation()) == self.follow.physical
    }

    pub(super) fn accepts_follow(&self, message: &Json, target: Option<WindowId>) -> bool {
        let Some(o) = self.follow.offer else {
            return false;
        };
        message.int_at("sessionRev") == Some(self.authority.session_rev as i64)
            && message.int_at("targetRev") == Some(self.authority.target_rev as i64)
            && message.int_at("followSeq") == Some(self.follow.seq as i64)
            && self.now() < o.expires
            && message.bool_at("activate") != Some(true)
            && target == Some(o.to)
            && self.active.as_ref().map_or_else(
                || o.back && self.target_gone.is_some() && self.follow.gone.is_some(),
                |a| {
                    a.window == o.from
                        && a.proof.session_epoch == o.epoch
                        && a.lease.is_none()
                        && a.activation.is_none()
                        && !a.local_takeover
                        && self.backend.verify_target(o.from).is_ok()
                        && self.backend.target_focus(o.from) == Some(false)
                },
            )
            && self.permission(target, false, self.now()).is_none()
            && self
                .backend
                .follow_candidate(o.to.hwnd)
                .is_some_and(|e| e.id == o.to)
            && self.safe_foreground(o.to)
    }

    pub(super) fn follow_status(
        &mut self,
        status: &TargetStatus,
        reply: &mut Json,
        now: u64,
        allowed: bool,
    ) {
        if self.follow.physical.is_none()
            || (self.follow.cause.is_none()
                && self.follow.history.is_empty()
                && self.follow.offer.is_none())
        {
            return;
        }
        if !allowed
            || !self.permitted()
            || Some(self.backend.physical_generation()) != self.follow.physical
            || self.active.as_ref().is_some_and(|a| a.local_takeover)
        {
            self.follow.cancel();
            return;
        }
        // Only these control messages deliver transition suggestions to the viewer.
        if !matches!(reply.str_at("type"), Some("targetStatus" | "pong")) {
            return;
        }
        let Some(from) = status.window else { return };
        if self
            .follow
            .cause
            .is_some_and(|c| c.source != from || c.epoch != status.generation || now >= c.expires)
        {
            self.follow.cause = None;
        }
        if !matches!(status.reason, "focus_lost" | "destroyed")
            || self
                .active
                .as_ref()
                .is_some_and(|a| a.lease.is_some() || a.activation.is_some())
        {
            self.follow.candidate = None;
            self.follow.offer = None;
            return;
        }
        let hwnd = self.backend.foreground_owner();
        let parent = self
            .follow
            .history
            .last()
            .filter(|(_, child)| *child == from)
            .map(|&(id, _)| id);
        let back = parent.is_some_and(|id| id.hwnd == hwnd);
        if hwnd == 0
            || hwnd == from.hwnd
            || (!back && self.follow.cause.is_none() && self.follow.offer.is_none())
        {
            self.follow.candidate = None;
            self.follow.offer = None;
            return;
        }
        if let Some(o) = self.follow.offer {
            if now >= o.expires {
                self.follow.cancel();
                return;
            }
            if o.from != from
                || o.epoch != status.generation
                || hwnd != o.to.hwnd
                || !self.safe_foreground(o.to)
            {
                self.follow.offer = None;
                self.follow.candidate = None;
            }
            // The original targetStatus (or pong) already carried this event.
            return;
        }
        if !back && status.reason == "destroyed" {
            return;
        }
        if self
            .follow
            .candidate
            .is_some_and(|(id, at)| id.hwnd == hwnd && now < at.saturating_add(STABLE_US))
        {
            return;
        }
        let Some(entry) = self.backend.follow_candidate(hwnd) else {
            self.follow.candidate = None;
            return;
        };
        let to = entry.id;
        if (back && parent != Some(to))
            || !self.safe_foreground(to)
            || (status.reason != "destroyed"
                && (self.backend.verify_target(from).is_err()
                    || self.backend.target_focus(from) != Some(false)))
        {
            self.follow.candidate = None;
            return;
        }
        if self.follow.candidate.is_none_or(|(id, _)| id != to) {
            self.follow.candidate = Some((to, now));
            return;
        }
        let expires = if back {
            now.saturating_add(CAUSE_US)
        } else if let Some(cause) = self.follow.cause {
            cause.expires
        } else {
            return;
        };
        self.follow.cause = None;
        self.follow.candidate = None;
        self.follow.seq += 1;
        self.follow.offer = Some(Offer {
            from,
            to,
            epoch: status.generation,
            back,
            expires,
        });
        self.status_seq += 1;
        let (source, target) = if back { (to, from) } else { (from, to) };
        reply.set(
            if back { "sourceReady" } else { "autoFollow" },
            Json::object([
                ("seq", Json::Int(self.follow.seq as i64)),
                ("sourceId", window_id(source).into()),
                ("targetId", window_id(target).into()),
                ("epoch", Json::Int(status.generation as i64)),
                (
                    "title",
                    entry.title.chars().take(96).collect::<String>().into(),
                ),
            ]),
        );
    }
}
