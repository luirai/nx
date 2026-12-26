//! Restricted browsing of the local tray panel, never a Windows input path.
//! The native host publishes only rectangles for safe navigation controls.
//! It checks the live DOM again before acting. No bridge method, label,
//! account identifier or executable content is supplied by the phone.
use super::*;
use nx_win::in_process::input::PanelHit;

pub(crate) struct Map {
    hwnd: isize,
    revision: u32,
    buttons: Vec<[u16; 4]>,
}

impl Map {
    pub(crate) fn parse(hwnd: isize, payload: &[u8]) -> Option<Arc<Self>> {
        if hwnd == 0 || payload.len() > 2048 {
            return None;
        }
        let data = Json::parse_bytes(payload).ok()?;
        let (revision, rectangles) = data.as_array()?.split_first()?;
        let revision = u32::try_from(revision.as_i64()?).ok()?;
        if revision == 0 || rectangles.len() > 32 {
            return None;
        }
        let mut buttons = Vec::new();
        for rect in rectangles {
            let mut button = [0; 4];
            let values = rect.as_array()?;
            if values.len() != 4 {
                return None;
            }
            for (out, n) in button.iter_mut().zip(values) {
                *out = u16::try_from(n.as_i64()?).ok()?;
            }
            buttons.push(button);
        }
        Some(Arc::new(Self {
            hwnd,
            revision,
            buttons,
        }))
    }

    fn accepts(&self, [x, y]: [u16; 2]) -> bool {
        self.buttons
            .iter()
            .any(|&[l, t, r, b]| (l..r).contains(&x) && (t..b).contains(&y))
    }
}

pub(super) struct Pending {
    map: Arc<Map>,
    hit: PanelHit,
    lease: u64,
    time: u64,
    wheel: i16,
}

impl Active {
    pub(super) fn queue_panel(
        &mut self,
        route: Option<&Arc<Map>>,
        hit: PanelHit,
        events: &[Event],
        now: u64,
    ) -> bool {
        let Some(map) = route else { return false };
        if self.media_epoch == 0
            || self.viewport.is_none()
            || self.lease.is_none()
            || self.gesture.is_some()
            || !hit.matches(map.hwnd, self.window)
        {
            return false;
        }
        let wheel = match events {
            [] => return true,
            [Event::Click(0)] if map.accepts(hit.position) => 0,
            [Event::Wheel(delta)] => *delta,
            _ => return false,
        };
        // Only one action may cross a UI tick. Never replay an old click
        // against a different lease or overwrite it with a later gesture.
        if self.panel_action.is_some() {
            return false;
        }
        self.panel_action = Some(Pending {
            map: map.clone(),
            hit,
            lease: self.next_lease,
            time: now,
            wheel,
        });
        true
    }
}

impl MediaChannels {
    pub(crate) fn poll_panel(&self, map: Option<Arc<Map>>, run: impl FnOnce(&str)) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        state.panel = map;
        let Some(action) = state.active.as_mut().and_then(|a| a.panel_action.take()) else {
            return;
        };
        let Some((_, owner)) = state.control.clone() else {
            return;
        };
        let _ = state.input_authorized(&owner, |state, now| {
            let Some(active) = &state.active else {
                return Ok(());
            };
            if active.lease.is_some()
                && active.next_lease == action.lease
                && active.gesture.is_none()
                && now.saturating_sub(action.time) < 180_000
                && state
                    .panel
                    .as_ref()
                    .is_some_and(|map| Arc::ptr_eq(map, &action.map))
                && action.hit.matches(action.map.hwnd, active.window)
            {
                let [x, y] = action.hit.position;
                let deadline = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    + 150;
                // Numeric literals only. Script dispatch is asynchronous.
                run(&format!(
                    "window.nxBrowsePanel?.({},{x},{y},{},{deadline})",
                    action.map.revision, action.wheel
                ));
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_needs_explicit_rectangles_and_rejects_malformed_maps() {
        let map = Map::parse(12, b"[1,[10,20,30,40]]").unwrap();
        assert!(map.accepts([10, 20]));
        for p in [[9, 20], [20, 19], [30, 30], [29, 40]] {
            assert!(!map.accepts(p));
        }
        assert!(!Map::parse(12, b"[2]").unwrap().accepts([10, 20]));
        for data in [
            "[]",
            "[0]",
            "[1,[-1,0,6,7]]",
            "[1,[1,2,3,65536]]",
            "[1,1]",
            "[1,\"run\"]",
        ] {
            assert!(Map::parse(12, data.as_bytes()).is_none());
        }
    }
}
