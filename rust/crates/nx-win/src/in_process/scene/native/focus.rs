//! One bounded, geometry-only probe after an accepted remote click. No focus hooks.
//! UI Automation providers can stall indefinitely. Never call them from the input
//! path or capture worker, and never keep a provider element between clicks.
use super::*;
use crate::in_process::{guid, Apartment, Com, Guid, Hr, Raw, WindowScene};
use std::{
    ptr::null_mut,
    sync::{
        mpsc::{self, SyncSender},
        Arc, OnceLock, Weak,
    },
    time::{Duration, Instant},
};

const VALID: Duration = Duration::from_millis(1500);
type Reply = OnceLock<Option<[i32; 2]>>;
pub struct EditFocus {
    scene: WindowScene,
    started: Instant,
    reply: Arc<Reply>,
}
struct Job {
    scene: WindowScene,
    started: Instant,
    tap: [i32; 2],
    reply: Weak<Reply>,
}
impl EditFocus {
    pub fn request(scene: WindowScene, point: [u16; 2]) -> Self {
        static WORKER: OnceLock<Option<SyncSender<Job>>> = OnceLock::new();
        let probe = Self {
            scene,
            started: Instant::now(),
            reply: Arc::default(),
        };
        let queued = click(&probe.scene, point).is_some_and(|tap| {
            let worker = WORKER.get_or_init(|| {
                let (tx, rx) = mpsc::sync_channel::<Job>(2);
                std::thread::Builder::new()
                    .name("nx-editor-focus".into())
                    .spawn(move || {
                        let mut client = None;
                        while let Ok(job) = rx.recv() {
                            job.run(&mut client);
                        }
                    })
                    .ok()
                    .map(|_| tx)
            });
            worker.as_ref().is_some_and(|tx| {
                tx.try_send(Job {
                    scene: probe.scene.clone(),
                    started: probe.started,
                    tap,
                    reply: Arc::downgrade(&probe.reply),
                })
                .is_ok()
            })
        });
        if !queued {
            let _ = probe.reply.set(None);
        }
        probe
    }

    /// Outer None means pending, expired or invalidated. Inner None is a miss.
    pub fn result(&self, scene: &WindowScene, size: [usize; 2]) -> Option<Option<[i64; 2]>> {
        if self.started.elapsed() > VALID
            || self.scene != *scene
            || foreground() != scene.base.id.hwnd
        {
            return None;
        }
        Some(
            self.reply
                .get()?
                .and_then(|p| source_point(scene.base.rect, p, size)),
        )
    }
}

fn click(scene: &WindowScene, [x, y]: [u16; 2]) -> Option<[i32; 2]> {
    use crate::in_process::input::coordinate;
    let r = scene.base.rect;
    scene.popups.is_empty().then(|| {
        [
            coordinate(r.left, r.right, x),
            coordinate(r.top, r.bottom, y),
        ]
    })
}

fn source_point(r: Rect, [x, y]: [i32; 2], [w, h]: [usize; 2]) -> Option<[i64; 2]> {
    let (rw, rh) = r.size().ok()?;
    if !r.contains(x, y) || w == 0 || h == 0 {
        return None;
    }
    Some([
        i64::from(x - r.left) * w as i64 / rw as i64,
        i64::from(y - r.top) * h as i64 / rh as i64,
    ])
}

impl Job {
    fn live(&self) -> bool {
        self.reply.strong_count() != 0
            && self.started.elapsed() < VALID
            && self.scene.validate(self.scene.root).is_ok()
            && !draw::affinity(self.scene.base.id).is_some_and(|a| a != 0)
    }

    fn run(&self, client: &mut Option<Client>) {
        // SendInput queues WM_LBUTTONUP; let the target dispatch it. Chromium
        // may not have published its accessibility node on the first pass.
        for delay in [40, 120] {
            std::thread::sleep(Duration::from_millis(delay).saturating_sub(self.started.elapsed()));
            if !self.live() {
                return;
            }
            let hit = self.probe(client);
            if hit.is_some() || delay == 120 {
                if self.live() {
                    if let Some(reply) = self.reply.upgrade() {
                        let _ = reply.set(hit);
                    }
                }
                return;
            }
        }
    }

    fn probe(&self, client: &mut Option<Client>) -> Option<[i32; 2]> {
        let base = self.scene.base.id;
        let mut gui = GuiThreadInfo {
            size: size_of::<GuiThreadInfo>() as u32,
            ..Default::default()
        };
        // SAFETY: query the foreground queue into a fully sized GUITHREADINFO.
        if unsafe { GetGUIThreadInfo(0, &mut gui) } == 0
            || gui.active != base.hwnd
            || gui.menu != 0
            || gui.move_size != 0
            || !belongs(gui.focus, base)
        {
            return None;
        }
        let kind = class(gui.focus);
        if kind == "edit" || kind.starts_with("richedit") {
            // SAFETY: scalar style lookup, no WM_GETTEXT or messages to the control.
            let style = unsafe { GetWindowLongW(gui.focus, -16) };
            let bounds = bounds(gui.focus).ok()?;
            if style == 0
                || style & (0x20 | 0x800) != 0
                || !bounds.contains(self.tap[0], self.tap[1])
            {
                return None;
            }
            let r = gui.caret_rect;
            if gui.caret == gui.focus && r.bottom > r.top {
                let mut pos = [r.left, r.top.midpoint(r.bottom)];
                // SAFETY: two contiguous i32 fields have POINT layout.
                if unsafe { ClientToScreen(gui.focus, &mut pos) } != 0
                    && bounds.contains(pos[0], pos[1])
                {
                    return Some(pos);
                }
            }
            return Some(anchor(bounds, self.tap));
        }
        if !class(base.hwnd).starts_with("chrome_widgetwin_") {
            return None;
        }
        if client.is_none() {
            *client = Client::open();
        }
        client.as_ref()?.editor(base, self.tap)
    }
}

fn anchor(r: Rect, tap: [i32; 2]) -> [i32; 2] {
    // Keep a full-page editor near the click, not the centre of the document.
    if r.bottom.saturating_sub(r.top) > 128 {
        tap
    } else {
        [r.left.midpoint(r.right), r.top.midpoint(r.bottom)]
    }
}

fn belongs(hwnd: isize, base: WindowId) -> bool {
    let mut pid = 0;
    // SAFETY: scalar HWND queries and one DWORD out parameter.
    unsafe {
        hwnd != 0
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == base.pid
            && GetAncestor(hwnd, GA_ROOT) == base.hwnd
            && IsWindowEnabled(hwnd) != 0
            && IsWindowVisible(hwnd) != 0
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn ClientToScreen(hwnd: isize, point: *mut [i32; 2]) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        class: *const Guid,
        outer: Raw,
        context: u32,
        iid: *const Guid,
        object: *mut Raw,
    ) -> Hr;
}
#[link(name = "oleaut32")]
unsafe extern "system" {
    fn VariantClear(v: *mut Property) -> Hr;
}
// VARIANT including the two-pointer record union on x64.
#[repr(C, align(8))]
struct Property {
    vt: u16,
    reserved: [u16; 3],
    data: PropertyData,
}
#[repr(C)]
union PropertyData {
    int: i32,
    boolean: i16,
    reserved: [usize; 2],
}

struct Client {
    ui: Com,
    _apartment: Apartment,
}
impl Client {
    fn open() -> Option<Self> {
        let apartment = Apartment::open().ok()?;
        let mut raw = null_mut();
        // SAFETY: CLSID_CUIAutomation, IID_IUIAutomation in this worker's MTA.
        let hr = unsafe {
            CoCreateInstance(
                &guid(0xff48dba460ef4201aa8754103eef594e),
                null_mut(),
                1,
                &guid(0x30cbe57dd9d0452aab137ac5ac4825ee),
                &mut raw,
            )
        };
        (hr >= 0).then_some(())?;
        Some(Self {
            ui: Com::take(raw).ok()?,
            _apartment: apartment,
        })
    }

    fn editor(&self, base: WindowId, tap: [i32; 2]) -> Option<[i32; 2]> {
        let mut out = null_mut();
        // SAFETY: IUIAutomation::GetFocusedElement and IUIAutomationElement's
        // Current* getters. Slots 20/21 return int, 26/28/35/38 BOOL, 43 RECT.
        unsafe {
            if foreground() != base.hwnd || com!(self.ui.raw(),8,(*mut Raw)->Hr,&mut out) < 0 {
                return None;
            }
            let el = Com::take(out).ok()?;
            let get = |slot| {
                let mut v = 0;
                (com!(el.raw(),slot,(*mut i32)->Hr,&mut v) >= 0).then_some(v)
            };
            if get(20)? as u32 != base.pid
                || !matches!(get(21)?, 50004 | 50026)
                || get(35)? != 0
                || get(26)? == 0
                || get(28)? == 0
                || get(38)? != 0
                || !self.owned(&el, base)
            {
                return None;
            }
            // LegacyIAccessible.State and IsTextEditPatternAvailable only.
            let state = property(&el, 30096, 3)?;
            if !editable_state(state) || property(&el, 30149, 11)? as i16 == 0 {
                return None;
            }
            let mut r = Rect::default();
            if com!(el.raw(),43,(*mut Rect)->Hr,&mut r) < 0 || !r.contains(tap[0], tap[1]) {
                return None;
            }
            Some(anchor(r, tap))
        }
    }

    fn owned(&self, el: &Com, base: WindowId) -> bool {
        let mut out = null_mut();
        // SAFETY: RawViewWalker, CurrentNativeWindowHandle and GetParentElement.
        // Each returned interface owns one reference; keep its parent live.
        unsafe {
            if com!(self.ui.raw(),16,(*mut Raw)->Hr,&mut out) < 0 {
                return false;
            }
            let Ok(walker) = Com::take(out) else {
                return false;
            };
            let mut parent: Option<Com> = None;
            for _ in 0..16 {
                let current = parent.as_ref().unwrap_or(el);
                let mut hwnd = 0;
                if com!(current.raw(),36,(*mut isize)->Hr,&mut hwnd) < 0 {
                    return false;
                }
                if hwnd != 0 {
                    return belongs(hwnd, base);
                }
                out = null_mut();
                if com!(walker.raw(),3,(Raw,*mut Raw)->Hr,current.raw(),&mut out) < 0 {
                    return false;
                }
                parent = Com::take(out).ok();
                if parent.is_none() {
                    return false;
                }
            }
        }
        false
    }
}

fn editable_state(state: i32) -> bool {
    // Focused, neither unavailable, read-only nor protected.
    state & (0x4 | 0x1 | 0x40 | 0x20000000) == 0x4
}

fn property(el: &Com, id: i32, vt: u16) -> Option<i32> {
    let mut v = Property {
        vt: 0,
        reserved: [0; 3],
        data: PropertyData { reserved: [0; 2] },
    };
    // SAFETY: GetCurrentPropertyValue receives a zeroed VARIANT. Release even
    // an unexpected VT_UNKNOWN ("not supported") in this same apartment.
    unsafe {
        let hr = com!(el.raw(),10,(i32,*mut Property)->Hr,id,&mut v);
        let result = match v.vt {
            3 if hr >= 0 && vt == 3 => Some(v.data.int),
            11 if hr >= 0 && vt == 11 => Some(i32::from(v.data.boolean)),
            _ => None,
        };
        VariantClear(&mut v);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_focus_filters_sensitive_and_readonly() {
        assert!(editable_state(1048580));
        for state in [0, 1048644, 537919492, 5] {
            assert!(!editable_state(state));
        }
    }

    #[test]
    fn edit_focus_maps_only_inside_the_matching_frame() {
        let r = Rect {
            left: -1600,
            top: -240,
            right: -320,
            bottom: 480,
        };
        assert_eq!(source_point(r, [-960, 120], [640, 360]), Some([320, 180]));
        assert_eq!(source_point(r, [-321, 479], [640, 360]), Some([639, 359]));
        assert_eq!(source_point(r, [-320, 479], [640, 360]), None);
        assert_eq!(source_point(r, [-1601, 120], [640, 360]), None);
        assert_eq!(source_point(r, [-960, 120], [0, 360]), None);
    }
}
