//! Application names and transparent icons for the authenticated mobile window list.
//! Lookup runs off the desktop/UI thread; no window capture or title inspection.

use super::{Desktop, JpegEncoder, Raw, WindowId};
use std::{
    collections::HashMap,
    ptr::null_mut,
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

const EDGE: usize = 24;
const MAX_EDGE: usize = 128;
// Render the actual artwork before resizing. The phone still receives at
// most 128px; asking USER32 for 128 directly may discard 256px icon detail.
const SOURCE_EDGE: usize = 256;
const BYTES: usize = EDGE * EDGE * 4;

#[repr(C)]
#[derive(Default)]
struct IconInfo {
    is_icon: i32,
    x: u32,
    y: u32,
    mask: isize,
    color: isize,
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    kind: i32,
    width: i32,
    height: i32,
    stride: i32,
    planes: u16,
    depth: u16,
    bits: usize,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SendMessageTimeoutW(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
    #[cfg_attr(target_pointer_width = "32", link_name = "GetClassLongW")]
    fn GetClassLongPtrW(hwnd: isize, index: i32) -> usize;
    fn DrawIconEx(
        dc: isize,
        x: i32,
        y: i32,
        icon: usize,
        w: i32,
        h: i32,
        step: u32,
        brush: isize,
        flags: u32,
    ) -> i32;
    fn GetIconInfo(icon: usize, info: *mut IconInfo) -> i32;
    fn PrivateExtractIconsW(
        path: *const u16,
        index: i32,
        width: i32,
        height: i32,
        icon: *mut usize,
        id: *mut u32,
        count: u32,
        flags: u32,
    ) -> u32;
    fn DestroyIcon(icon: usize) -> i32;
    fn LoadIconW(instance: isize, name: *const u16) -> usize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: isize) -> isize;
    fn DeleteDC(dc: isize) -> i32;
    fn CreateDIBSection(
        dc: isize,
        info: *const i32,
        usage: u32,
        bits: *mut *mut u8,
        section: isize,
        offset: u32,
    ) -> isize;
    fn SelectObject(dc: isize, object: isize) -> isize;
    fn GetObjectW(object: isize, size: i32, out: *mut BitmapInfo) -> i32;
    fn DeleteObject(object: isize) -> i32;
    fn GdiFlush() -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn CloseHandle(handle: Raw) -> i32;
    fn QueryFullProcessImageNameW(process: Raw, flags: u32, path: *mut u16, len: *mut u32) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn LoadLibraryExW(path: *const u16, file: Raw, flags: u32) -> Raw;
    fn FreeLibrary(module: Raw) -> i32;
    fn FindResourceW(module: Raw, name: *const u16, kind: *const u16) -> Raw;
    fn SizeofResource(module: Raw, resource: Raw) -> u32;
    fn LoadResource(module: Raw, resource: Raw) -> Raw;
    fn LockResource(data: Raw) -> Raw;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ExtractIconExW(
        path: *const u16,
        index: i32,
        large: *mut usize,
        small: *mut usize,
        count: u32,
    ) -> u32;
}

fn draw(handle: usize, edge: usize) -> Option<Vec<u8>> {
    if !(EDGE..=SOURCE_EDGE).contains(&edge) {
        return None;
    }
    let len = edge * edge * 4;
    let edge = edge as i32;
    let mut pixels = vec![0; len];
    let mut bits = null_mut();
    // BI_RGB, 32bpp, top-down. Render on black and white to recover alpha for
    // both masked legacy icons and true-colour icons without a background tile.
    let info = [40, edge, -2 * edge, 32 << 16 | 1, 0, 0, 0, 0, 0, 0];
    // SAFETY: a private DC owns one selected DIB for the two synchronous draws.
    // Its 2*len buffer is read only after a flush and before deselection.
    unsafe {
        let dc = CreateCompatibleDC(0);
        if dc == 0 {
            return None;
        }
        let bitmap = CreateDIBSection(dc, info.as_ptr(), 0, &mut bits, 0, 0);
        if bitmap == 0 {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        let mut visible = false;
        if old != 0 && !bits.is_null() {
            bits.write_bytes(0, len);
            bits.add(len).write_bytes(255, len);
            if DrawIconEx(dc, 0, 0, handle, edge, edge, 0, 0, 3) != 0
                && DrawIconEx(dc, 0, edge, handle, edge, edge, 0, 0, 3) != 0
                && GdiFlush() != 0
            {
                let (black, white) = std::slice::from_raw_parts(bits, 2 * len).split_at(len);
                pixels.copy_from_slice(black);
                for (pixel, other) in pixels.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
                    pixel[3] = 255 - other[0].saturating_sub(pixel[0]);
                    visible |= pixel[3] != 0;
                }
            }
        }
        if old != 0 {
            SelectObject(dc, old);
        }
        DeleteObject(bitmap);
        DeleteDC(dc);
        visible.then_some(pixels)
    }
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(path: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(path: *const u16, handle: u32, size: u32, out: Raw) -> i32;
    fn VerQueryValueW(data: *const u8, key: *const u16, out: *mut Raw, len: *mut u32) -> i32;
}

// VerQueryValueW returns byte counts for translations, UTF-16 units for text.
// Reborrow only the range inside our own copy of the file's version data.
fn version_value<'a>(data: &'a [u8], key: &str, unit: usize) -> Option<&'a [u8]> {
    let key: Vec<_> = key.encode_utf16().chain([0]).collect();
    let mut text = null_mut();
    let mut len = 0;
    // SAFETY: input is the unmodified version block, the key is NUL-terminated.
    if unsafe { VerQueryValueW(data.as_ptr(), key.as_ptr(), &mut text, &mut len) } == 0 {
        return None;
    }
    let start = (text as usize).checked_sub(data.as_ptr() as usize)?;
    data.get(start..)?.get(..(len as usize).checked_mul(unit)?)
}

fn short_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 40
        || value.contains(['\\', '/', ':'])
        || value.to_ascii_lowercase().ends_with(".exe")
        || value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(value.to_owned())
}

fn application_name(path: &[u16]) -> Option<String> {
    // SAFETY: only called with a terminated image path on a local fixed drive.
    // Version.dll reads resource data without launching the application.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    if !(1..=1_048_576).contains(&size) {
        return None;
    }
    let mut data = vec![0; size as usize];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let mut translations = Vec::new();
    if let Some(table) = version_value(&data, r"\VarFileInfo\Translation", 1) {
        for pair in table.chunks_exact(4).take(8) {
            translations.push((
                u16::from_le_bytes([pair[0], pair[1]]),
                u16::from_le_bytes([pair[2], pair[3]]),
            ));
        }
    }
    translations.extend([(0x0409, 1200), (0x0409, 1252), (0x0804, 1200)]);
    for field in ["FileDescription", "ProductName"] {
        for (language, page) in &translations {
            let key = format!(r"\StringFileInfo\{language:04x}{page:04x}\{field}");
            if let Some(bytes) = version_value(&data, &key, 2).filter(|s| s.len() <= 256) {
                let units: Vec<_> = bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                if let Ok(text) = String::from_utf16(&units) {
                    if let Some(name) = short_name(text.trim_end_matches('\0')) {
                        return Some(name);
                    }
                }
            }
        }
    }
    None
}

fn local_image(pid: u32) -> Option<Vec<u16>> {
    // SAFETY: only PROCESS_QUERY_LIMITED_INFORMATION. The private buffer has
    // room for a trailing NUL.
    unsafe {
        let process = OpenProcess(0x1000, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut path = vec![0u16; 32768];
        let mut n = path.len() as u32 - 1;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut n);
        CloseHandle(process);
        if ok == 0 || n < 4 || path[1..3] != [58, 92] {
            return None;
        }
        // Never query UNC shares or mapped drives for artwork.
        let root = [path[0], path[1], path[2], 0];
        if GetDriveTypeW(root.as_ptr()) != 3 {
            return None;
        }
        path.truncate(n as usize + 1);
        Some(path)
    }
}

// GetIconInfo allocates copies of its bitmaps, even for a borrowed HICON.
// Measure the actual artwork so that a 16px class icon isn't sent at 128px.
fn native_edge(icon: usize) -> usize {
    let mut info = IconInfo::default();
    let mut bitmap = BitmapInfo::default();
    // SAFETY: the structures match ICONINFO and BITMAP. Only the owned copies
    // are deleted, never the icon returned by a window or its class.
    unsafe {
        if GetIconInfo(icon, &mut info) != 0 {
            let size = std::mem::size_of::<BitmapInfo>() as i32;
            if info.color != 0 {
                GetObjectW(info.color, size, &mut bitmap);
                DeleteObject(info.color);
            }
            if info.mask != 0 {
                DeleteObject(info.mask);
            }
        }
    }
    bitmap.width.min(bitmap.height).clamp(0, SOURCE_EDGE as i32) as usize
}

struct Artwork {
    small: Vec<u8>,
    large: Option<(usize, Vec<u8>)>,
}

fn artwork(icon: usize) -> Option<Artwork> {
    let edge = native_edge(icon);
    if edge >= 32 {
        if let Some(mut pixels) = draw(icon, edge) {
            if edge > MAX_EDGE {
                pixels = downsample(&pixels, edge, MAX_EDGE);
            }
            let size = edge.min(MAX_EDGE);
            return Some(Artwork {
                small: downsample(&pixels, size, EDGE),
                large: Some((size, pixels)),
            });
        }
    }
    Some(Artwork {
        small: draw(icon, EDGE)?,
        large: None,
    })
}

// Integrate the exact overlap of source pixels with each output pixel. Keep
// premultiplied colour and alpha together, including at fractional scales
// such as 32 -> 24. Integer weights sum to edge² (at most 256²).
fn downsample(data: &[u8], edge: usize, target: usize) -> Vec<u8> {
    debug_assert!(target > 0 && target <= edge && edge <= SOURCE_EDGE);
    debug_assert_eq!(data.len(), edge * edge * 4);
    let weights = |i: usize| {
        let start = i * edge;
        let end = start + edge;
        (start / target..end.div_ceil(target)).map(move |src| {
            let width = end.min((src + 1) * target) - start.max(src * target);
            (src, width as u32)
        })
    };
    let area = (edge * edge) as u32;
    let mut output = vec![0; target * target * 4];
    for (index, pixel) in output.chunks_exact_mut(4).enumerate() {
        let mut sum = [0u32; 4];
        for (y, h) in weights(index / target) {
            for (x, w) in weights(index % target) {
                let offset = 4 * (y * edge + x);
                for c in 0..4 {
                    sum[c] += u32::from(data[offset + c]) * w * h;
                }
            }
        }
        pixel.copy_from_slice(&sum.map(|n| ((n + area / 2) / area) as u8));
    }
    output
}

fn resource_edge(header: &[u8; 24]) -> Option<usize> {
    let (width, height) = if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        (
            u32::from_be_bytes(header[16..20].try_into().ok()?),
            u32::from_be_bytes(header[20..24].try_into().ok()?),
        )
    } else if u32::from_le_bytes(header[..4].try_into().ok()?) >= 40 {
        // A DIB icon stores its colour bitmap and AND mask one above the other.
        (
            u32::from_le_bytes(header[4..8].try_into().ok()?),
            u32::from_le_bytes(header[8..12].try_into().ok()?) / 2,
        )
    } else {
        return None;
    };
    (width == height && (1..=SOURCE_EDGE as u32).contains(&width)).then_some(width as usize)
}

// PrivateExtractIconsW may return a 256px handle stretched from a 32px icon.
// Inspect the actual RT_ICON it chose, without running the application.
fn source_edge(path: &[u16], id: u32) -> Option<usize> {
    if !(1..=u16::MAX as u32).contains(&id) {
        return None;
    }
    // SAFETY: map a NUL-terminated local path strictly as data and resources
    // (LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE). The header
    // is read only inside the mapped resource and never outlives the module.
    unsafe {
        let module = LoadLibraryExW(path.as_ptr(), null_mut(), 0x22);
        if module.is_null() {
            return None;
        }
        let resource = FindResourceW(module, id as *const u16, 3 as *const u16);
        let mut edge = None;
        if !resource.is_null() && SizeofResource(module, resource) >= 24 {
            let data = LoadResource(module, resource);
            if !data.is_null() {
                if let Some(header) = LockResource(data).cast::<[u8; 24]>().as_ref() {
                    edge = resource_edge(header);
                }
            }
        }
        FreeLibrary(module);
        edge
    }
}

fn executable_icon(path: &[u16]) -> Option<Artwork> {
    // SAFETY: the local path is NUL-terminated. Every owned HICON is destroyed.
    unsafe {
        let mut icon = 0;
        let mut id = 0;
        let edge = SOURCE_EDGE as i32;
        if PrivateExtractIconsW(path.as_ptr(), 0, edge, edge, &mut icon, &mut id, 1, 0) == 1
            && icon != 0
        {
            let source = source_edge(path, id).unwrap_or(0);
            if source < SOURCE_EDGE {
                DestroyIcon(icon);
                icon = 0;
                if source >= 32 {
                    let size = source as i32;
                    PrivateExtractIconsW(path.as_ptr(), 0, size, size, &mut icon, null_mut(), 1, 0);
                }
            }
        }
        if icon == 0
            && (ExtractIconExW(path.as_ptr(), 0, &mut icon, null_mut(), 1) != 1 || icon == 0)
        {
            return None;
        }
        let image = artwork(icon);
        DestroyIcon(icon);
        image
    }
}

fn pixels(window: WindowId) -> Option<Artwork> {
    // SAFETY: WM_GETICON and class icons are borrowed HICONs. No pointers are
    // sent to the app. Limit hung windows to 4 ms per attempt on this worker.
    unsafe {
        // Prefer the window's icon (e.g. a PWA) before the class defaults.
        let generic = LoadIconW(0, 32512 as *const u16); // IDI_APPLICATION
        for (size, dpi) in [(1, 384), (1, 0), (0, 0), (2, 0)] {
            let mut icon = 0;
            if SendMessageTimeoutW(window.hwnd, 0x7f, size, dpi, 0x23, 4, &mut icon) != 0
                && icon != 0
                && icon != generic
            {
                if let Some(bitmap) = artwork(icon) {
                    return Some(bitmap);
                }
            }
        }
        for class in [-14, -34] {
            let icon = GetClassLongPtrW(window.hwnd, class);
            if icon != 0 && icon != generic {
                if let Some(bitmap) = artwork(icon) {
                    return Some(bitmap);
                }
            }
        }
    }
    None
}

#[derive(Clone, Default)]
pub struct WindowDetails {
    pub png: Option<Vec<u8>>,
    /// Largest first. Send at most one additional PNG per application.
    pub large: Vec<Vec<u8>>,
    pub app: Option<String>,
}

fn render(window: WindowId, encoder: &JpegEncoder) -> Option<WindowDetails> {
    if Desktop::identity(window.hwnd).ok()? != window {
        return None;
    }
    let path = local_image(window.pid);
    let mut image = pixels(window);
    if image
        .as_ref()
        .and_then(|w| w.large.as_ref())
        .is_none_or(|(edge, _)| *edge < MAX_EDGE)
    {
        if let Some(exe) = path.as_deref().and_then(executable_icon) {
            if let Some(w) = &mut image {
                // A PWA or document may override the executable's default icon.
                // Compare the small renders before borrowing a larger resource.
                let delta: usize = w
                    .small
                    .iter()
                    .zip(&exe.small)
                    .map(|(a, b)| usize::from(a.abs_diff(*b)))
                    .sum();
                if delta <= BYTES * 32
                    && exe.large.as_ref().map(|p| p.0) > w.large.as_ref().map(|p| p.0)
                {
                    w.large = exe.large;
                }
            } else {
                image = Some(exe);
            }
        }
    }
    let png = image.as_mut().and_then(|w| encode(encoder, &mut w.small));
    let large = image
        .and_then(|w| w.large)
        .map(|(edge, data)| variants(encoder, edge, data))
        .unwrap_or_default();
    let app = path.as_deref().and_then(application_name);
    if Desktop::identity(window.hwnd).ok()? != window {
        return None;
    }
    Some(WindowDetails { png, large, app })
}

// Keep intermediate sizes for detailed icons. On a busy relay catalogue the
// budget often accommodates 96px but not 128px, or 48px but not 64px.
fn variants(encoder: &JpegEncoder, mut edge: usize, mut data: Vec<u8>) -> Vec<Vec<u8>> {
    let mut result = Vec::new();
    let mut add = |data: &mut [u8], edge: usize| {
        let original = encoder.large_icon_png(data, edge).ok();
        let mut bytes = original.as_ref().map_or(usize::MAX, Vec::len);
        result.extend(original);
        // A compact version keeps strokes intact under a tight list budget.
        // Round the premultiplied channels together, never coarsen geometry.
        if bytes > edge * 32 {
            let mut compact = data.to_vec();
            for channel in &mut compact {
                *channel = ((u16::from(*channel) + 8) / 17 * 17) as u8;
            }
            if let Ok(png) = encoder.large_icon_png(&mut compact, edge) {
                if png.len() < bytes {
                    bytes = png.len();
                    result.push(png);
                }
            }
        }
        bytes
    };
    while edge >= 32 {
        let bytes = add(&mut data, edge);
        if matches!(edge, 128 | 64) && bytes > edge * 16 {
            let middle = edge * 3 / 4;
            add(&mut downsample(&data, edge, middle), middle);
        }
        if edge < 64 {
            break;
        }
        data = downsample(&data, edge, edge / 2);
        edge /= 2;
    }
    result
}

// Twelve 1,400-byte pictures leave over 10 KiB of the control message for
// labels and status. Keep full detail for normal icons. Only noisy artwork
// needs reduced colour precision or small block averages in the 24px image.
fn encode(encoder: &JpegEncoder, data: &mut [u8]) -> Option<Vec<u8>> {
    for block in [1, 2, 3] {
        if let Ok(png) = encoder.icon_png(data) {
            if png.len() <= 1400 {
                return Some(png);
            }
        }
        let edge = EDGE;
        for y in (0..edge).step_by(block) {
            for x in (0..edge).step_by(block) {
                let mut mean = [0; 4];
                for dy in 0..block {
                    for dx in 0..block {
                        let start = 4 * ((y + dy) * edge + x + dx);
                        for c in 0..4 {
                            mean[c] += data[start + c] as usize;
                        }
                    }
                }
                let reduced = mean.map(|v| {
                    let high = (v / (block * block)) as u8 & 0xf8;
                    high | (high >> 5)
                });
                for dy in 0..block {
                    for dx in 0..block {
                        let start = 4 * ((y + dy) * edge + x + dx);
                        data[start..start + 4].copy_from_slice(&reduced);
                    }
                }
            }
        }
    }
    encoder.icon_png(data).ok()
}

type Request = (Vec<(usize, WindowId)>, mpsc::Sender<(usize, WindowDetails)>);

fn worker(requests: mpsc::Receiver<Request>) {
    let Ok(encoder) = JpegEncoder::new() else {
        return;
    };
    let mut cache = HashMap::new();
    for (windows, out) in requests {
        let now = Instant::now();
        cache.retain(|id, (until, _)| *until > now && windows.iter().any(|(_, w)| w == id));
        for (index, window) in windows {
            let (_, details) = cache.entry(window).or_insert_with(|| {
                let info = render(window, &encoder).unwrap_or_default();
                let lifetime = if info.png.is_some() { 30 } else { 2 };
                (now + Duration::from_secs(lifetime), info)
            });
            // If this list has already timed out, finish warming the cache.
            let _ = out.send((index, details.clone()));
        }
    }
}

/// List metadata always takes priority over artwork. Do not queue a backlog
/// while slow windows or shell resources are being resolved.
pub fn window_details(windows: Vec<WindowId>) -> Vec<WindowDetails> {
    static JOBS: OnceLock<Vec<mpsc::SyncSender<Request>>> = OnceLock::new();
    let mut result = vec![WindowDetails::default(); windows.len()];
    if windows.is_empty() {
        return result;
    }
    // A slow application must not hold up the whole catalogue. Route each
    // HWND to the same bounded worker across list reordering, sharing a single
    // time budget for all windows and keeping cache entries unique.
    let jobs = JOBS.get_or_init(|| {
        (0..3)
            .filter_map(|_| {
                let (tx, rx) = mpsc::sync_channel(1);
                std::thread::Builder::new()
                    .name("nx-window-icons".into())
                    .spawn(move || worker(rx))
                    .ok()?;
                Some(tx)
            })
            .collect()
    });
    if jobs.is_empty() {
        return result;
    }
    let mut batches = vec![Vec::new(); jobs.len()];
    for (index, window) in windows.into_iter().enumerate() {
        batches[window.hwnd as usize % jobs.len()].push((index, window));
    }
    let (send, recv) = mpsc::channel();
    for (sender, batch) in jobs.iter().zip(batches) {
        let _ = sender.try_send((batch, send.clone()));
    }
    drop(send);
    let end = Instant::now() + Duration::from_millis(48);
    while let Ok((index, details)) =
        recv.recv_timeout(end.saturating_duration_since(Instant::now()))
    {
        result[index] = details;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_bounded_png_and_invalid_window() {
        // SAFETY: IDI_INFORMATION is a shared built-in system icon.
        let icon = unsafe { LoadIconW(0, 32516 as *const u16) };
        let mut data = draw(icon, EDGE).unwrap();
        assert!(data.chunks_exact(4).any(|px| px[3] == 0));
        assert!(data.chunks_exact(4).any(|px| px[3] > 128));
        let png = JpegEncoder::new().unwrap().icon_png(&mut data).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[16..24], &[0, 0, 0, 24, 0, 0, 0, 24]);
        assert_eq!(png[25], 6); // RGBA
        assert!(png.len() <= 2400);
        let result = window_details(vec![WindowId {
            hwnd: 0,
            pid: 1,
            created_filetime: 1,
        }]);
        assert!(result[0].png.is_none() && result[0].app.is_none());
    }

    #[test]
    fn measured_resources_bound_requested_icon_size() {
        let mut dib = [0; 24];
        dib[0] = 40;
        dib[4] = 32;
        dib[8] = 64;
        assert_eq!(resource_edge(&dib), Some(32));
        let mut png = [0; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[18] = 1;
        png[22] = 1;
        assert_eq!(resource_edge(&png), Some(256));
        png[23] = 1;
        assert_eq!(resource_edge(&png), None);
        assert_eq!(resource_edge(&[0; 24]), None);
    }

    #[test]
    fn icon_resizing_keeps_translucent_edges_and_fractional_coverage() {
        let mut source = vec![0; SOURCE_EDGE * SOURCE_EDGE * 4];
        for px in source.chunks_exact_mut(8) {
            px[..4].copy_from_slice(&[255, 120, 48, 255]);
        }
        let reduced = downsample(&source, SOURCE_EDGE, MAX_EDGE);
        assert_eq!(reduced.len(), MAX_EDGE * MAX_EDGE * 4);
        assert!(reduced.chunks_exact(4).all(|px| px == [128, 60, 24, 128]));

        // The last source pixel covers four ninths of the bottom-right
        // destination pixel. It must not be dropped by integer division.
        let mut odd = [0; 3 * 3 * 4];
        odd[32..].copy_from_slice(&[0, 0, 255, 255]);
        let reduced = downsample(&odd, 3, 2);
        assert_eq!(&reduced[..12], &[0; 12]);
        assert_eq!(&reduced[12..], &[0, 0, 113, 113]);
    }

    #[test]
    fn large_icons_preserve_alpha_and_offer_bounded_sizes() {
        let mut data = vec![0; MAX_EDGE * MAX_EDGE * 4];
        for pixel in data.chunks_exact_mut(8) {
            pixel[..4].copy_from_slice(&[120, 80, 50, 255]);
        }
        let images = variants(&JpegEncoder::new().unwrap(), MAX_EDGE, data);
        assert_eq!(images.len(), 3);
        for (png, edge) in images.iter().zip([128, 64, 32]) {
            assert_eq!(&png[16..24], &[0, 0, 0, edge, 0, 0, 0, edge]);
            assert_eq!(png[25], 6);
            assert!(png.len() <= 12 * 1024);
        }
    }

    #[test]
    fn app_name_has_no_paths_or_control_characters() {
        for text in [
            "",
            r"C:\Program Files\Demo.exe",
            r"\\server\folder",
            "bin/demo",
            "Demo.EXE",
            "bad\nvalue",
            "a\u{202e}b",
            &"x".repeat(41),
        ] {
            assert!(short_name(text).is_none());
        }
        assert_eq!(short_name("  示例 App  ").as_deref(), Some("示例 App"));
    }

    #[test]
    fn detailed_icons_fit_the_twelve_window_budget() {
        let mut pixels = [0; BYTES];
        let mut seed = 51u32;
        for channel in &mut pixels {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *channel = (seed >> 24) as u8;
        }
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        let png = encode(&JpegEncoder::new().unwrap(), &mut pixels).unwrap();
        assert!(png.len() <= 1400);
        assert_eq!(&png[16..24], &[0, 0, 0, 24, 0, 0, 0, 24]);
    }

    #[test]
    #[ignore = "local diagnostic: read only visible app metadata; no titles, paths or names logged"]
    fn visible_app_icon_coverage() {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn EnumWindows(
                callback: unsafe extern "system" fn(isize, isize) -> i32,
                data: isize,
            ) -> i32;
            fn IsWindowVisible(hwnd: isize) -> i32;
            fn GetShellWindow() -> isize;
            fn GetDesktopWindow() -> isize;
            fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
        }
        unsafe extern "system" fn visit(hwnd: isize, data: isize) -> i32 {
            // SAFETY: data is the caller's exclusive vector during EnumWindows.
            unsafe {
                if hwnd != GetShellWindow()
                    && hwnd != GetDesktopWindow()
                    && IsWindowVisible(hwnd) != 0
                    && GetWindowLongW(hwnd, -20) & 0x80 == 0
                {
                    if let Ok(id) = Desktop::identity(hwnd) {
                        (*(data as *mut Vec<WindowId>)).push(id);
                    }
                }
            }
            1
        }
        let mut windows = Vec::<WindowId>::new();
        // SAFETY: EnumWindows invokes visit synchronously and does not retain the vector.
        unsafe { EnumWindows(visit, &mut windows as *mut _ as isize) };
        windows.truncate(12);
        for _ in 0..2 {
            let now = Instant::now();
            let result = window_details(windows.clone());
            let sizes = result
                .iter()
                .filter_map(|row| row.png.as_ref().map(Vec::len))
                .collect::<Vec<_>>();
            println!(
                "application names {}, icons {}/{}, bytes {}, elapsed {:?}",
                result.iter().filter(|row| row.app.is_some()).count(),
                sizes.len(),
                windows.len(),
                sizes.iter().sum::<usize>(),
                now.elapsed()
            );
            println!(
                "large icon (edge, bytes) {:?}",
                result
                    .iter()
                    .map(|r| r.large.iter().map(|p| (p[19], p.len())).collect::<Vec<_>>())
                    .collect::<Vec<_>>()
            );
            assert!(sizes.iter().all(|len| *len <= 2400));
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}
