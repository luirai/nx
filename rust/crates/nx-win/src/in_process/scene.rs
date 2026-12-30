//! A window share only follows its own foreground native file picker and
//! verified popups. A separately selected monitor has its own bounded WGC
//! stream. A window capture failure never changes the type of share.
use super::{verify_window, CaptureSource, Desktop, Surface, WgcSource, WindowId};
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub(super) fn check_capture_budget(width: i32, height: i32) -> io::Result<()> {
    if width > 8192 || height > 8192 || i64::from(width) * i64::from(height) > 16_777_216 {
        return Err(io::Error::new(ErrorKind::FileTooLarge, "window_too_large"));
    }
    Ok(())
}

impl Rect {
    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn size(self) -> io::Result<(usize, usize)> {
        let width = self.right.saturating_sub(self.left);
        let height = self.bottom.saturating_sub(self.top);
        check_capture_budget(width, height)?;
        if width < 1 || height < 1 {
            return Err(ErrorKind::Unsupported.into());
        }
        Ok((width as usize, height as usize))
    }

    fn contains(self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layer {
    id: WindowId,
    rect: Rect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowScene {
    root: WindowId,
    // The keyboard owner for a display frame. It is not a pointer constraint.
    display_focus: isize,
    monitor: isize,
    base: Layer,
    // Topmost first, in hit-test order.
    popups: Vec<Layer>,
}

// Windows may momentarily have no foreground HWND during a hand-off.
// Keep this a denial for every input operation, even during that gap.
#[derive(Debug)]
pub(super) struct NoForeground;

impl std::fmt::Display for NoForeground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no foreground window")
    }
}

impl std::error::Error for NoForeground {}

pub(super) fn check_foreground(root: WindowId) -> io::Result<()> {
    verify_window(root)?;
    if root.is_display() {
        return Ok(());
    }
    let hwnd = native::foreground();
    if hwnd == 0 {
        Err(io::Error::new(ErrorKind::PermissionDenied, NoForeground))
    } else if hwnd == root.hwnd || native::owned_dialog(root, hwnd).is_some() {
        Ok(())
    } else {
        Err(ErrorKind::PermissionDenied.into())
    }
}

impl WindowScene {
    pub fn depth(&self) -> u8 {
        if !self.popups.is_empty() {
            2
        } else if self.base.id != self.root {
            1
        } else {
            0
        }
    }

    fn snapshot(root: WindowId) -> io::Result<Self> {
        if root.is_display() {
            let rect = super::display::bounds(root)?;
            return Ok(Self {
                root,
                display_focus: native::foreground(),
                monitor: root.hwnd,
                base: Layer { id: root, rect },
                popups: Vec::new(),
            });
        }
        verify_window(root)?;
        let foreground = native::foreground();
        let id = native::owned_dialog(root, foreground).unwrap_or(root);
        let base = Layer {
            id,
            rect: native::bounds(id.hwnd)?,
        };
        let popups = if id.hwnd == foreground {
            native::popups(id)?
        } else {
            Vec::new()
        };
        let scene = Self {
            root,
            base,
            display_focus: 0,
            monitor: super::input::monitor(id.hwnd),
            popups,
        };
        scene.bounds().size()?;
        // Protection changes must also invalidate any retained frame and
        // its input mapping while a secondary surface is being shown.
        // Unknown affinity can use WGC only. Drawing requires explicit WDA_NONE.
        if window_capture_protected(root)
            || window_capture_protected(base.id)
            || scene.popups.iter().any(|p| window_capture_protected(p.id))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(scene)
    }

    pub(super) fn foreground(root: WindowId) -> io::Result<Self> {
        let scene = Self::snapshot(root)?;
        if !root.is_display() && native::foreground() != scene.base.id.hwnd {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(scene)
    }

    pub fn validate(&self, root: WindowId) -> io::Result<()> {
        if self.root != root {
            return Err(ErrorKind::WouldBlock.into());
        }
        if root.is_display() {
            return verify_window(root);
        }
        if *self != Self::foreground(root)? {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    pub(super) fn display_focus(&self) -> isize {
        self.display_focus
    }

    pub(super) fn root(&self) -> WindowId {
        self.root
    }

    pub(super) fn bounds(&self) -> Rect {
        self.popups
            .iter()
            .fold(self.base.rect, |rect, layer| rect.union(layer.rect))
    }

    pub(super) fn hit(&self, hwnd: isize, x: i32, y: i32) -> bool {
        self.layer_at(x, y)
            .is_some_and(|layer| layer.id.hwnd == hwnd && verify_window(layer.id).is_ok())
    }

    fn layer_at(&self, x: i32, y: i32) -> Option<&Layer> {
        self.popups
            .iter()
            .chain([&self.base])
            .find(|layer| layer.rect.contains(x, y))
    }
}

pub fn window_capture_protected(id: WindowId) -> bool {
    !id.is_display() && native::draw::affinity(id).is_some_and(|mode| mode != 0)
}

struct Stream {
    id: WindowId,
    source: Option<WgcSource>,
    surface: Option<Surface>,
}

impl Stream {
    fn open(layout: &WindowScene, id: WindowId, overlay: bool) -> io::Result<Self> {
        let source = match WgcSource::open_with_pointer(id, overlay) {
            Ok(source) => Some(source),
            Err(error) if error.kind() == ErrorKind::FileTooLarge => return Err(error),
            Err(_) if !id.is_display() && native::draw::allowed(layout, id) => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            id,
            source,
            surface: None,
        })
    }

    fn capture(&mut self, layout: &WindowScene, rev: u64, seq: u64) -> io::Result<Surface> {
        match &mut self.source {
            Some(session) => session.capture(rev, seq),
            None => native::draw::render(layout, self.id),
        }
    }
}

type Geometry = (WindowId, i32, i32, isize, u32);

fn geometry(scene: &WindowScene) -> Geometry {
    let layer = &scene.base;
    let r = layer.rect;
    let (monitor, dpi) = if layer.id.is_display() {
        (0, 0)
    } else {
        super::controls::output(layer.id.hwnd)
    };
    (layer.id, r.right - r.left, r.bottom - r.top, monitor, dpi)
}

fn encode_size(w: usize, h: usize) -> (usize, usize) {
    let ratio = (3840.0 / w as f64).min(2160.0 / h as f64).min(1.0);
    (
        (w as f64 * ratio).round() as usize,
        (h as f64 * ratio).round() as usize,
    )
}

#[test]
fn portrait_source_scales_uniformly() {
    assert_eq!(encode_size(1440, 2880), (1080, 2160));
    assert_eq!(encode_size(1920, 1080), (1920, 1080));
}

pub struct WindowCapture {
    root: WindowId,
    overlay: bool,
    scene: Option<WindowScene>,
    streams: Vec<Stream>,
    parked_root: Option<Stream>,
    geometry: Geometry,
    changed: Option<(Geometry, std::time::Instant)>,
    waiting: Option<std::time::Instant>,
}

impl WindowCapture {
    pub fn open_with_pointer(root: WindowId, overlay: bool) -> io::Result<Self> {
        let scene = WindowScene::snapshot(root)?;
        let stream =
            Stream::open(&scene, scene.base.id, overlay).map_err(|err| transient(root, err))?;
        Ok(Self {
            root,
            overlay: stream
                .source
                .as_ref()
                .map_or(overlay, WgcSource::pointer_overlay),
            scene: None,
            streams: vec![stream],
            parked_root: None,
            geometry: geometry(&scene),
            changed: None,
            waiting: Some(std::time::Instant::now()),
        })
    }

    pub fn pointer_overlay(&self) -> bool {
        self.overlay
    }

    /// A miss while switching must not be served from the previous scene.
    pub fn scene(&self) -> Option<&WindowScene> {
        self.scene.as_ref()
    }

    fn sample(&mut self, layout: &WindowScene, rev: u64, seq: u64) -> io::Result<Surface> {
        let ids = std::iter::once(layout.base.id).chain(layout.popups.iter().rev().map(|p| p.id));
        if self.streams.iter().map(|s| s.id).ne(ids.clone()) {
            // Keep the verified root session when transient owned windows
            // enter or leave the scene. Discard the pixels of the old layout.
            let mut old = std::mem::take(&mut self.streams);
            if let Some(root) = self.parked_root.take() {
                old.push(root);
            }
            let mut streams = Vec::new();
            for id in ids {
                let existing = old.iter().position(|stream| stream.id == id);
                let mut stream = if let Some(index) = existing {
                    old.swap_remove(index)
                } else {
                    match Stream::open(layout, id, self.overlay) {
                        Ok(stream) => stream,
                        Err(error) => {
                            old.extend(streams);
                            self.parked_root =
                                old.into_iter().find(|stream| stream.id == self.root);
                            return Err(error);
                        }
                    }
                };
                if self.overlay && stream.source.as_ref().is_some_and(|s| !s.pointer_overlay()) {
                    old.extend(streams);
                    self.parked_root = old.into_iter().find(|stream| stream.id == self.root);
                    return Err(ErrorKind::Unsupported.into());
                }
                stream.surface = None;
                streams.push(stream);
            }
            self.parked_root = old.into_iter().find(|stream| stream.id == self.root);
            self.streams = streams;
        }
        if layout.popups.is_empty() {
            return self.streams[0].capture(layout, rev, seq);
        }

        let mut updated = false;
        for stream in &mut self.streams {
            match stream.capture(layout, rev, seq) {
                Ok(frame) => {
                    stream.surface = Some(frame);
                    updated = true;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock && stream.source.is_some() => {}
                Err(err) if err.kind() == ErrorKind::Interrupted && stream.id != self.root => {
                    self.streams.retain(|stream| stream.id == self.root);
                    return Err(ErrorKind::WouldBlock.into());
                }
                Err(err) => return Err(err),
            }
        }
        if !updated {
            return Err(ErrorKind::WouldBlock.into());
        }
        let bounds = layout.bounds();
        let (width, height) = bounds.size()?;
        let mut output = Surface {
            width,
            height,
            bgra: vec![0; width * height * 4],
            sample_us: u64::MAX,
        };
        // The gaps between windows remain black. Only copy bytes obtained
        // from each individual, explicitly bound window. Preserve the oldest
        // layer timestamp so a retained base cannot authorize current input.
        for (stream, layer) in self
            .streams
            .iter()
            .zip(std::iter::once(&layout.base).chain(layout.popups.iter().rev()))
        {
            let input = stream.surface.as_ref().ok_or(ErrorKind::WouldBlock)?;
            paste(&mut output, bounds, input, layer.rect)?;
        }
        Ok(output)
    }
}

fn transient(root: WindowId, err: io::Error) -> io::Error {
    // A transient picker disappearing never means the shared window was destroyed.
    verify_window(root).err().unwrap_or_else(|| {
        if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::Interrupted) {
            ErrorKind::WouldBlock.into()
        } else {
            err
        }
    })
}

impl CaptureSource for WindowCapture {
    type Surface = Surface;
    fn capture(&mut self, rev: u64, seq: u64) -> io::Result<Surface> {
        let before = self.scene.take();
        let layout = WindowScene::snapshot(self.root)?;
        let observed = geometry(&layout);
        if observed != self.geometry && observed.0 == self.geometry.0 {
            if self.changed.is_none_or(|(last, _)| last != observed) {
                self.changed = Some((observed, std::time::Instant::now()));
            }
            if self
                .changed
                .is_some_and(|(_, at)| at.elapsed().as_millis() >= 120)
            {
                return Err(ErrorKind::Interrupted.into());
            }
            return Err(ErrorKind::WouldBlock.into());
        }
        self.changed = None;
        let sample = self.sample(&layout, rev, seq);
        if sample.is_ok() {
            self.waiting = None;
        } else if sample
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
            && (before.is_none() || before.as_ref() != Some(&layout) || self.waiting.is_some())
        {
            let start = self.waiting.get_or_insert_with(std::time::Instant::now);
            if start.elapsed().as_secs() >= 1 {
                return Err(ErrorKind::Interrupted.into());
            }
        }
        if sample
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::Interrupted)
        {
            if layout.base.id == self.root {
                return sample;
            }
            self.streams.retain(|stream| stream.id == self.root);
        }
        if self.root.is_display() {
            // Check again after copying, including no-change frames. A foreground
            // transition should not discard mouse input. Never attribute pixels
            // already on screen to a newly focused keyboard recipient.
            let current = WindowScene::snapshot(self.root)?;
            if sample.is_ok() {
                let mut next = layout;
                if current.display_focus != next.display_focus {
                    next.display_focus = 0;
                }
                self.scene = Some(next);
            } else if sample
                .as_ref()
                .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
            {
                self.scene = before;
            }
            return sample;
        }
        if layout != WindowScene::snapshot(self.root).map_err(|e| transient(self.root, e))? {
            return Err(ErrorKind::WouldBlock.into());
        }
        let unchanged_wgc = before.as_ref() == Some(&layout)
            && !self.streams.is_empty()
            && self.streams.iter().all(|s| s.source.is_some());
        if sample.is_ok() || unchanged_wgc {
            self.scene = Some(layout);
        }
        // The input scene retains the signed physical bounds. Only the encoded
        // pixels shrink, so normalized pointer positions map to the original HWND.
        sample
            .map_err(|e| transient(self.root, e))
            .and_then(|frame| {
                let (width, height) = encode_size(frame.width, frame.height);
                if (width, height) == (frame.width, frame.height) {
                    return Ok(frame);
                }
                if width < 16 || height < 16 {
                    return Err(ErrorKind::Unsupported.into());
                }
                Ok(Surface {
                    width,
                    height,
                    bgra: super::scaled_pixels(&frame, width, height),
                    sample_us: frame.sample_us,
                })
            })
    }
}

fn paste(output: &mut Surface, canvas: Rect, frame: &Surface, rect: Rect) -> io::Result<()> {
    let (width, height) = rect.size()?;
    if rect.union(canvas) != canvas
        || (frame.width, frame.height) != (width, height)
        || frame.bgra.len() != width * height * 4
    {
        return Err(ErrorKind::WouldBlock.into());
    }
    output.sample_us = output.sample_us.min(frame.sample_us);
    let x = (rect.left - canvas.left) as usize;
    let y = (rect.top - canvas.top) as usize;
    for (row, pixels) in frame.bgra.chunks_exact(width * 4).enumerate() {
        let start = ((y + row) * output.width + x) * 4;
        output.bgra[start..start + pixels.len()].copy_from_slice(pixels);
    }
    Ok(())
}

mod native;
pub use native::focus::EditFocus;

#[cfg(test)]
mod tests {
    #[test]
    fn oversized_capture_has_a_distinct_reason() {
        for (right, bottom) in [(8193, 100), (100, 8193), (4096, 4097)] {
            let error = Rect {
                left: 0,
                top: 0,
                right,
                bottom,
            }
            .size()
            .unwrap_err();
            assert_eq!(error.to_string(), "window_too_large");
        }
        assert!(Rect {
            left: 0,
            top: 0,
            right: 4096,
            bottom: 4096
        }
        .size()
        .is_ok());
    }

    use super::*;

    fn layer(hwnd: isize, left: i32, top: i32, right: i32, bottom: i32) -> Layer {
        Layer {
            id: WindowId {
                hwnd,
                pid: hwnd as u32,
                created_filetime: 1,
            },
            rect: Rect {
                left,
                top,
                right,
                bottom,
            },
        }
    }

    fn frame(width: usize, height: usize, color: u8) -> Surface {
        Surface {
            width,
            height,
            sample_us: u64::from(color),
            bgra: vec![color; width * height * 4],
        }
    }

    #[test]
    fn list_beyond_picker_is_visible_and_gaps_never_target_other_windows() {
        let root = layer(1, 0, 0, 40, 40).id;
        let base = layer(2, -10, -3, -7, -1);
        let list = layer(3, -9, -2, -6, 1);
        let scene = WindowScene {
            root,
            display_focus: 0,
            monitor: 0,
            base,
            popups: vec![list],
        };
        let bounds = scene.bounds();
        assert_eq!(bounds.size().unwrap(), (4, 4));
        let mut pixels = frame(4, 4, 0);
        pixels.sample_us = u64::MAX;
        paste(&mut pixels, bounds, &frame(3, 2, 20), base.rect).unwrap();
        paste(&mut pixels, bounds, &frame(3, 3, 10), list.rect).unwrap();
        assert_eq!(pixels.sample_us, 10);
        for (x, y, expected) in [
            (-10, -3, 20),
            (-9, -2, 10),
            (-7, 0, 10),
            (-10, 0, 0),
            (-7, -3, 0),
        ] {
            let offset = ((y - bounds.top) * 4 + (x - bounds.left)) as usize * 4;
            assert_eq!(pixels.bgra[offset], expected);
            let id = scene.layer_at(x, y).map(|layer| layer.id);
            assert_eq!(
                id,
                match expected {
                    20 => Some(base.id),
                    10 => Some(list.id),
                    _ => None,
                }
            );
        }
        assert!(scene.layer_at(-6, -1).is_none());
        assert!(scene.layer_at(-8, 1).is_none());
        let mut closed = scene.clone();
        closed.popups.clear();
        assert_eq!(closed.bounds(), base.rect);
        assert_ne!(scene, closed);
        assert!(closed.layer_at(-7, 0).is_none());
    }

    #[test]
    fn impossible_or_disjoint_geometry_cannot_allocate_a_desktop() {
        assert!(layer(1, i32::MIN, 1, i32::MAX, 2).rect.size().is_err());
        assert!(layer(1, 0, 0, 1, 8193).rect.size().is_err());
        let bounds = layer(1, 0, 0, 3, 3).rect;
        let invalid = layer(2, -1, 0, 1, 1).rect;
        let mut pixels = frame(3, 3, 0);
        assert!(paste(&mut pixels, bounds, &frame(2, 1, 1), invalid).is_err());
        assert!(pixels.bgra.iter().all(|n| *n == 0));
    }
}
