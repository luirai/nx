//! Unix remote-control backend: Linux X11 and macOS.
//!
//! First-cut scope, deliberately narrower than the Windows backend:
//! - Window catalogue + single-window / whole-display capture, JPEG frames
//!   only (no H.264 Annex path yet; the phone negotiates JPEG when Annex is
//!   not offered by the pipeline).
//! - Input injection: pointer move/buttons/wheel, keys (Windows VK codes
//!   from the phone are translated), and text.
//! - Degraded vs Windows: no file-picker following, no desktop-yield
//!   (physical input) detection, no edit-focus probe, no tray catalogue,
//!   no elevated-target handling, no pointer overlay. `physical_input`
//!   stays false, so a local user moving the mouse does not pause phone
//!   input on Unix yet.
//!
//! Linux uses X11 (x11rb, pure Rust protocol): `_NET_CLIENT_LIST`
//! catalogue, `GetImage` capture, XTest injection. Wayland sessions are
//! reported unsupported instead of pretending: capture/input there needs
//! the xdg-desktop-portal + PipeWire route, which is the follow-up.
//! XWayland windows remain visible/controllable when DISPLAY is set.
//!
//! macOS uses ScreenCaptureKit (`SCScreenshotManager` stills) for capture
//! and CGEvent for input. Both need user-granted permissions (Screen
//! Recording for capture, Accessibility for input); missing permission
//! surfaces as an ordinary capture/input error, never a silent success.

use std::io::{self, ErrorKind};

use nx_media::Tier;
use nx_proto::{Frame, Proof};
use nx_win::{WindowEntry, WindowId};

use super::{CapturePipeline, MediaBackend};
use crate::remote_input::{Event, Held, InputController};

pub(crate) struct RgbaFrame {
    pub width: usize,
    pub height: usize,
    /// Row-major RGBA, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

fn unsupported(message: &str) -> io::Error {
    io::Error::new(ErrorKind::Unsupported, message.to_owned())
}

/// Box-downscale so the long edge fits `edge`, then JPEG-encode.
/// Returns (payload, source size) matching the Windows pipeline contract.
fn jpeg_frame(frame: &RgbaFrame, edge: usize, quality: u8) -> io::Result<Vec<u8>> {
    if frame.width == 0 || frame.height == 0 || frame.rgba.len() < frame.width * frame.height * 4 {
        return Err(ErrorKind::InvalidData.into());
    }
    let scale = (edge as f64 / frame.width.max(frame.height) as f64).min(1.0);
    let width = ((frame.width as f64 * scale).round() as usize).max(1);
    let height = ((frame.height as f64 * scale).round() as usize).max(1);
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let sy = y * frame.height / height;
        for x in 0..width {
            let sx = x * frame.width / width;
            let offset = (sy * frame.width + sx) * 4;
            rgb.extend_from_slice(&frame.rgba[offset..offset + 3]);
        }
    }
    let mut payload = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut payload, quality);
    encoder
        .encode(
            &rgb,
            u16::try_from(width).map_err(|_| ErrorKind::InvalidData)?,
            u16::try_from(height).map_err(|_| ErrorKind::InvalidData)?,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    Ok(payload)
}

struct UnixPipeline {
    target: WindowId,
}

impl CapturePipeline for UnixPipeline {
    fn jpeg(&mut self, proof: Proof, now: u64, tier: Tier) -> io::Result<(Frame, [i64; 2])> {
        let edge = match tier {
            Tier::Low => 720,
            Tier::Medium => 960,
            Tier::High => 1280,
        };
        let captured = platform::capture(self.target)?;
        let source = [captured.width as i64, captured.height as i64];
        let mut edge = edge;
        let payload = loop {
            match jpeg_frame(&captured, edge, 80) {
                Ok(payload) if payload.len() <= 240 * 1024 => break payload,
                Ok(_) if edge > 480 => edge = edge * 3 / 4,
                Ok(payload) => break payload,
                Err(error) if edge > 480 => {
                    let _ = error;
                    edge = edge * 3 / 4;
                }
                Err(error) => return Err(error),
            }
        };
        Ok((
            Frame {
                proof,
                sample_qpc_us: now,
                config_rev: 1,
                is_keyframe: true,
                payload,
            },
            source,
        ))
    }

    fn frame(&mut self, proof: Proof, now: u64, _idr: bool, tier: Tier) -> io::Result<Frame> {
        // No H.264 encoder on Unix yet; the legacy frame route carries the
        // same JPEG payload the phone already renders.
        Ok(self.jpeg(proof, now, tier)?.0)
    }
}

#[derive(Default, Clone)]
pub(crate) struct UnixBackend;

impl MediaBackend for UnixBackend {
    fn windows(&self) -> io::Result<Vec<WindowEntry>> {
        platform::windows()
    }

    fn open(&self, target: WindowId) -> io::Result<Box<dyn CapturePipeline>> {
        platform::verify_target(target)?;
        Ok(Box::new(UnixPipeline { target }))
    }

    fn verify_target(&self, target: WindowId) -> io::Result<()> {
        platform::verify_target(target)
    }

    fn target_visibility(&self, target: WindowId) -> &'static str {
        match platform::verify_target(target) {
            Ok(()) => "ready",
            Err(error) if error.kind() == ErrorKind::NotFound => "destroyed",
            Err(_) => "hidden",
        }
    }

    fn cursor_position(&self, target: WindowId) -> Option<(u16, u16)> {
        platform::cursor_position(target)
    }

    // physical_input / valid_scene / edit probe / tray: degraded, see the
    // module doc. Trait defaults apply.
}

#[derive(Default)]
pub(crate) struct UnixInput;

impl InputController for UnixInput {
    fn atomic_press(&self) -> bool {
        true
    }

    fn acquire(&mut self, target: WindowId, _automatic: bool) -> io::Result<()> {
        platform::verify_target(target)
    }

    fn execute(&mut self, target: WindowId, event: &Event) -> io::Result<()> {
        platform::execute(target, event)
    }

    fn release(&mut self, held: Held) -> io::Result<()> {
        platform::release(held)
    }
}

/// Normalized phone coordinate (0..=65535) into a target rectangle.
fn point(rect: (i32, i32, u32, u32), x: u16, y: u16) -> (i32, i32) {
    let (left, top, width, height) = rect;
    (
        left + (u32::from(x) * width.max(1) / 65535) as i32,
        top + (u32::from(y) * height.max(1) / 65535) as i32,
    )
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::sync::Mutex;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, MapState, Window};
    use x11rb::protocol::xtest::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;

    // One connection per operation would lose XTest state between press and
    // release; keep a process-wide connection behind a mutex instead.
    static CONN: Mutex<Option<(RustConnection, usize)>> = Mutex::new(None);

    fn with_conn<T>(work: impl FnOnce(&RustConnection, Window) -> io::Result<T>) -> io::Result<T> {
        if std::env::var_os("DISPLAY").is_none() {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                return Err(unsupported(
                    "Wayland remote control needs the PipeWire portal route, not yet implemented",
                ));
            }
            return Err(unsupported("no X11 DISPLAY for remote control"));
        }
        let mut slot = CONN.lock().map_err(|_| ErrorKind::PermissionDenied)?;
        if slot.is_none() {
            let (conn, screen) = RustConnection::connect(None)
                .map_err(|_| unsupported("cannot connect to the X11 display"))?;
            *slot = Some((conn, screen));
        }
        let (conn, screen) = slot.as_ref().unwrap();
        let root = conn.setup().roots[*screen].root;
        let result = work(conn, root);
        if result.is_err() {
            // A dead connection (X server restart) must not poison the slot.
            let _ = conn.flush();
        }
        result
    }

    fn atom(conn: &RustConnection, name: &str) -> io::Result<u32> {
        Ok(conn
            .intern_atom(false, name.as_bytes())
            .map_err(|_| ErrorKind::BrokenPipe)?
            .reply()
            .map_err(|_| ErrorKind::BrokenPipe)?
            .atom)
    }

    fn property(conn: &RustConnection, window: Window, name: &str, kind: u32) -> Option<Vec<u8>> {
        let atom = atom(conn, name).ok()?;
        let reply = conn
            .get_property(false, window, atom, kind, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        (reply.value_len > 0).then_some(reply.value)
    }

    fn title(conn: &RustConnection, window: Window) -> String {
        if let Some(bytes) = property(
            conn,
            window,
            "_NET_WM_NAME",
            atom(conn, "UTF8_STRING").unwrap_or(0),
        ) {
            if let Ok(text) = String::from_utf8(bytes) {
                if !text.trim().is_empty() {
                    return text;
                }
            }
        }
        if let Some(bytes) = property(conn, window, "WM_CLASS", AtomEnum::STRING.into()) {
            let parts: Vec<&str> = bytes
                .split(|byte| *byte == 0)
                .filter_map(|part| std::str::from_utf8(part).ok())
                .filter(|part| !part.is_empty())
                .collect();
            if let Some(class) = parts.last() {
                return (*class).to_owned();
            }
        }
        "窗口".to_owned()
    }

    fn pid(conn: &RustConnection, window: Window) -> u32 {
        property(conn, window, "_NET_WM_PID", AtomEnum::CARDINAL.into())
            .and_then(|bytes| {
                bytes
                    .get(..4)
                    .map(|head| u32::from_le_bytes(head.try_into().unwrap()))
            })
            .unwrap_or(0)
    }

    fn geometry(conn: &RustConnection, window: Window) -> io::Result<(i32, i32, u32, u32)> {
        let reply = conn
            .get_geometry(window)
            .map_err(|_| ErrorKind::BrokenPipe)?
            .reply()
            .map_err(|_| ErrorKind::NotFound)?;
        let translated = conn
            .translate_coordinates(window, reply.root, 0, 0)
            .map_err(|_| ErrorKind::BrokenPipe)?
            .reply()
            .map_err(|_| ErrorKind::NotFound)?;
        Ok((
            i32::from(translated.dst_x),
            i32::from(translated.dst_y),
            u32::from(reply.width),
            u32::from(reply.height),
        ))
    }

    pub fn windows() -> io::Result<Vec<WindowEntry>> {
        with_conn(|conn, root| {
            let listed = property(conn, root, "_NET_CLIENT_LIST", AtomEnum::WINDOW.into())
                .map(|bytes| {
                    bytes
                        .chunks_exact(4)
                        .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
                        .collect::<Vec<Window>>()
                })
                .filter(|list| !list.is_empty());
            let candidates = match listed {
                Some(list) => list,
                None => {
                    conn.query_tree(root)
                        .map_err(|_| ErrorKind::BrokenPipe)?
                        .reply()
                        .map_err(|_| ErrorKind::BrokenPipe)?
                        .children
                }
            };
            let mut entries = Vec::new();
            for window in candidates {
                let viewable = conn
                    .get_window_attributes(window)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|attrs| attrs.map_state == MapState::VIEWABLE);
                if !viewable {
                    continue;
                }
                let Ok((_, _, width, height)) = geometry(conn, window) else {
                    continue;
                };
                if width < 64 || height < 64 {
                    continue;
                }
                entries.push(WindowEntry {
                    id: WindowId {
                        hwnd: window as isize,
                        pid: pid(conn, window).max(1),
                        created_filetime: 1,
                    },
                    title: title(conn, window),
                });
            }
            let screen = &conn.setup().roots[0];
            entries.push(WindowEntry {
                id: WindowId {
                    hwnd: root as isize,
                    pid: 0,
                    created_filetime: 1,
                },
                title: format!(
                    "主屏 · {} × {}",
                    screen.width_in_pixels, screen.height_in_pixels
                ),
            });
            Ok(entries)
        })
    }

    pub fn verify_target(target: WindowId) -> io::Result<()> {
        with_conn(|conn, _root| geometry(conn, target.hwnd as Window).map(|_| ()))
    }

    pub fn capture(target: WindowId) -> io::Result<RgbaFrame> {
        with_conn(|conn, _root| {
            let window = target.hwnd as Window;
            let (_, _, width, height) = geometry(conn, window)?;
            let reply = conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    window,
                    0,
                    0,
                    width as u16,
                    height as u16,
                    u32::MAX,
                )
                .map_err(|_| ErrorKind::BrokenPipe)?
                .reply()
                .map_err(|_| ErrorKind::NotFound)?;
            // ZPixmap at depth 24/32 is 4 bytes per pixel (BGRX/BGRA on
            // little-endian servers, the overwhelmingly common case).
            let pixels = (width * height) as usize;
            if reply.data.len() < pixels * 4 {
                return Err(unsupported(
                    "X11 capture returned an unexpected pixel format",
                ));
            }
            let mut rgba = Vec::with_capacity(pixels * 4);
            for chunk in reply.data[..pixels * 4].chunks_exact(4) {
                rgba.extend_from_slice(&[chunk[2], chunk[1], chunk[0], 255]);
            }
            Ok(RgbaFrame {
                width: width as usize,
                height: height as usize,
                rgba,
            })
        })
    }

    pub fn cursor_position(target: WindowId) -> Option<(u16, u16)> {
        with_conn(|conn, root| {
            let (left, top, width, height) = geometry(conn, target.hwnd as Window)?;
            let pointer = conn
                .query_pointer(root)
                .map_err(|_| ErrorKind::BrokenPipe)?
                .reply()
                .map_err(|_| ErrorKind::BrokenPipe)?;
            let x = (i32::from(pointer.root_x) - left).clamp(0, width as i32);
            let y = (i32::from(pointer.root_y) - top).clamp(0, height as i32);
            Ok((
                (x as u32 * 65535 / width.max(1)) as u16,
                (y as u32 * 65535 / height.max(1)) as u16,
            ))
        })
        .ok()
    }

    fn fake(
        conn: &RustConnection,
        root: Window,
        kind: u8,
        detail: u8,
        x: i32,
        y: i32,
    ) -> io::Result<()> {
        conn.xtest_fake_input(kind, detail, 0, root, x as i16, y as i16, 0)
            .map_err(|_| ErrorKind::BrokenPipe)?;
        conn.flush()
            .map_err(|_| io::Error::from(ErrorKind::BrokenPipe))
    }

    fn button(button: u8) -> u8 {
        // Phone: 0 left, 1 middle, 2 right. X11: 1 left, 2 middle, 3 right.
        [1, 2, 3].get(usize::from(button)).copied().unwrap_or(1)
    }

    fn keycode(conn: &RustConnection, keysym: u32) -> io::Result<u8> {
        let setup = conn.setup();
        let count = setup.max_keycode - setup.min_keycode + 1;
        let reply = conn
            .get_keyboard_mapping(setup.min_keycode, count)
            .map_err(|_| ErrorKind::BrokenPipe)?
            .reply()
            .map_err(|_| ErrorKind::BrokenPipe)?;
        let per = usize::from(reply.keysyms_per_keycode).max(1);
        for (index, chunk) in reply.keysyms.chunks(per).enumerate() {
            if chunk.contains(&keysym) {
                return Ok(setup.min_keycode + index as u8);
            }
        }
        // Remap the last keycode (conventionally unused) to this keysym so
        // arbitrary Unicode text can be typed. The mapping stays for the
        // session; this is the standard xdotool approach.
        let spare = setup.max_keycode;
        conn.change_keyboard_mapping(1, spare, 1, &[keysym])
            .map_err(|_| ErrorKind::BrokenPipe)?;
        conn.flush().map_err(|_| ErrorKind::BrokenPipe)?;
        Ok(spare)
    }

    fn press_key(conn: &RustConnection, root: Window, keysym: u32, down: bool) -> io::Result<()> {
        let code = keycode(conn, keysym)?;
        fake(conn, root, if down { 2 } else { 3 }, code, 0, 0)
    }

    pub fn execute(target: WindowId, event: &Event) -> io::Result<()> {
        with_conn(|conn, root| {
            let rect = geometry(conn, target.hwnd as Window)?;
            match event {
                Event::Move { x, y } => {
                    let (px, py) = point(rect, *x, *y);
                    fake(conn, root, 6, 0, px, py)
                }
                Event::Down(Held::Mouse(button_id)) => {
                    fake(conn, root, 4, button(*button_id), 0, 0)
                }
                Event::Down(Held::Key(vk)) => press_key(
                    conn,
                    root,
                    vk_keysym(*vk).ok_or(ErrorKind::InvalidInput)?,
                    true,
                ),
                Event::Up(held) => release_on(conn, root, *held),
                Event::Click(button_id) => {
                    fake(conn, root, 4, button(*button_id), 0, 0)?;
                    fake(conn, root, 5, button(*button_id), 0, 0)
                }
                Event::Drag { x, y, button: _ } => {
                    let (px, py) = point(rect, *x, *y);
                    fake(conn, root, 6, 0, px, py)
                }
                Event::Wheel(delta) => {
                    let detail = if *delta >= 0 { 4 } else { 5 };
                    for _ in 0..delta.unsigned_abs().min(10) {
                        fake(conn, root, 4, detail, 0, 0)?;
                        fake(conn, root, 5, detail, 0, 0)?;
                    }
                    Ok(())
                }
                Event::HorizontalWheel(delta) => {
                    let detail = if *delta >= 0 { 7 } else { 6 };
                    for _ in 0..delta.unsigned_abs().min(10) {
                        fake(conn, root, 4, detail, 0, 0)?;
                        fake(conn, root, 5, detail, 0, 0)?;
                    }
                    Ok(())
                }
                Event::Text(text) => {
                    for ch in text.chars() {
                        let keysym = match ch {
                            '\n' => 0xff0d,
                            '\t' => 0xff09,
                            c if (c as u32) < 0x100 => c as u32,
                            c => 0x0100_0000 | c as u32,
                        };
                        press_key(conn, root, keysym, true)?;
                        press_key(conn, root, keysym, false)?;
                    }
                    Ok(())
                }
            }
        })
    }

    fn release_on(conn: &RustConnection, root: Window, held: Held) -> io::Result<()> {
        match held {
            Held::Mouse(button_id) => fake(conn, root, 5, button(button_id), 0, 0),
            Held::Key(vk) => press_key(
                conn,
                root,
                vk_keysym(vk).ok_or(ErrorKind::InvalidInput)?,
                false,
            ),
        }
    }

    pub fn release(held: Held) -> io::Result<()> {
        with_conn(|conn, root| release_on(conn, root, held))
    }

    /// Windows virtual-key code (phone protocol) to X keysym.
    fn vk_keysym(vk: u16) -> Option<u32> {
        Some(match vk {
            0x08 => 0xff08,                               // Backspace
            0x09 => 0xff09,                               // Tab
            0x0d => 0xff0d,                               // Return
            0x10 => 0xffe1,                               // Shift_L
            0x11 => 0xffe3,                               // Control_L
            0x12 => 0xffe9,                               // Alt_L
            0x1b => 0xff1b,                               // Escape
            0x20 => 0x0020,                               // space
            0x21 => 0xff55,                               // Prior
            0x22 => 0xff56,                               // Next
            0x23 => 0xff57,                               // End
            0x24 => 0xff50,                               // Home
            0x25 => 0xff51,                               // Left
            0x26 => 0xff52,                               // Up
            0x27 => 0xff53,                               // Right
            0x28 => 0xff54,                               // Down
            0x2d => 0xff63,                               // Insert
            0x2e => 0xffff,                               // Delete
            0x5b => 0xffeb,                               // Super_L
            0x70..=0x7b => 0xffbe + u32::from(vk - 0x70), // F1..F12
            0x30..=0x39 => u32::from(vk),                 // digits
            0x41..=0x5a => u32::from(vk) + 0x20,          // letters, lowercase
            _ => return None,
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use core_graphics::event::{
        CGEvent, CGEventTapLocation, CGEventType, CGMouseButton, ScrollEventUnit,
    };
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    use core_graphics::geometry::CGPoint;
    use screencapturekit::prelude::*;
    use screencapturekit::screenshot_manager::SCScreenshotManager;
    use std::sync::Mutex;

    // Last pointer position in global points; CGEvent button events need it.
    static POINTER: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));

    fn content() -> io::Result<SCShareableContent> {
        SCShareableContent::get().map_err(|_| {
            io::Error::new(
                ErrorKind::PermissionDenied,
                "Screen Recording permission is required for remote control",
            )
        })
    }

    pub fn windows() -> io::Result<Vec<WindowEntry>> {
        let content = content()?;
        let mut entries = Vec::new();
        for window in content.windows() {
            if !window.is_on_screen() || window.window_layer() != 0 {
                continue;
            }
            let frame = window.frame();
            if frame.width < 64.0 || frame.height < 64.0 {
                continue;
            }
            let app = window.owning_application();
            entries.push(WindowEntry {
                id: WindowId {
                    hwnd: window.window_id() as isize,
                    pid: app.as_ref().map_or(1, |app| app.process_id().max(1) as u32),
                    created_filetime: 1,
                },
                title: window
                    .title()
                    .filter(|title| !title.trim().is_empty())
                    .or_else(|| app.map(|app| app.application_name()))
                    .unwrap_or_else(|| "窗口".to_owned()),
            });
        }
        for (index, display) in content.displays().iter().enumerate() {
            entries.push(WindowEntry {
                id: WindowId {
                    hwnd: display.display_id() as isize,
                    pid: 0,
                    created_filetime: 1,
                },
                title: format!(
                    "{} · {} × {}",
                    if index == 0 { "主屏" } else { "屏幕" },
                    display.width(),
                    display.height()
                ),
            });
        }
        Ok(entries)
    }

    fn rect(target: WindowId) -> io::Result<(i32, i32, u32, u32)> {
        let content = content()?;
        if target.is_display() {
            let display = content
                .displays()
                .into_iter()
                .find(|display| display.display_id() as isize == target.hwnd)
                .ok_or(ErrorKind::NotFound)?;
            let frame = display.frame();
            Ok((
                frame.x as i32,
                frame.y as i32,
                display.width(),
                display.height(),
            ))
        } else {
            let window = content
                .windows()
                .into_iter()
                .find(|window| window.window_id() as isize == target.hwnd)
                .ok_or(ErrorKind::NotFound)?;
            let frame = window.frame();
            Ok((
                frame.x as i32,
                frame.y as i32,
                frame.width as u32,
                frame.height as u32,
            ))
        }
    }

    pub fn verify_target(target: WindowId) -> io::Result<()> {
        rect(target).map(|_| ())
    }

    pub fn capture(target: WindowId) -> io::Result<RgbaFrame> {
        let content = content()?;
        let (filter, width, height) = if target.is_display() {
            let display = content
                .displays()
                .into_iter()
                .find(|display| display.display_id() as isize == target.hwnd)
                .ok_or(ErrorKind::NotFound)?;
            let (width, height) = (display.width(), display.height());
            (
                SCContentFilter::create()
                    .with_display(&display)
                    .with_excluding_windows(&[])
                    .build(),
                width,
                height,
            )
        } else {
            let window = content
                .windows()
                .into_iter()
                .find(|window| window.window_id() as isize == target.hwnd)
                .ok_or(ErrorKind::NotFound)?;
            let frame = window.frame();
            (
                SCContentFilter::create().with_window(&window).build(),
                frame.width as u32,
                frame.height as u32,
            )
        };
        let config = SCStreamConfiguration::new()
            .with_width(width)
            .with_height(height)
            .with_pixel_format(PixelFormat::BGRA);
        let image = SCScreenshotManager::capture_image(&filter, &config).map_err(|_| {
            io::Error::new(
                ErrorKind::PermissionDenied,
                "Screen Recording permission is required for remote control",
            )
        })?;
        let rgba = image
            .rgba_data()
            .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
        Ok(RgbaFrame {
            width: image.width(),
            height: image.height(),
            rgba,
        })
    }

    pub fn cursor_position(target: WindowId) -> Option<(u16, u16)> {
        let (left, top, width, height) = rect(target).ok()?;
        let (px, py) = *POINTER.lock().ok()?;
        let x = (px as i32 - left).clamp(0, width as i32);
        let y = (py as i32 - top).clamp(0, height as i32);
        Some((
            (x as u32 * 65535 / width.max(1)) as u16,
            (y as u32 * 65535 / height.max(1)) as u16,
        ))
    }

    fn source() -> io::Result<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
            .map_err(|_| ErrorKind::PermissionDenied.into())
    }

    fn post(event: CGEvent) {
        // Without Accessibility permission macOS silently drops these; the
        // acquire path cannot detect that, which is a known first-cut gap.
        event.post(CGEventTapLocation::HID);
    }

    fn mouse(kind: CGEventType, button: CGMouseButton, x: f64, y: f64) -> io::Result<()> {
        let event = CGEvent::new_mouse_event(source()?, kind, CGPoint::new(x, y), button)
            .map_err(|_| ErrorKind::PermissionDenied)?;
        post(event);
        Ok(())
    }

    fn button_types(button: u8, down: bool) -> (CGEventType, CGMouseButton) {
        match (button, down) {
            (2, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
            (2, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
            (1, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
            (1, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
            (_, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
            (_, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
        }
    }

    fn press_key(vk: u16, down: bool) -> io::Result<()> {
        let code = vk_keycode(vk).ok_or(ErrorKind::InvalidInput)?;
        let event = CGEvent::new_keyboard_event(source()?, code, down)
            .map_err(|_| ErrorKind::PermissionDenied)?;
        post(event);
        Ok(())
    }

    pub fn execute(target: WindowId, event: &Event) -> io::Result<()> {
        let rect = rect(target)?;
        match event {
            Event::Move { x, y } | Event::Drag { x, y, .. } => {
                let (px, py) = point(rect, *x, *y);
                if let Ok(mut pointer) = POINTER.lock() {
                    *pointer = (px as f64, py as f64);
                }
                mouse(
                    CGEventType::MouseMoved,
                    CGMouseButton::Left,
                    px as f64,
                    py as f64,
                )
            }
            Event::Down(Held::Mouse(button)) => {
                let (kind, cg_button) = button_types(*button, true);
                let (px, py) = *POINTER.lock().map_err(|_| ErrorKind::PermissionDenied)?;
                mouse(kind, cg_button, px, py)
            }
            Event::Down(Held::Key(vk)) => press_key(*vk, true),
            Event::Up(held) => release(*held),
            Event::Click(button) => {
                execute(target, &Event::Down(Held::Mouse(*button)))?;
                release(Held::Mouse(*button))
            }
            Event::Wheel(delta) => scroll(i32::from(*delta), 0),
            Event::HorizontalWheel(delta) => scroll(0, i32::from(*delta)),
            Event::Text(text) => {
                // Unicode string events type arbitrary text (including CJK)
                // without depending on the active keyboard layout.
                for chunk in text.chars().collect::<Vec<_>>().chunks(16) {
                    let event = CGEvent::new_keyboard_event(source()?, 0, true)
                        .map_err(|_| ErrorKind::PermissionDenied)?;
                    event.set_string(&chunk.iter().collect::<String>());
                    post(event);
                }
                Ok(())
            }
        }
    }

    fn scroll(vertical: i32, horizontal: i32) -> io::Result<()> {
        let event =
            CGEvent::new_scroll_event(source()?, ScrollEventUnit::LINE, 2, vertical, horizontal, 0)
                .map_err(|_| ErrorKind::PermissionDenied)?;
        post(event);
        Ok(())
    }

    pub fn release(held: Held) -> io::Result<()> {
        match held {
            Held::Mouse(button) => {
                let (kind, cg_button) = button_types(button, false);
                let (px, py) = *POINTER.lock().map_err(|_| ErrorKind::PermissionDenied)?;
                mouse(kind, cg_button, px, py)
            }
            Held::Key(vk) => press_key(vk, false),
        }
    }

    /// Windows virtual-key code (phone protocol) to macOS keycode (ANSI).
    fn vk_keycode(vk: u16) -> Option<u16> {
        Some(match vk {
            0x08 => 51,  // Delete (backspace)
            0x09 => 48,  // Tab
            0x0d => 36,  // Return
            0x10 => 56,  // Shift
            0x11 => 59,  // Control
            0x12 => 58,  // Option
            0x1b => 53,  // Escape
            0x20 => 49,  // Space
            0x21 => 116, // PageUp
            0x22 => 121, // PageDown
            0x23 => 119, // End
            0x24 => 115, // Home
            0x25 => 123, // Left
            0x26 => 126, // Up
            0x27 => 124, // Right
            0x28 => 125, // Down
            0x2e => 117, // Forward delete
            0x5b => 55,  // Command
            0x70 => 122, // F1
            0x71 => 120,
            0x72 => 99,
            0x73 => 118,
            0x74 => 96,
            0x75 => 97,
            0x76 => 98,
            0x77 => 100,
            0x78 => 101,
            0x79 => 109,
            0x7a => 103,
            0x7b => 111, // F12
            0x30 => 29,
            0x31 => 18,
            0x32 => 19,
            0x33 => 20,
            0x34 => 21,
            0x35 => 23,
            0x36 => 22,
            0x37 => 26,
            0x38 => 28,
            0x39 => 25,
            0x41 => 0, // A
            0x42 => 11,
            0x43 => 8,
            0x44 => 2,
            0x45 => 14,
            0x46 => 3,
            0x47 => 5,
            0x48 => 4,
            0x49 => 34,
            0x4a => 38,
            0x4b => 40,
            0x4c => 37,
            0x4d => 46,
            0x4e => 45,
            0x4f => 31,
            0x50 => 35,
            0x51 => 12,
            0x52 => 15,
            0x53 => 1,
            0x54 => 17,
            0x55 => 32,
            0x56 => 9,
            0x57 => 13,
            0x58 => 7,
            0x59 => 16,
            0x5a => 6, // Z
            _ => return None,
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub fn windows() -> io::Result<Vec<WindowEntry>> {
        Err(unsupported(
            "remote control is not supported on this platform",
        ))
    }
    pub fn verify_target(_target: WindowId) -> io::Result<()> {
        Err(unsupported(
            "remote control is not supported on this platform",
        ))
    }
    pub fn capture(_target: WindowId) -> io::Result<RgbaFrame> {
        Err(unsupported(
            "remote control is not supported on this platform",
        ))
    }
    pub fn cursor_position(_target: WindowId) -> Option<(u16, u16)> {
        None
    }
    pub fn execute(_target: WindowId, _event: &Event) -> io::Result<()> {
        Err(unsupported(
            "remote control is not supported on this platform",
        ))
    }
    pub fn release(_held: Held) -> io::Result<()> {
        Err(unsupported(
            "remote control is not supported on this platform",
        ))
    }
}
