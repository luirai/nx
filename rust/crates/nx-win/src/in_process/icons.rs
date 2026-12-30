//! Application names and transparent icons for the authenticated mobile window list.
//! Lookup runs off the desktop/UI thread. Hidden-window labels stay local to tray lookup.

use super::{guid, Apartment, Com, Desktop, Guid, Hr, JpegEncoder, Raw, Size, WindowId};
use std::{
    collections::HashMap,
    ptr::null_mut,
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

const EDGE: usize = 24;
const MAX_EDGE: usize = 128;
// List and tray budgets remain independent of the native artwork.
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

#[repr(C)]
struct StockIcon {
    size: u32,
    icon: usize,
    image_index: i32,
    icon_index: i32,
    path: [u16; 260],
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
    fn GetDIBits(
        dc: isize,
        bitmap: isize,
        start: u32,
        lines: u32,
        data: Raw,
        info: *mut i32,
        usage: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn CloseHandle(handle: Raw) -> i32;
    fn QueryFullProcessImageNameW(process: Raw, flags: u32, path: *mut u16, len: *mut u32) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetApplicationUserModelId(process: Raw, len: *mut u32, app_id: *mut u16) -> i32;
    fn LoadLibraryExW(path: *const u16, file: Raw, flags: u32) -> Raw;
    fn FreeLibrary(module: Raw) -> i32;
    fn FindResourceW(module: Raw, name: *const u16, kind: *const u16) -> Raw;
    fn SizeofResource(module: Raw, resource: Raw) -> u32;
    fn LoadResource(module: Raw, resource: Raw) -> Raw;
    fn LockResource(data: Raw) -> Raw;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFileInfoW(
        path: *const u16,
        attributes: u32,
        info: *mut ShellInfo,
        size: u32,
        flags: u32,
    ) -> usize;
    fn SHGetImageList(size: i32, iid: *const Guid, out: *mut Raw) -> Hr;
    fn SHCreateItemFromParsingName(
        name: *const u16,
        context: Raw,
        iid: *const Guid,
        out: *mut Raw,
    ) -> Hr;
    fn SHGetPropertyStoreForWindow(hwnd: isize, iid: *const Guid, out: *mut Raw) -> Hr;
    fn ExtractIconExW(
        path: *const u16,
        index: i32,
        large: *mut usize,
        small: *mut usize,
        count: u32,
    ) -> u32;
    fn SHGetStockIconInfo(index: u32, flags: u32, info: *mut StockIcon) -> Hr;
}

#[link(name = "propsys")]
unsafe extern "system" {
    fn PropVariantToString(value: *const Variant, dest: *mut u16, length: u32) -> Hr;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(value: Raw);
    fn PropVariantClear(value: *mut Variant) -> Hr;
}
#[repr(C)]
struct PropertyKey(Guid, u32);

// PROPVARIANT header and its largest payload, the two-pointer record.
#[repr(C, align(8))]
#[derive(Default)]
struct Variant {
    kind: u16,
    reserved: [u16; 3],
    data: [usize; 2],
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
        || value
            .replace(['®', '™'], "")
            .eq_ignore_ascii_case("Microsoft Windows Operating System")
        || value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(value.to_owned())
}

fn application_name(path: &[u16]) -> Option<String> {
    application_names(path)?.into_iter().next()
}

fn application_names(path: &[u16]) -> Option<Vec<String>> {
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
    let mut names = Vec::new();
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
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
            }
        }
    }
    Some(names)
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

#[derive(Clone)]
struct Artwork {
    small: Vec<u8>,
    large: Option<(usize, Vec<u8>)>,
}

impl Artwork {
    fn raster(size: usize, pixels: Vec<u8>) -> Self {
        Self {
            small: downsample(&pixels, size, EDGE),
            large: Some((size, pixels)),
        }
    }
    fn edge(&self) -> usize {
        self.large.as_ref().map_or(EDGE, |x| x.0)
    }
}

// Compare small renders before borrowing a higher resolution source. A
// document or installed web app can override its executable's default icon.
fn same_icon(a: &[u8], b: &[u8]) -> bool {
    if a.len() != BYTES || b.len() != BYTES {
        return false;
    }
    // Soft mask IoU keeps antialiased edges proportional to their coverage.
    // Transparent padding must give no credit to a mismatched silhouette.
    let (mut overlap, mut union, mut colour_error) = (0u32, 0u32, 0u32);
    for (left, right) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let (x, y) = (u32::from(left[3]), u32::from(right[3]));
        let shared = x.min(y);
        union += x.max(y);
        if shared == 0 {
            continue;
        }
        overlap += shared;
        // BGRA is premultiplied. Weight the largest straight-channel
        // difference by shared alpha without dividing by a tiny opacity.
        let delta = (0..3)
            .map(|c| (u32::from(left[c]) * y).abs_diff(u32::from(right[c]) * x))
            .max()
            .unwrap_or(0);
        colour_error += delta * 255 / x.max(y);
    }
    overlap > 0 && overlap * 100 >= union * 70 && colour_error <= overlap * 40
}

fn artwork(icon: usize) -> Option<Artwork> {
    let edge = native_edge(icon);
    if edge >= 32 {
        if let Some(pixels) = draw(icon, edge) {
            return Some(Artwork::raster(edge, pixels));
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
    debug_assert!(target > 0 && edge > 0 && edge <= SOURCE_EDGE * 2);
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
    let (width, height) = if header.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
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

#[repr(C)]
struct ShellInfo {
    icon: usize,
    index: i32,
    attrs: u32,
    display: [u16; 260],
    kind: [u16; 80],
}

fn usable_extent(pixels: &[u8], edge: usize) -> bool {
    let (mut left, mut top, mut right, mut bottom) = (edge, edge, 0, 0);
    let (mut weight, mut sx, mut sy) = (0u64, 0u64, 0u64);
    for (i, p) in pixels
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, p)| p[3] >= 24)
    {
        let (x, y) = (i % edge, i / edge);
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
        weight += p[3] as u64;
        sx += (x * p[3] as usize) as u64;
        sy += (y * p[3] as usize) as u64;
    }
    if weight == 0 {
        return false;
    }
    let centered =
        |sum: u64| (10 * sum).abs_diff(5 * edge as u64 * weight) <= 2 * edge as u64 * weight;
    (right - left).max(bottom - top) * 100 >= edge * 45 || centered(sx) && centered(sy)
}

fn jumbo(path: &[u16]) -> Option<Artwork> {
    // SAFETY: the path is a local, NUL-terminated EXE. IImageList::GetIcon
    // (slot 10) returns a private HICON, unlike WM_GETICON.
    unsafe {
        let mut info: ShellInfo = std::mem::zeroed();
        if SHGetFileInfoW(
            path.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<ShellInfo>() as u32,
            0x4000,
        ) == 0
        {
            return None;
        }
        let mut out = null_mut();
        if SHGetImageList(4, &guid(0x46eb592e582e40179fdfE8998DAA0950), &mut out) < 0 {
            return None;
        }
        let list = Com::take(out).ok()?;
        let mut icon = 0;
        if com!(list.raw(), 10, (i32, u32, *mut usize) -> Hr, info.index, 1, &mut icon) < 0
            || icon == 0
        {
            return None;
        }
        let image = artwork(icon);
        DestroyIcon(icon);
        image.filter(|a| {
            a.large
                .as_ref()
                .is_some_and(|(edge, p)| usable_extent(p, *edge))
        })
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

// Resolve only a packaged app ID, never a file name, URI or network path
// supplied by a window. The AppUserModelID stays on this machine.
fn app_item(id: &[u16]) -> Option<Vec<u16>> {
    let n = id.iter().position(|v| *v == 0)?;
    let id = String::from_utf16(&id[..n]).ok()?;
    let (family, app) = id.split_once('!')?;
    let (name, publisher) = family.rsplit_once('_')?;
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    };
    if !valid(name)
        || !name.bytes().any(|c| c.is_ascii_alphanumeric())
        || !app.bytes().any(|c| c.is_ascii_alphanumeric())
        || publisher.len() != 13
        || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
        || !valid(app)
    {
        return None;
    }
    Some(
        format!(r"shell:AppsFolder\{id}")
            .encode_utf16()
            .chain([0])
            .collect(),
    )
}

// A full-trust packaged executable may have no process AUMID. Match
// the installation directory against the registered package family, not
// a dotted PE stem or a guessed application entry point.
fn package_family(file: &str) -> Option<String> {
    let path = file.to_ascii_lowercase();
    let (root, tail) = path.split_once(r"\windowsapps\")?;
    if root.as_bytes().get(1) != Some(&b':')
        || tail.split('\\').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    let full = tail.split_once('\\')?.0;
    let mut fields = full.split('_');
    let (name, version, architecture, _resource, publisher) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if fields.next().is_some()
        || architecture.is_empty()
        || version.split('.').count() != 4
        || !version.split('.').all(|v| v.parse::<u16>().is_ok())
    {
        return None;
    }
    let family = format!("{name}_{publisher}");
    app_item(
        &format!("{family}!App")
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>(),
    )?;
    Some(family)
}

fn registered_package(file: &str, entries: &[(String, String)]) -> Option<(String, Vec<u16>)> {
    let family = package_family(file)?;
    let mut found = None;
    for (label, id) in entries {
        if !id
            .split_once('!')
            .is_some_and(|(f, _)| f.eq_ignore_ascii_case(&family))
        {
            continue;
        }
        let item = app_item(&id.encode_utf16().chain([0]).collect::<Vec<_>>())?;
        if found.as_ref().is_some_and(|(_, old)| old != &item) {
            return None;
        }
        found = Some((label.clone(), item));
    }
    found
}

fn package_registration(path: &[u16]) -> Option<(String, Vec<u16>)> {
    let file = wide_text(path)?;
    package_family(&file)?;
    registered_package(&file, &registered_apps(Duration::from_millis(80), false))
}

fn process_item(window: WindowId) -> Option<Vec<u16>> {
    process_app_id(window.pid)
        .and_then(|id| app_item(&id))
        .or_else(|| package_registration(&local_image(window.pid)?).map(|(_, item)| item))
}

fn process_app_id(pid: u32) -> Option<Vec<u16>> {
    let mut id = [0u16; 160];
    let mut n = id.len() as u32;
    // SAFETY: the process is queried with limited information access only.
    unsafe {
        let p = OpenProcess(0x1000, 0, pid);
        if !p.is_null() {
            let status = GetApplicationUserModelId(p, &mut n, id.as_mut_ptr());
            CloseHandle(p);
            if status == 0 {
                return id.get(..n as usize).map(<[u16]>::to_vec);
            }
        }
    }
    None
}

fn window_item(window: WindowId) -> Option<Vec<u16>> {
    let mut id = [0u16; 160];
    // A shared host can publish a different app ID on each HWND.
    let mut raw = null_mut();
    let key = PropertyKey(guid(0x9f4c28559f794b39a8d0e1d42de1d5f3), 5);
    let iid = guid(0x886d8eeb8cf244468d02cdba1dbdcf99);
    let mut value = Variant::default();
    // SAFETY: IPropertyStore slot 5 is GetValue. Release the returned
    // PROPVARIANT even for an empty or unsupported property.
    unsafe {
        if SHGetPropertyStoreForWindow(window.hwnd, &iid, &mut raw) < 0 {
            return None;
        }
        let store = Com::take(raw).ok()?;
        let ok = com!(store.raw(), 5, (*const PropertyKey, *mut Variant) -> Hr, &key, &mut value)
            >= 0
            && value.kind == 31
            && PropVariantToString(&value, id.as_mut_ptr(), id.len() as u32) >= 0;
        PropVariantClear(&mut value);
        ok.then(|| app_item(&id)).flatten()
    }
}

// Shell DIBs may have straight alpha. The PNG encoder and downsampler
// require premultiplied BGRA. Ignore fully transparent colour padding.
fn normalize_icon(px: &mut [u8]) -> bool {
    let straight = px
        .chunks_exact(4)
        .any(|p| p[3] > 0 && p[..3].iter().any(|c| *c > p[3]));
    let mut visible = false;
    for p in px.chunks_exact_mut(4) {
        let a = p[3];
        visible |= a >= 32;
        if a == 0 {
            p.fill(0)
        } else if straight && a < 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * u16::from(a) + 127) / 255) as u8
            }
        }
    }
    visible
}

fn shell_bitmap(bitmap: isize) -> Option<Artwork> {
    let mut info = BitmapInfo::default();
    // SAFETY: the Shell owns no selection of this returned HBITMAP. We
    // copy a bounded top-down 32-bit BI_RGB image and delete our private DC.
    unsafe {
        if GetObjectW(bitmap, std::mem::size_of::<BitmapInfo>() as i32, &mut info) == 0
            || info.width != info.height
            || !(32..=512).contains(&info.width)
        {
            return None;
        }
        let edge = info.width as usize;
        let mut pixels = vec![0u8; edge * edge * 4];
        let mut header = [
            40,
            info.width,
            -info.height,
            32 << 16 | 1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let dc = CreateCompatibleDC(0);
        if dc == 0 {
            return None;
        }
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            edge as u32,
            pixels.as_mut_ptr().cast(),
            header.as_mut_ptr(),
            0,
        );
        DeleteDC(dc);
        if rows != info.height || !normalize_icon(&mut pixels) {
            return None;
        }
        if !usable_extent(&pixels, edge) {
            return None;
        }
        Some(if edge > SOURCE_EDGE {
            Artwork::raster(SOURCE_EDGE, downsample(&pixels, edge, SOURCE_EDGE))
        } else {
            Artwork::raster(edge, pixels)
        })
    }
}

fn shell_name(name: &[u16]) -> Option<String> {
    let iid = guid(0x43826d1ee71842ee_bc5553e1c1e261fe);
    let mut out = null_mut();
    // IShellItem::GetDisplayName with SIGDN_NORMALDISPLAY.
    unsafe {
        if SHCreateItemFromParsingName(name.as_ptr(), null_mut(), &iid, &mut out) < 0 {
            return None;
        }
        shell_display_name(&Com::take(out).ok()?)
    }
}

fn shell_display_name(item: &Com) -> Option<String> {
    let mut text = null_mut::<u16>();
    // IShellItem::GetDisplayName with SIGDN_NORMALDISPLAY.
    unsafe {
        let hr = com!(item.raw(), 5, (u32, *mut *mut u16) -> Hr, 0, &mut text);
        if text.is_null() {
            return None;
        }
        let name = (hr >= 0)
            .then(|| (0..=160).find(|&i| *text.add(i) == 0))
            .flatten()
            .and_then(|n| String::from_utf16(std::slice::from_raw_parts(text, n)).ok())
            .and_then(|value| short_name(&value))
            .filter(|value| !value.contains('!'));
        CoTaskMemFree(text.cast());
        name
    }
}

fn package_icon(name: &[u16]) -> Option<Artwork> {
    let iid = guid(0xbcc18b79ba16442f80c48a59c30c463b);
    let mut out = null_mut();
    // SAFETY: IShellItemImageFactory::GetImage is slot 3. Request only the
    // installed app icon (SIIGBF_ICONONLY), never a content thumbnail.
    unsafe {
        if SHCreateItemFromParsingName(name.as_ptr(), null_mut(), &iid, &mut out) < 0 {
            return None;
        }
        shell_item_icon(&Com::take(out).ok()?)
    }
}

fn shell_item_icon(factory: &Com) -> Option<Artwork> {
    let size = Size {
        width: SOURCE_EDGE as i32,
        height: SOURCE_EDGE as i32,
    };
    unsafe {
        let mut bitmap = 0;
        if com!(factory.raw(), 3, (Size, i32, *mut isize) -> Hr, size, 5, &mut bitmap) < 0
            || bitmap == 0
        {
            return None;
        }
        let image = shell_bitmap(bitmap);
        DeleteObject(bitmap);
        image
    }
}

/// Resolve installed app metadata without interpreting a handler as a file or URL.
pub fn notification_app_name(handler: &str) -> Option<String> {
    let installed = notification_item(handler)?;
    let _apartment = Apartment::open().ok()?;
    shell_name(&installed)
}

fn is_nx_identity(value: &str) -> bool {
    let value = value.to_lowercase();
    value.contains("chatgptnx")
}

fn notification_item(handler: &str) -> Option<Vec<u16>> {
    if handler.len() > 160 || handler.is_empty() {
        return None;
    }
    if handler.contains('!') {
        return app_item(&handler.encode_utf16().chain([0]).collect::<Vec<_>>());
    }
    if !handler.bytes().any(|b| b.is_ascii_alphanumeric())
        || !handler
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(
        format!(r"shell:AppsFolder\{handler}")
            .encode_utf16()
            .chain([0])
            .collect(),
    )
}

// Trim only transparent padding. Preserve opaque colours in the original art,
// including white or black brand marks, and leave room for rounded cards.
fn badge_canvas(data: &[u8], edge: usize) -> Option<(usize, Vec<u8>)> {
    let (mut left, mut top, mut right, mut bottom) = (edge, edge, 0, 0);
    for (i, _) in data
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, pixel)| pixel[3] >= 24)
    {
        let (x, y) = (i % edge, i / edge);
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
    }
    if right <= left || bottom <= top {
        return None;
    }
    // Keep the one-pixel antialiasing fringe around the visible bounds.
    left = left.saturating_sub(1);
    top = top.saturating_sub(1);
    right = (right + 1).min(edge);
    bottom = (bottom + 1).min(edge);
    let (width, height) = (right - left, bottom - top);
    let span = width.max(height);
    let side = (span + 2 * span.div_ceil(8)).max(24);
    let mut square = vec![0; side * side * 4];
    let x = (side - width) / 2;
    let y = (side - height) / 2;
    for row in 0..height {
        let from = 4 * ((top + row) * edge + left);
        let to = 4 * ((y + row) * side + x);
        square[to..to + width * 4].copy_from_slice(&data[from..from + width * 4]);
    }
    for pixel in square.chunks_exact_mut(4) {
        if pixel[3] == 0 {
            pixel.fill(0);
        }
    }
    Some((side, square))
}

fn badge_pngs(encoder: &JpegEncoder, artwork: Artwork) -> Vec<Vec<u8>> {
    badge_sizes(encoder, artwork, EDGE, MAX_EDGE)
}

fn badge_sizes(encoder: &JpegEncoder, artwork: Artwork, min: usize, max: usize) -> Vec<Vec<u8>> {
    if generic_badge(&artwork.small) {
        return vec![];
    }
    let (source, data) = artwork.large.unwrap_or((EDGE, artwork.small));
    let Some((side, canvas)) = badge_canvas(&data, source) else {
        return vec![];
    };
    let native = if min >= 64 {
        let Some(size) = [128, 96, 64]
            .into_iter()
            .find(|&n| n <= side.min(max).min(source))
        else {
            return vec![];
        };
        size
    } else {
        side.min(max)
    };
    [native, 96, 64, 48, 32, 24]
        .into_iter()
        .enumerate()
        .filter(|&(index, size)| size >= min && (index == 0 || size < native))
        .flat_map(|(_, size)| {
            let mut frame = downsample(&canvas, side, size);
            let original = encoder.large_icon_png(&mut frame, size).ok();
            let bytes = original.as_ref().map_or(usize::MAX, Vec::len);
            let compact = (bytes > 3072)
                .then(|| {
                    for pixel in frame.chunks_exact_mut(4) {
                        let alpha = u16::from(pixel[3]);
                        for channel in &mut pixel[..3] {
                            *channel = ((u16::from(*channel) + 4) / 8 * 8).min(alpha) as u8;
                        }
                    }
                    encoder
                        .large_icon_png(&mut frame, size)
                        .ok()
                        .filter(|png| png.len() < bytes)
                })
                .flatten();
            original.into_iter().chain(compact)
        })
        .collect()
}

fn generic_badge(candidate: &[u8]) -> bool {
    static DEFAULTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    DEFAULTS
        .get_or_init(|| {
            // Compare against both the Shell's stock app glyph and the standard
            // USER32 app icon. Neither represents a particular third-party app.
            let mut stock = StockIcon {
                size: size_of::<StockIcon>() as u32,
                icon: 0,
                image_index: 0,
                icon_index: 0,
                path: [0; 260],
            };
            let mut defaults: Vec<_> = draw(unsafe { LoadIconW(0, 32512 as *const u16) }, EDGE)
                .into_iter()
                .collect();
            if unsafe { SHGetStockIconInfo(2, 0x101, &mut stock) } >= 0 && stock.icon != 0 {
                defaults.extend(draw(stock.icon, EDGE));
                unsafe { DestroyIcon(stock.icon) };
            }
            defaults
        })
        .iter()
        .any(|icon| {
            icon.len() == candidate.len()
                && icon
                    .iter()
                    .zip(candidate)
                    .map(|(a, b)| usize::from(a.abs_diff(*b)))
                    .sum::<usize>()
                    < candidate.len() * 3
        })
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
    pub label_pending: bool,
}

struct Cached {
    details: WindowDetails,
    until: Instant,
    upgrade: Option<mpsc::Receiver<WindowDetails>>,
}

impl Cached {
    fn poll(&mut self) -> WindowDetails {
        if let Some(rx) = &self.upgrade {
            match rx.try_recv() {
                Ok(next) => {
                    if next.png.is_some() {
                        self.details.png = next.png;
                        self.details.large = next.large;
                    }
                    if next.app.is_some() {
                        self.details.app = next.app;
                    }
                    self.details.label_pending = false;
                    self.upgrade = None;
                    self.until = Instant::now() + Duration::from_secs(30);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.details.label_pending = false;
                    self.upgrade = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.details.clone()
    }
}

struct Upgrade {
    window: WindowId,
    items: [Option<Vec<u16>>; 2],
    reference: Option<(usize, Vec<u8>)>,
    fallback: Option<String>,
    result: mpsc::Sender<WindowDetails>,
}

// Shell extensions may stall. Never let an AppsFolder lookup block the
// initial list, the ordinary icon workers, or an unbounded queue of retries.
fn upgrade(
    window: WindowId,
    items: [Option<Vec<u16>>; 2],
    image: Option<&Artwork>,
    fallback: Option<String>,
) -> Option<mpsc::Receiver<WindowDetails>> {
    static WORKER: OnceLock<Option<mpsc::SyncSender<Upgrade>>> = OnceLock::new();
    if items.iter().all(Option::is_none) {
        return None;
    }
    let tx = WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Upgrade>(16);
            std::thread::Builder::new()
                .name("nx-app-icons".into())
                .spawn(move || {
                    let Ok(_apartment) = Apartment::open() else {
                        return;
                    };
                    let Ok(encoder) = JpegEncoder::new() else {
                        return;
                    };
                    for job in rx {
                        if Desktop::identity(job.window.hwnd).ok() != Some(job.window) {
                            continue;
                        }
                        let items = job.items.each_ref().map(Option::as_deref);
                        let app = app_label(items, job.fallback, shell_name);
                        let image =
                            items
                                .into_iter()
                                .flatten()
                                .filter_map(package_icon)
                                .find(|next| {
                                    job.reference.as_ref().is_none_or(|(edge, small)| {
                                        next.edge() >= *edge
                                            && (*edge < 96 || same_icon(small, &next.small))
                                    })
                                });
                        if Desktop::identity(job.window.hwnd).ok() == Some(job.window) {
                            let _ = job.result.send(encoded(image, app, &encoder));
                        }
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()?;
    let (result, rx) = mpsc::channel();
    tx.try_send(Upgrade {
        window,
        items,
        reference: image.map(|w| (w.edge(), w.small.clone())),
        fallback,
        result,
    })
    .ok()?;
    Some(rx)
}

fn encoded(
    mut image: Option<Artwork>,
    app: Option<String>,
    encoder: &JpegEncoder,
) -> WindowDetails {
    let png = image.as_mut().and_then(|w| encode(encoder, &mut w.small));
    let large = image
        .and_then(|w| w.large)
        .map(|(edge, data)| variants(encoder, edge, data))
        .unwrap_or_default();
    WindowDetails {
        png,
        large,
        app,
        label_pending: false,
    }
}

fn generic_host(stem: &str) -> bool {
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "applicationframehost" | "runtimebroker" | "dllhost" | "rundll32" | "svchost" | "wwahost"
    )
}

fn fallback_name(stem: &str, pe: Option<String>) -> Option<String> {
    if generic_host(stem) {
        return None;
    }
    pe.or_else(|| short_name(stem))
}

fn app_label(
    items: [Option<&[u16]>; 2],
    fallback: Option<String>,
    lookup: impl FnMut(&[u16]) -> Option<String>,
) -> Option<String> {
    items.into_iter().flatten().find_map(lookup).or(fallback)
}

/// Identity material for the caller to hash before including it in the catalogue.
pub fn application_identity(window: WindowId) -> String {
    if Desktop::identity(window.hwnd).ok() == Some(window) {
        let hwnd_item = Apartment::open()
            .ok()
            .and_then(|_apartment| window_item(window));
        if let Some(id) = hwnd_item.or_else(|| process_item(window)) {
            return String::from_utf16_lossy(&id[..id.len() - 1]).to_lowercase();
        }
        if let Some(path) = local_image(window.pid) {
            let path = String::from_utf16_lossy(&path[..path.len() - 1]);
            if std::path::Path::new(&path)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| !generic_host(stem))
            {
                return path.to_lowercase();
            }
        }
    }
    format!("{}-{}-{}", window.hwnd, window.pid, window.created_filetime)
}

fn render(window: WindowId, encoder: &JpegEncoder) -> Option<Cached> {
    if Desktop::identity(window.hwnd).ok()? != window {
        return None;
    }
    let path = local_image(window.pid);
    let mut image = pixels(window);
    if let Some(path) = path.as_deref() {
        // Index zero selects the default PE group. source_edge checks that
        // exact RT_ICON before we accept the 256px rendering.
        let mut exe = executable_icon(path);
        if exe.as_ref().is_none_or(|a| a.edge() < SOURCE_EDGE) {
            if let Some(shell) = jumbo(path).filter(|j| {
                exe.as_ref()
                    .is_none_or(|a| j.edge() > a.edge() && same_icon(&j.small, &a.small))
            }) {
                exe = Some(shell);
            }
        }
        image = better_icon(image, exe);
    }
    let stem = path.as_ref().and_then(|path| {
        let exe = String::from_utf16_lossy(&path[..path.len() - 1]);
        std::path::Path::new(&exe)
            .file_stem()?
            .to_str()
            .map(str::to_owned)
    });
    let app = stem
        .as_ref()
        .and_then(|stem| fallback_name(stem, path.as_deref().and_then(application_name)));
    if Desktop::identity(window.hwnd).ok()? != window {
        return None;
    }
    let registration = path.as_deref().and_then(package_registration);
    let items = [
        window_item(window),
        process_app_id(window.pid)
            .and_then(|id| app_item(&id))
            .or_else(|| registration.as_ref().map(|r| r.1.clone())),
    ];
    let has_shell_item = items.iter().any(Option::is_some);
    let registered_name = registration.and_then(|(label, _)| short_name(&label));
    let upgrade = upgrade(
        window,
        items,
        image.as_ref(),
        registered_name.clone().or_else(|| app.clone()),
    );
    let initial = if let Some(name) = registered_name {
        Some(name)
    } else if has_shell_item {
        stem.as_deref().and_then(|stem| fallback_name(stem, None))
    } else {
        app
    };
    let mut details = encoded(image, initial, encoder);
    details.label_pending = has_shell_item;
    let lifetime = if details.png.is_some() && (!has_shell_item || upgrade.is_some()) {
        30
    } else {
        2
    };
    Some(Cached {
        details,
        until: Instant::now() + Duration::from_secs(lifetime),
        upgrade,
    })
}

// Keep intermediate sizes for detailed icons. On a busy relay catalogue the
// budget often accommodates 96px but not 128px, or 48px but not 64px.
fn variants(encoder: &JpegEncoder, mut edge: usize, mut data: Vec<u8>) -> Vec<Vec<u8>> {
    let mut result = Vec::new();
    if edge > MAX_EDGE {
        if edge >= 192 {
            result.extend(encoder.native_icon_png(&mut data, edge));
        }
        if edge > 192 {
            result.extend(encoder.native_icon_png(&mut downsample(&data, edge, 192), 192));
        }
        data = downsample(&data, edge, MAX_EDGE);
        edge = MAX_EDGE;
    }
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

#[derive(Default)]
pub struct RunningArtwork {
    live: HashMap<u32, (u32, String)>,
    expires: Option<Instant>,
    paths: HashMap<String, Option<Vec<u16>>>,
    images: HashMap<Vec<u16>, Vec<Vec<u8>>>,
    packages: HashMap<String, Option<Vec<u16>>>,
}

/// Local-only. The shell parsing name retains the exact registered package entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraySource {
    path: Option<Vec<u16>>,
    item: Option<Vec<u16>>,
}

fn wide_text(value: &[u16]) -> Option<String> {
    String::from_utf16(value.strip_suffix(&[0])?).ok()
}

fn tray_host(stem: &str) -> bool {
    generic_host(stem)
        || matches!(
            stem.to_ascii_lowercase().as_str(),
            "explorer"
                | "conhost"
                | "taskhostw"
                | "msedgewebview2"
                | "java"
                | "javaw"
                | "python"
                | "pythonw"
                | "node"
                | "dotnet"
                | "electron"
                | "host"
                | "wscript"
                | "cscript"
                | "powershell"
                | "pwsh"
                | "cmd"
                | "mshta"
                | "mmc"
                | "shellexperiencehost"
        )
}

impl TraySource {
    pub fn exe(&self) -> Option<String> {
        let file = wide_text(self.path.as_deref()?)?.to_lowercase();
        RunningArtwork::is_tray_executable(&file).then_some(file)
    }

    pub fn aumid(&self) -> Option<String> {
        Some(
            wide_text(self.item.as_deref()?)?
                .strip_prefix(r"shell:AppsFolder\")?
                .to_lowercase(),
        )
    }

    fn merge_item(&mut self, item: Vec<u16>) -> Option<()> {
        let next = Self {
            path: None,
            item: Some(item),
        };
        let id = next.aumid()?;
        if self.item.is_some() || self.path.is_some() {
            // A path without a proven package binding cannot be joined to
            // an AppsFolder entry by label alone.
            if self.aumid()? != id {
                return None;
            }
        }
        self.item = next.item;
        Some(())
    }

    fn merge_path(
        &mut self,
        path: Vec<u16>,
        packages: &HashMap<String, Option<Vec<u16>>>,
    ) -> Option<()> {
        let candidate = Self {
            path: Some(path),
            item: None,
        };
        let file = candidate.exe()?;
        if self.path.is_some() && self.exe()? != file {
            return None;
        }
        if let Some(item) = packages.get(&file) {
            self.merge_item(item.clone()?)?;
        } else if self.item.is_some() {
            return None;
        }
        self.path = Some(file.encode_utf16().chain([0]).collect());
        Some(())
    }

    fn high(&self) -> Option<Artwork> {
        let path = self.path.as_deref();
        let mut image = path
            .and_then(executable_icon)
            .filter(|a| !generic_badge(&a.small));
        if let Some(item) = self.item.as_deref() {
            image = better_icon(image, package_icon(item));
        }
        if image.as_ref().is_none_or(|a| a.edge() < SOURCE_EDGE) {
            image = better_icon(image, path.and_then(jumbo));
        }
        image
    }
}

fn first_art(exe: Option<Artwork>, package: impl FnOnce() -> Option<Artwork>) -> Option<Artwork> {
    let exe = exe.filter(|a| !generic_badge(&a.small));
    if exe.as_ref().is_some_and(|a| a.edge() > 32) {
        exe
    } else {
        better_icon(exe, package())
    }
}

fn better_icon(current: Option<Artwork>, next: Option<Artwork>) -> Option<Artwork> {
    next.filter(|candidate| {
        !generic_badge(&candidate.small)
            && current.as_ref().is_none_or(|base| {
                candidate.edge() > base.edge()
                    && ((base.edge() <= 32 && candidate.edge() >= 64)
                        || same_icon(&base.small, &candidate.small))
            })
    })
    .or(current)
}

pub(super) type Sources = HashMap<String, TraySource>;
type TrayPngs = std::collections::BTreeMap<String, Vec<Vec<u8>>>;

#[derive(Clone)]
struct TrayAnchor {
    source: TraySource,
    reference: Option<Vec<u8>>,
}
type Anchors = HashMap<String, TrayAnchor>;

fn upgraded_pngs(
    first: &Anchors,
    sources: Sources,
    encoder: &JpegEncoder,
    high: impl Fn(&TraySource) -> Option<Artwork>,
) -> TrayPngs {
    sources
        .into_iter()
        .filter_map(|(name, source)| {
            let anchor = first.get(&name)?;
            let identity = (source.exe(), source.aumid());
            if identity == (None, None) || identity != (anchor.source.exe(), anchor.source.aumid())
            {
                return None;
            }
            let image = high(&source)?;
            if anchor
                .reference
                .as_ref()
                .is_some_and(|r| !same_icon(r, &image.small))
            {
                return None;
            }
            let versions = pull_pngs(encoder, &image);
            (!versions.is_empty()).then_some((name, versions))
        })
        .collect()
}

// The pull protocol accepts only 64/96/128. Keep native small PNGs too.
// For small sources the area sampler repeats pixels without inventing detail.
fn pull_pngs(encoder: &JpegEncoder, image: &Artwork) -> Vec<Vec<u8>> {
    let hd = badge_sizes(encoder, image.clone(), 64, MAX_EDGE);
    if !hd.is_empty() || generic_badge(&image.small) {
        return hd;
    }
    let (edge, pixels) = image
        .large
        .as_ref()
        .map_or((EDGE, &image.small), |(n, p)| (*n, p));
    let Some((side, canvas)) = badge_canvas(pixels, edge) else {
        return vec![];
    };
    let mut frame = downsample(&canvas, side, 64);
    encoder.large_icon_png(&mut frame, 64).into_iter().collect()
}

// One receiver belongs to one catalogue. Even a failed HD worker must
// deliver all real first images to the single-read desktop art cache.
pub(super) struct BatchReply {
    sender: mpsc::Sender<TrayPngs>,
    images: TrayPngs,
}
impl BatchReply {
    pub(super) fn begin(
        first: mpsc::SyncSender<(TrayPngs, bool)>,
        sender: mpsc::Sender<TrayPngs>,
        sources: &Sources,
        initial: TrayPngs,
        pending: bool,
    ) -> Self {
        super::tray::remember_first(sources, &initial);
        let images = match first.send((initial, pending)) {
            Ok(()) => TrayPngs::new(),
            Err(mpsc::SendError((late, _))) => late,
        };
        Self { sender, images }
    }
    fn merge(&mut self, images: TrayPngs) {
        for (name, mut versions) in images {
            let old = self.images.entry(name).or_default();
            versions.append(old);
            *old = versions;
        }
    }
}
impl Drop for BatchReply {
    fn drop(&mut self) {
        let _ = self.sender.send(std::mem::take(&mut self.images));
    }
}

impl RunningArtwork {
    fn refresh(&mut self) {
        let now = Instant::now();
        if self.expires.is_none_or(|until| until <= now) {
            self.packages.clear();
            self.live.clear();
            self.paths = running_images(&mut self.packages, &mut self.live);
            self.images.clear();
            self.expires = Some(now + Duration::from_secs(30));
        }
    }

    /// Shared-host paths cannot establish the identity of a tray application.
    pub fn is_tray_executable(path: &str) -> bool {
        path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && path.as_bytes().get(1..3) == Some(b":\\")
            && path.ends_with(".exe")
            && !path[3..].contains(['/', ':', '\0'])
            && path[3..]
                .split('\\')
                .all(|part| !part.is_empty() && !part.ends_with(['.', ' ']))
            && std::path::Path::new(path)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| !tray_host(stem))
    }

    pub fn window_source(window: WindowId) -> Option<TraySource> {
        if window.is_display() || Desktop::identity(window.hwnd).ok()? != window {
            return None;
        }
        let item = Apartment::open()
            .ok()
            .and_then(|_apt| window_item(window))
            .or_else(|| process_item(window));
        let path = local_image(window.pid);
        (Desktop::identity(window.hwnd).ok()? == window).then_some(TraySource { path, item })
    }

    /// Return the initial PNGs and a receiver for this exact catalogue batch.
    /// Consume only for the same directory generation. A missing key keeps its
    /// initial icon. Neither local paths nor package identities leave this worker.
    pub fn tray_upgrades(names: &[String]) -> (TrayPngs, Option<mpsc::Receiver<TrayPngs>>) {
        super::tray::icon_batch(names.to_vec()).unwrap_or_default()
    }

    pub(super) fn render_batch(
        names: Vec<String>,
        evidence: mpsc::Sender<Sources>,
        first: mpsc::SyncSender<(TrayPngs, bool)>,
        reply: mpsc::Sender<TrayPngs>,
    ) {
        // The catalogue deadline must not discard the in-flight index or HD reply.
        let mut index = Self::default();
        index.refresh();
        let entries = registered_apps(Duration::from_millis(80), false);
        let sources = index.sources(&names, &entries);
        // Deduplication can still use the evidence if PNG extraction stalls.
        let _ = evidence.send(sources.clone());
        let (initial, mut anchors, fallback) = Self::first_icons(&sources);
        let mut reply = BatchReply::begin(
            first,
            reply,
            &sources,
            initial,
            !anchors.is_empty() || entries.is_empty(),
        );
        // Do not spend the first paint deadline encoding pull sizes.
        if let Ok(encoder) = JpegEncoder::new() {
            for (name, image) in fallback {
                let versions = pull_pngs(&encoder, &image);
                if !versions.is_empty() {
                    reply.images.entry(name).or_default().splice(..0, versions);
                }
            }
        }
        // A cold Shell scan can outlive the first paint. Use the original
        // process evidence for late registrations, never replace a binding.
        if entries.is_empty() && anchors.len() < names.len() {
            let late = registered_apps(Duration::from_millis(1200), false);
            if !late.is_empty() {
                for (name, source) in index.sources(&names, &late) {
                    anchors.entry(name).or_insert(TrayAnchor {
                        source,
                        reference: None,
                    });
                }
            }
        }
        if anchors.is_empty() {
            return;
        }
        type Job = (Anchors, BatchReply);
        static TX: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
        let tx = TX
            .get_or_init(|| {
                let (tx, rx) = mpsc::sync_channel::<Job>(1);
                std::thread::Builder::new()
                    .name("nx-tray-hd".into())
                    .spawn(move || {
                        let Ok(_apt) = Apartment::open() else { return };
                        let Ok(encoder) = JpegEncoder::new() else {
                            return;
                        };
                        for (anchors, mut reply) in rx {
                            let names: Vec<_> = anchors.keys().cloned().collect();
                            let mut index = Self::default();
                            index.refresh();
                            // Fresh process evidence and bounded Shell lookup.
                            let entries = registered_apps(Duration::from_millis(500), true);
                            let sources = index.sources(&names, &entries);
                            reply.merge(upgraded_pngs(
                                &anchors,
                                sources,
                                &encoder,
                                TraySource::high,
                            ));
                        }
                    })
                    .ok()?;
                Some(tx)
            })
            .as_ref();
        if let Some(tx) = tx {
            // Backpressure only the background producer, never the catalogue.
            let _ = tx.send((anchors, reply));
        }
    }

    pub fn tray_sources(names: &[String]) -> Sources {
        type Job = (Vec<String>, mpsc::Sender<Sources>);
        static TX: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
        if names.is_empty() {
            return Sources::new();
        }
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            std::thread::Builder::new()
                .name("nx-tray-identity".into())
                .spawn(move || {
                    for (names, reply) in rx {
                        // Rebuild on every refresh, including after the last HWND closes.
                        let mut index = Self::default();
                        index.refresh();
                        let _ =
                            reply.send(index.sources(
                                &names,
                                &registered_apps(Duration::from_millis(80), false),
                            ));
                    }
                })
                .ok()?;
            Some(tx)
        });
        let (reply, rx) = mpsc::channel();
        if tx
            .as_ref()
            .is_some_and(|tx| tx.try_send((names.to_vec(), reply)).is_ok())
        {
            return rx
                .recv_timeout(Duration::from_millis(200))
                .unwrap_or_default();
        }
        Sources::new()
    }

    fn extract(&mut self, path: Vec<u16>) -> Vec<Vec<u8>> {
        self.images
            .entry(path.clone())
            .or_insert_with(|| {
                JpegEncoder::new()
                    .ok()
                    .zip(executable_icon(&path))
                    .map_or_else(Vec::new, |(encoder, artwork)| badge_pngs(&encoder, artwork))
            })
            .clone()
    }

    fn tray_path(&self, name: &str) -> Option<Vec<u16>> {
        let name = exact_label(name);
        self.paths
            .get(&format!("tray-exe:{name}"))
            .or_else(|| self.paths.get(&format!("tray-product:{name}")))?
            .clone()
    }

    /// Use the sender's actual registered ID or executable. A matching
    /// window title or display label does not identify a notification sender.
    pub fn notification(&mut self, handler: &str) -> Vec<Vec<u8>> {
        if is_nx_identity(handler) {
            return Vec::new();
        }
        let normalized = handler.trim().to_lowercase();
        let mut source = None;
        if !handler.contains('!') {
            self.refresh();
            source = self
                .paths
                .get(&format!("sender:{normalized}"))
                .and_then(Option::as_ref)
                .cloned();
            if source.is_none() && normalized == "com.stablyai.orca" {
                source = self.tray_path("Orca");
            }
            if let Some(path) = source.as_ref() {
                let image = self.extract(path.clone());
                if !image.is_empty() {
                    return image;
                }
            }
        }
        let shell = notification_item(handler)
            .and_then(|item| {
                let _apartment = Apartment::open().ok()?;
                let label = shell_name(&item)?;
                if is_nx_identity(&label) || label.eq_ignore_ascii_case(handler) {
                    return None;
                }
                JpegEncoder::new()
                    .ok()
                    .zip(package_icon(&item))
                    .map(|(encoder, artwork)| badge_pngs(&encoder, artwork))
            })
            .unwrap_or_default();
        if !shell.is_empty() {
            return shell;
        }
        if handler.contains('!') {
            self.refresh();
            source = self
                .paths
                .get(&format!("sender:{normalized}"))
                .and_then(Option::as_ref)
                .cloned();
        }
        source.map_or_else(Vec::new, |path| self.extract(path))
    }

    fn sources(&self, names: &[String], registrations: &[(String, String)]) -> Sources {
        self.resolve_with_aliases(
            names,
            registrations,
            registered_startup_exe,
            &aliases::matches(
                self,
                &names
                    .iter()
                    .map(|name| super::tray::display_label(name).to_owned())
                    .collect::<Vec<_>>(),
            ),
        )
    }

    #[cfg(test)]
    fn resolve(
        &self,
        names: &[String],
        registrations: &[(String, String)],
        startup: impl Fn(&str) -> Result<Option<Vec<u16>>, ()>,
    ) -> Sources {
        self.resolve_with_aliases(names, registrations, startup, &HashMap::new())
    }

    // Resolve conflicts before using a unique classic path as an artwork fallback.
    fn resolve_with_aliases(
        &self,
        names: &[String],
        registrations: &[(String, String)],
        startup: impl Fn(&str) -> Result<Option<Vec<u16>>, ()>,
        aliases: &HashMap<String, Option<String>>,
    ) -> Sources {
        names
            .iter()
            .filter_map(|name| {
                let label = exact_label(super::tray::display_label(name));
                let key = label.strip_suffix(".exe").unwrap_or(&label);
                if key.is_empty() || is_nx_identity(name) || tray_host(key) {
                    return None;
                }
                let exe = self.paths.get(&format!("tray-exe:{key}"));
                let product = self.paths.get(&format!("tray-product:{key}"));
                if exe == Some(&None)
                    || product == Some(&None)
                    || (exe.is_some() && product.is_some() && exe != product)
                {
                    return None;
                }
                let mut source = TraySource::default();
                let active = exe.or(product);
                if let Some(active) = active {
                    source.merge_path(active.clone()?, &self.packages)?;
                }
                let alias = aliases.get(&label);
                if let Some(candidate) = alias {
                    source.merge_path(
                        candidate.as_ref()?.encode_utf16().chain([0]).collect(),
                        &self.packages,
                    )?;
                }
                let start = startup(super::tray::display_label(name)).ok()?;
                if let Some(path) = &start {
                    source.merge_path(path.clone(), &self.packages)?;
                }
                let mut registered = alias.is_some() || start.is_some();
                for (label, id) in registrations {
                    if exact_label(label) != key && !label.eq_ignore_ascii_case(name) {
                        // A differently named registered executable can still
                        // contradict either running match, never establish one.
                        if active.is_some()
                            && std::path::Path::new(id)
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .is_some_and(|stem| exact_label(stem) == key)
                            && id.to_ascii_lowercase().ends_with(".exe")
                        {
                            let file = source.exe()?;
                            let expected = if id.contains(['/', '\\', ':']) {
                                file.as_str()
                            } else {
                                file.rsplit('\\').next()?
                            };
                            if expected != id.to_lowercase() {
                                return None;
                            }
                        }
                        continue;
                    }
                    if is_nx_identity(id) {
                        return None;
                    }
                    if id.to_ascii_lowercase().ends_with(".exe") && !id.contains(['/', '\\', ':']) {
                        // A bare registration needs a unique local running image.
                        let file = source.exe()?;
                        if !file.rsplit('\\').next()?.eq_ignore_ascii_case(id) {
                            return None;
                        }
                    } else if let Some(path) = registered_exe(id) {
                        // An inactive second installation in AppsFolder cannot
                        // displace a live image confirmed by both Run and the tray.
                        if active.is_some() && alias.is_some() && start.is_some() {
                            let file = id.to_lowercase();
                            if file != source.exe()? && !self.live.values().any(|(_, p)| p == &file)
                            {
                                continue;
                            }
                        }
                        source.merge_path(path, &self.packages)?;
                    } else {
                        let item = app_item(&id.encode_utf16().chain([0]).collect::<Vec<_>>())?;
                        if source.path.is_some() && source.item.is_none() {
                            let (_, registered) =
                                registered_package(&source.exe()?, registrations)?;
                            if registered != item {
                                return None;
                            }
                            source.item = Some(registered);
                        }
                        source.merge_item(item)?;
                    }
                    registered = true;
                }
                // A cold Shell snapshot may still have a unique classic process.
                // Never infer a packaged binding or override contradictory entries.
                if !registered
                    && product.is_none()
                    && !((registrations.is_empty() || label.ends_with(".exe"))
                        && exe.is_some()
                        && source.item.is_none())
                {
                    return None;
                }
                Some((name.clone(), source))
            })
            .collect()
    }

    fn first_icons(sources: &Sources) -> (TrayPngs, Anchors, HashMap<String, Artwork>) {
        let mut fallback = HashMap::new();
        let mut initial = TrayPngs::new();
        let mut anchors = Anchors::new();
        let encoder = JpegEncoder::new().ok();
        let _apt = Apartment::open().ok();
        for (name, source) in sources {
            let image = first_art(source.path.as_deref().and_then(executable_icon), || {
                source.item.as_deref().and_then(package_icon)
            });
            let reference = image.as_ref().map(|a| a.small.clone());
            anchors.insert(
                name.clone(),
                TrayAnchor {
                    source: source.clone(),
                    reference,
                },
            );
            if let (Some(encoder), Some(image)) = (&encoder, image) {
                let versions = badge_sizes(encoder, image.clone(), EDGE, 32);
                fallback.insert(name.clone(), image);
                if !versions.is_empty() {
                    initial.insert(name.clone(), versions);
                }
            }
        }
        (initial, anchors, fallback)
    }

    #[cfg(test)]
    pub(super) fn icons(&mut self, names: &[String]) -> TrayPngs {
        Self::first_icons(&Self::tray_sources(names)).0
    }
}

fn registered_exe(value: &str) -> Option<Vec<u16>> {
    let path = value.to_lowercase();
    let units: Vec<u16> = value.encode_utf16().chain([0]).collect();
    (units.get(1..3) == Some(&[58, 92])
        && path.ends_with(".exe")
        && !is_nx_identity(&path)
        && unsafe { GetDriveTypeW([units[0], 58, 92, 0].as_ptr()) } == 3)
        .then_some(units)
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        output: Raw,
        length: *mut u32,
    ) -> i32;
}

fn startup_image(command: &str) -> Option<Vec<u16>> {
    let command = command.trim_start();
    let image = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        let end = command.to_ascii_lowercase().find(".exe")? + 4;
        if !command[end..].is_empty() && !command[end..].starts_with(char::is_whitespace) {
            return None;
        }
        &command[..end]
    };
    registered_exe(image)
}

fn registered_startup_exe(label: &str) -> Result<Option<Vec<u16>>, ()> {
    let key = exact_label(label);
    let run: Vec<u16> = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut unique = None;
    for hive in [0x80000001u32, 0x80000002u32] {
        let name: Vec<u16> = label.encode_utf16().chain([0]).collect();
        let mut data = [0u16; 1024];
        let mut length = size_of_val(&data) as u32;
        // REG_SZ or REG_EXPAND_SZ, read registration only.
        let status = unsafe {
            RegGetValueW(
                hive as i32 as isize,
                run.as_ptr(),
                name.as_ptr(),
                6,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut length,
            )
        };
        match status {
            0 => {}
            2 | 3 => continue, // Missing value or Run key.
            _ => return Err(()),
        }
        let end = data
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.len());
        let Some(path) = String::from_utf16(&data[..end])
            .ok()
            .as_deref()
            .and_then(startup_image)
        else {
            return Err(());
        };
        let image = String::from_utf16_lossy(&path[..path.len() - 1]);
        let stem = std::path::Path::new(&image)
            .file_stem()
            .and_then(|stem| stem.to_str());
        if stem.is_none_or(|stem| exact_label(stem) != key)
            && !application_names(&path)
                .unwrap_or_default()
                .iter()
                .any(|name| exact_label(name) == key)
        {
            return Err(());
        }
        if unique.as_ref().is_some_and(|previous: &Vec<u16>| {
            wide_text(previous).map(|p| p.to_lowercase()) != Some(image.to_lowercase())
        }) {
            return Err(());
        }
        unique = Some(path);
    }
    Ok(unique)
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        class: *const Guid,
        outer: Raw,
        context: u32,
        iid: *const Guid,
        result: *mut Raw,
    ) -> Hr;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysAllocString(value: *const u16) -> *mut u16;
    fn SysStringLen(value: *const u16) -> u32;
    fn SysFreeString(value: *mut u16);
}

fn shell_bstr(call: impl FnOnce(*mut *mut u16) -> Hr) -> Option<String> {
    let mut value = null_mut();
    let hr = call(&mut value);
    if value.is_null() {
        return None;
    }
    let len = unsafe { SysStringLen(value) } as usize;
    let result = (hr >= 0 && (1..=1024).contains(&len))
        .then(|| String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(value, len) }));
    unsafe { SysFreeString(value) };
    result
}

fn shell_object(call: impl FnOnce(*mut Raw) -> Hr) -> Option<Com> {
    let mut value = null_mut();
    (call(&mut value) >= 0).then_some(())?;
    Com::take(value).ok()
}

type Registrations = std::sync::Arc<Vec<(String, String)>>;
#[derive(Default)]
struct RegistrationCache(Option<(Instant, Registrations)>);
impl RegistrationCache {
    fn lookup(
        &mut self,
        fresh: bool,
        scan: impl FnOnce() -> Option<Vec<(String, String)>>,
    ) -> Registrations {
        if let Some((until, entries)) = &self.0 {
            if !fresh && *until > Instant::now() {
                return entries.clone();
            }
        }
        let Some(entries) = scan().filter(|v| !v.is_empty()) else {
            return Registrations::default();
        };
        let result = Registrations::new(entries);
        self.0 = Some((Instant::now() + Duration::from_secs(2), result.clone()));
        result
    }
}

/// Shell.Application's AppsFolder entries include registered classic
/// executables whose elevated processes reject ordinary process queries.
// Cache only read-only Shell registrations, never the outcome of a match.
// Share the registration snapshot across the identity and icon passes only briefly.
fn registered_apps(wait: Duration, fresh: bool) -> std::sync::Arc<Vec<(String, String)>> {
    type Request = (bool, mpsc::Sender<Registrations>);
    static TX: OnceLock<Option<mpsc::SyncSender<Request>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Request>(2);
        std::thread::Builder::new()
            .name("nx-tray-apps".into())
            .spawn(move || {
                let mut cache = RegistrationCache::default();
                for (fresh, reply) in rx {
                    let _ = reply.send(cache.lookup(fresh, installed_apps));
                }
            })
            .ok()?;
        Some(tx)
    });
    let (reply, rx) = mpsc::channel();
    if tx
        .as_ref()
        .is_some_and(|tx| tx.try_send((fresh, reply)).is_ok())
    {
        return rx.recv_timeout(wait).unwrap_or_default();
    }
    Registrations::default()
}

fn installed_apps() -> Option<Vec<(String, String)>> {
    let _apartment = Apartment::open().ok()?;
    let clsid = guid(0x13709620c27911cea49e444553540000);
    let iid = guid(0xd8f015c0c27811cea49e444553540000);
    let shell = shell_object(|out| unsafe { CoCreateInstance(&clsid, null_mut(), 1, &iid, out) })?;
    let namespace: Vec<u16> = "shell:AppsFolder".encode_utf16().chain([0]).collect();
    let bstr = unsafe { SysAllocString(namespace.as_ptr()) };
    if bstr.is_null() {
        return None;
    }
    let variant = Variant {
        kind: 8,
        data: [bstr as usize, 0],
        ..Variant::default()
    };
    // IShellDispatch::NameSpace and Folder::Items.
    let folder =
        shell_object(|out| unsafe { com!(shell.raw(),9,(Variant,*mut Raw)->Hr,variant,out) });
    unsafe { SysFreeString(bstr) };
    let folder = folder?;
    let items = shell_object(|out| unsafe { com!(folder.raw(),11,(*mut Raw)->Hr,out) })?;
    let mut count = 0;
    if unsafe { com!(items.raw(),7,(*mut i32)->Hr,&mut count) } < 0 || !(1..=4096).contains(&count)
    {
        return None;
    }
    Some(
        (0..count)
            .filter_map(|index| {
                // FolderItems::Item takes a VT_I4 index. FolderItem::Name/Path are BSTRs.
                let variant = Variant {
                    kind: 3,
                    data: [index as usize, 0],
                    ..Variant::default()
                };
                let item = shell_object(|out| unsafe {
                    com!(items.raw(),10,(Variant,*mut Raw)->Hr,variant,out)
                })?;
                let label =
                    shell_bstr(|out| unsafe { com!(item.raw(),9,(*mut *mut u16)->Hr,out) })?;
                let identity =
                    shell_bstr(|out| unsafe { com!(item.raw(),11,(*mut *mut u16)->Hr,out) })?;
                let identity = if identity.to_ascii_lowercase().ends_with(".exe") {
                    aliases::normalize(&identity).unwrap_or(identity)
                } else {
                    identity
                };
                Some((label, identity))
            })
            .collect(),
    )
}

fn exact_label(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn associate(paths: &mut HashMap<String, Option<Vec<u16>>>, identity: String, path: &[u16]) {
    paths
        .entry(identity)
        .and_modify(|prior| {
            if prior.as_ref().is_some_and(|prior| prior != path) {
                *prior = None;
            }
        })
        .or_insert_with(|| Some(path.to_vec()));
}

// Local aliases are artwork evidence only. Never select a process for control,
// launch a shortcut or read an icon from an unverified registry path.
mod aliases {
    use super::*;
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
        ptr::null,
        sync::{Arc, Mutex},
    };
    use windows_sys::Win32::{
        System::{Com::CLSIDFromString, Environment::ExpandEnvironmentStringsW, Registry::*},
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
            SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY,
        },
    };

    #[derive(Default)]
    struct Metadata {
        tips: Vec<(String, String)>,
        icons: Vec<(String, String)>,
        folders: Vec<(String, String)>,
        links: OnceLock<Vec<(String, PathBuf)>>,
        resolved: Mutex<HashMap<PathBuf, Option<String>>>,
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn folder(id: &windows_sys::core::GUID) -> Option<String> {
        let mut out = null_mut();
        unsafe {
            if SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut out) < 0
                || out.is_null()
            {
                return None;
            }
            let mut n = 0;
            while *out.add(n) != 0 {
                n += 1;
            }
            let path = String::from_utf16(std::slice::from_raw_parts(out, n)).ok();
            CoTaskMemFree(out.cast());
            path
        }
    }

    pub(super) fn normalize(value: &str) -> Option<String> {
        let raw = value.trim();
        let raw = raw
            .rsplit_once(',')
            .filter(|(_, suffix)| suffix.trim().parse::<i32>().is_ok())
            .map_or(raw, |(file, _)| file)
            .trim()
            .trim_matches('"');
        let mut path = raw
            .strip_prefix(r"\??\")
            .or_else(|| raw.strip_prefix(r"\\?\"))
            .unwrap_or(raw)
            .to_owned();
        if path.starts_with('{') {
            let (prefix, suffix) = path.split_once('\\')?;
            if prefix.len() != 38
                || !prefix.ends_with('}')
                || !prefix[1..37]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b'-')
            {
                return None;
            }
            let mut id = windows_sys::core::GUID::default();
            if unsafe { CLSIDFromString(wide(prefix).as_ptr(), &mut id) } < 0 {
                return None;
            }
            path = format!(r"{}\{}", folder(&id)?, suffix);
        } else if path.contains('%') {
            let mut buf = [0u16; 4096];
            let len = unsafe {
                ExpandEnvironmentStringsW(wide(&path).as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
            } as usize;
            path = wide_text(buf.get(..len)?)?;
        }
        let path = path.to_lowercase();
        (path.as_bytes().get(1..3) == Some(b":\\") && !path.contains('\0')).then_some(path)
    }

    fn children(hive: HKEY, sub: &str, mut visit: impl FnMut(&dyn Fn(&str) -> Option<String>)) {
        let mut key = null_mut();
        // SAFETY: subkey names and registry data use independent bounded buffers.
        unsafe {
            if RegOpenKeyExW(
                hive,
                wide(sub).as_ptr(),
                0,
                KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
                &mut key,
            ) != 0
            {
                return;
            }
            for i in 0..4096 {
                let mut name = [0u16; 256];
                let mut count = name.len() as u32;
                if RegEnumKeyExW(
                    key,
                    i,
                    name.as_mut_ptr(),
                    &mut count,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                ) != 0
                {
                    break;
                }
                visit(&|field| {
                    let mut buf = [0u16; 4096];
                    let mut len = size_of_val(&buf) as u32;
                    if super::RegGetValueW(
                        key as isize,
                        name.as_ptr(),
                        wide(field).as_ptr(),
                        6,
                        null_mut(),
                        buf.as_mut_ptr().cast(),
                        &mut len,
                    ) != 0
                    {
                        return None;
                    }
                    wide_text(buf.get(..len as usize / 2)?)
                });
            }
            RegCloseKey(key);
        }
    }

    fn shortcuts(dir: &Path, depth: usize, links: &mut Vec<(String, PathBuf)>) {
        use std::os::windows::fs::MetadataExt;
        if depth > 6 || links.len() >= 4096 {
            return;
        }
        let Ok(entries) = dir.read_dir() else { return };
        for entry in entries.flatten().take(4096) {
            let Ok(info) = entry.metadata() else { continue };
            if info.file_attributes() & 0x400 != 0 {
                continue;
            } // no reparse points
            let path = entry.path();
            if info.is_dir() {
                shortcuts(&path, depth + 1, links)
            } else if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
            {
                if let Some(label) = path.file_stem().and_then(|s| s.to_str()) {
                    links.push((exact_label(label), path));
                }
            }
        }
    }

    fn link_target(path: &Path) -> Option<String> {
        let _apt = Apartment::open().ok()?;
        let clsid = guid(0x0002140100000000c000000000000046);
        let iid = guid(0x000214f900000000c000000000000046);
        let link =
            shell_object(|out| unsafe { CoCreateInstance(&clsid, null_mut(), 1, &iid, out) })?;
        let file = link.query(guid(0x0000010b00000000c000000000000046)).ok()?;
        let mut buf = [0u16; 4096];
        let name = wide(path.to_str()?);
        // IPersistFile::Load(STGM_READ), IShellLinkW::GetPath(SLGP_RAWPATH).
        // Do not call Resolve (which can search drives or display UI).
        unsafe {
            if com!(file.raw(),5,(*const u16,u32)->Hr,name.as_ptr(),0) < 0
                || com!(link.raw(),3,(*mut u16,i32,Raw,u32)->Hr,buf.as_mut_ptr(),buf.len() as i32,null_mut(),4)
                    != 0
            {
                return None;
            }
        }
        normalize(&String::from_utf16(&buf[..buf.iter().position(|&v| v == 0)?]).ok()?)
    }

    fn metadata() -> Arc<Metadata> {
        static CACHE: Mutex<Option<(Instant, Arc<Metadata>)>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, data)) = &*cache {
            if at.elapsed() < Duration::from_secs(120) {
                return data.clone();
            }
        }
        let mut data = Metadata::default();
        children(
            HKEY_CURRENT_USER,
            r"Control Panel\NotifyIconSettings",
            |get| {
                if let (Some(tip), Some(path)) = (
                    get("InitialTooltip"),
                    get("ExecutablePath").as_deref().and_then(normalize),
                ) {
                    let label = exact_label(super::super::tray::short_label(&tip));
                    if !label.is_empty() {
                        data.tips.push((label, path));
                    }
                }
            },
        );
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for key in [
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ] {
                children(hive, key, |get| {
                    let Some(label) = get("DisplayName") else {
                        return;
                    };
                    if let Some(path) = get("DisplayIcon")
                        .as_deref()
                        .and_then(normalize)
                        .filter(|p| RunningArtwork::is_tray_executable(p))
                    {
                        data.icons.push((exact_label(&label), path));
                    } else if let Some(path) = get("InstallLocation").as_deref().and_then(normalize)
                    {
                        data.folders.push((exact_label(&label), path));
                    }
                });
            }
        }
        let data = Arc::new(data);
        *cache = Some((Instant::now(), data.clone()));
        data
    }

    fn link_index() -> Vec<(String, PathBuf)> {
        let mut links = Vec::new();
        for id in [
            FOLDERID_Programs,
            FOLDERID_CommonPrograms,
            FOLDERID_Desktop,
            FOLDERID_PublicDesktop,
        ] {
            if let Some(root) = folder(&id).and_then(|p| normalize(&p)) {
                let drive = [root.as_bytes()[0] as u16, 58, 92, 0];
                if unsafe { GetDriveTypeW(drive.as_ptr()) } == 3 {
                    shortcuts(Path::new(&root), 0, &mut links)
                }
            }
        }
        links
    }
    type Matches = HashMap<String, Option<String>>;
    fn add(result: &mut Matches, key: &str, path: &str) {
        result
            .entry(key.to_owned())
            .and_modify(|old| {
                if old.as_deref() != Some(path) {
                    *old = None;
                }
            })
            .or_insert_with(|| Some(path.to_owned()));
    }

    // Promote a helper only when its running parent is also the registered
    // main icon and the helper lives in that installation's directory tree.
    fn main_image<'a>(index: &'a RunningArtwork, data: &Metadata, file: &'a str) -> &'a str {
        let mut parent = None;
        for (id, _) in index.live.values().filter(|(_, path)| path == file) {
            let Some((_, image)) = index.live.get(id) else {
                return file;
            };
            if parent
                .replace(image.as_str())
                .is_some_and(|prior| prior != image)
            {
                return file;
            }
        }
        if let Some(image) = parent {
            if data.icons.iter().any(|(_, icon)| icon == image)
                && Path::new(image).parent().is_some_and(|dir| {
                    dir.components().count() > 2 && Path::new(file).starts_with(dir)
                })
            {
                return image;
            }
        }
        file
    }

    pub(super) fn matches(index: &RunningArtwork, names: &[String]) -> Matches {
        let mut result = Matches::new();
        let keys: HashSet<_> = names
            .iter()
            .map(|s| exact_label(s))
            .filter(|k| !k.is_empty() && !is_nx_identity(k) && !tray_host(k))
            .collect();
        if keys.is_empty() {
            return result;
        }
        let data = metadata();
        let live: HashSet<_> = index.live.values().map(|(_, p)| p.as_str()).collect();
        let mut missing = HashSet::new();
        for key in &keys {
            if let Some((_, file)) =
                super::super::tray::provider(key).and_then(|id| index.live.get(&id))
            {
                add(&mut result, key, main_image(index, &data, file));
            }
            for (_, file) in data
                .tips
                .iter()
                .filter(|(k, p)| k == key && live.contains(p.as_str()))
            {
                add(&mut result, key, main_image(index, &data, file));
            }
            if result.contains_key(key)
                || index.paths.contains_key(&format!("tray-exe:{key}"))
                || index.paths.contains_key(&format!("tray-product:{key}"))
            {
                continue;
            }
            for (_, file) in data
                .icons
                .iter()
                .filter(|(k, p)| k == key && live.contains(p.as_str()))
            {
                add(&mut result, key, file);
            }
            for (_, dir) in data.folders.iter().filter(|(k, _)| k == key) {
                for file in &live {
                    if Path::new(file).parent() == Some(Path::new(dir)) {
                        add(&mut result, key, file);
                    }
                }
            }
            for (_, path) in data
                .links
                .get_or_init(link_index)
                .iter()
                .filter(|(k, _)| k == key)
            {
                if let Ok(mut cache) = data.resolved.lock() {
                    if let Some(file) = cache
                        .entry(path.clone())
                        .or_insert_with(|| link_target(path))
                    {
                        if live.contains(file.as_str()) {
                            add(&mut result, key, file);
                        }
                    }
                }
            }
            if !result.contains_key(key) {
                missing.insert(key.as_str());
            }
        }
        if !missing.is_empty() {
            super::super::tray::hidden_labels(|label, pid| {
                let key = exact_label(label);
                if missing.contains(key.as_str()) {
                    if let Some((_, file)) = index.live.get(&pid) {
                        add(&mut result, &key, main_image(index, &data, file));
                    }
                }
            });
        }
        result
    }

    #[test]
    fn second_install_requires_run_and_tray_agreement() {
        let mut index = RunningArtwork::default();
        let live = r"c:\active\widget.exe";
        let other = r"d:\old\widget.exe";
        index.live.insert(1, (0, live.into()));
        index
            .paths
            .insert("tray-exe:widget".into(), Some(wide(live)));
        let aliases = Matches::from([("widget".into(), Some(live.into()))]);
        let resolve = |i: &RunningArtwork, run: Option<&str>| {
            i.resolve_with_aliases(
                &["Widget".into()],
                &[("Widget".into(), other.into())],
                |_| Ok(run.map(wide)),
                &aliases,
            )
        };
        assert!(resolve(&index, None).is_empty());
        assert_eq!(resolve(&index, Some(live))["Widget"].exe().unwrap(), live);
        assert!(resolve(&index, Some(other)).is_empty());
        index.live.insert(2, (0, other.into()));
        assert!(resolve(&index, Some(live)).is_empty());
    }

    #[test]
    fn conflicting_live_paths_do_not_supply_aliases() {
        let mut result = Matches::new();
        add(&mut result, "示例", r"c:\one\example.exe");
        add(&mut result, "示例", r"d:\two\example.exe");
        add(&mut result, "示例", r"c:\one\example.exe");
        assert_eq!(result["示例"], None);
        assert_eq!(super::super::tray::short_label("示例\r\n最新"), "示例");
        assert_eq!(
            normalize(r"%SystemRoot%\app.exe").unwrap(),
            format!(
                r"{}\app.exe",
                std::env::var("SystemRoot").unwrap().to_lowercase()
            )
        );
    }

    #[test]
    fn helper_needs_matching_install_and_live_parent() {
        let mut index = RunningArtwork::default();
        let app = r"c:\suite\app.exe";
        let helper = r"c:\suite\tools\helper.exe";
        index.live.insert(1, (0, app.into()));
        index.live.insert(2, (1, helper.into()));
        let mut data = Metadata::default();
        assert_eq!(main_image(&index, &data, helper), helper);
        data.icons.push(("suite".into(), app.into()));
        assert_eq!(main_image(&index, &data, helper), app);
        index.live.insert(3, (0, helper.into()));
        assert_eq!(main_image(&index, &data, helper), helper);
        assert_eq!(
            normalize(r#""\??\C:\Program Files\WindowsApps\Pkg\App.exe",-2"#).unwrap(),
            r"c:\program files\windowsapps\pkg\app.exe"
        );
        assert!(normalize(r"\\server\share\app.exe").is_none());
    }

    #[test]
    #[ignore = "read-only installed tray application probe"]
    fn installed_tray_aliases() {
        let cases = std::env::var("NX_TRAY_CASES").unwrap();
        let pairs: Vec<_> = cases
            .split(';')
            .map(|v| v.split_once('|').unwrap())
            .collect();
        let names: Vec<String> = pairs.iter().map(|(n, _)| n.to_string()).collect();
        let start = Instant::now();
        let sources = RunningArtwork::tray_sources(&names);
        eprintln!("cold source lookup {:?}", start.elapsed());
        let first = metadata();
        let listed = super::super::tray::names().unwrap();
        eprintln!(
            "live catalogue {} names, requested {:?}",
            listed.len(),
            names.iter().map(|n| listed.contains(n)).collect::<Vec<_>>()
        );
        let start = Instant::now();
        assert_eq!(sources, RunningArtwork::tray_sources(&names));
        eprintln!("warm source lookup {:?}", start.elapsed());
        let start = Instant::now();
        let ((initial, updates), bound) =
            super::super::tray::with_sources(|| RunningArtwork::tray_upgrades(&names));
        assert_eq!(sources, bound);
        eprintln!("first batch {:?}", start.elapsed());
        let hd = updates
            .unwrap()
            .recv_timeout(Duration::from_secs(8))
            .unwrap();
        assert!(Arc::ptr_eq(&first, &metadata()));
        let start = Instant::now();
        let (catalogue, late) = RunningArtwork::tray_upgrades(&listed);
        eprintln!(
            "full catalogue first batch {:?}, {} initial icons",
            start.elapsed(),
            catalogue.len()
        );
        let late = late.unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
        for name in names.iter().filter(|name| listed.contains(name)) {
            assert!(
                late[name].iter().any(|png| png[19] >= 64),
                "missing catalogue HD for {name}"
            );
        }
        for (name, path) in pairs {
            let source = sources
                .get(name)
                .unwrap_or_else(|| panic!("missing source {name}"));
            assert_eq!(source.exe().unwrap(), path.to_lowercase());
            let art = source.high().unwrap();
            assert!(art.edge() >= 64);
            assert!(initial.contains_key(name), "missing first icon for {name}");
            assert!(!generic_badge(&art.small));
            let png = hd[name].iter().find(|p| p[19] >= 64).unwrap();
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(png[25], 6);
            eprintln!(
                "{name}: {} native {}px, first {}, HD {}px {} bytes",
                source.exe().unwrap(),
                art.edge(),
                initial.contains_key(name),
                png[19],
                png.len()
            );
        }
    }
}

// Catalogue and HD passes require fresh process and package membership. Keep
// the multilingual PE names separately so they are not reread for every pass.
fn version_labels(file: &str, path: &[u16]) -> Vec<String> {
    type Cache = HashMap<String, (Instant, Vec<String>)>;
    static CACHE: OnceLock<std::sync::Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(cache) = cache.lock() {
        if let Some((until, names)) = cache.get(file) {
            if *until > Instant::now() {
                return names.clone();
            }
        }
    }
    let names = application_names(path).unwrap_or_default();
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= 1024 {
            cache.retain(|_, (until, _)| *until > Instant::now())
        }
        if cache.len() < 1024 {
            cache.insert(
                file.to_owned(),
                (Instant::now() + Duration::from_secs(30), names.clone()),
            );
        }
    }
    names
}

fn running_images(
    packages: &mut HashMap<String, Option<Vec<u16>>>,
    live: &mut HashMap<u32, (u32, String)>,
) -> HashMap<String, Option<Vec<u16>>> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }
    let mut paths = HashMap::new();
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
        return paths;
    }
    // Retain the parent only for this same-session snapshot. Some applications
    // delegate their notification area icon to a separate helper executable.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return paths;
    }
    let mut processes = Vec::new();
    unsafe {
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            processes.push((entry.th32ProcessID, entry.th32ParentProcessID));
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    let mut scanned = std::collections::HashSet::new();
    for (pid, parent) in processes {
        let mut other = 0;
        if unsafe { ProcessIdToSessionId(pid, &mut other) } == 0 || other != session {
            continue;
        }
        let Some(path) = local_image(pid) else {
            continue;
        };
        let file = String::from_utf16_lossy(&path[..path.len() - 1]).to_lowercase();
        let Some(stem) = std::path::Path::new(&file)
            .file_stem()
            .and_then(|part| part.to_str())
        else {
            continue;
        };
        if tray_host(stem) || is_nx_identity(&file) {
            continue;
        }
        live.insert(pid, (parent, file.clone()));
        if let Some(id) = process_app_id(pid) {
            if let Some(item) = app_item(&id) {
                associate(packages, file.clone(), &item);
            }
            let id = String::from_utf16_lossy(&id)
                .trim_end_matches('\0')
                .to_lowercase();
            if !id.is_empty() && !is_nx_identity(&id) {
                associate(&mut paths, format!("sender:{id}"), &path);
            }
        }
        if scanned.insert(file.clone()) {
            associate(&mut paths, format!("sender:{file}"), &path);
            associate(&mut paths, format!("sender:{stem}.exe"), &path);
            let canonical: Vec<_> = file.encode_utf16().chain([0]).collect();
            associate(
                &mut paths,
                format!("tray-exe:{}", exact_label(stem)),
                &canonical,
            );
            for label in version_labels(&file, &path) {
                if !is_nx_identity(&label) {
                    associate(
                        &mut paths,
                        format!("tray-product:{}", exact_label(&label)),
                        &canonical,
                    );
                }
            }
        }
    }
    paths
}

type Request = (Vec<(usize, WindowId)>, mpsc::Sender<(usize, WindowDetails)>);

fn worker(requests: mpsc::Receiver<Request>) {
    let _apartment = Apartment::open().ok();
    let Ok(encoder) = JpegEncoder::new() else {
        return;
    };
    let mut cache: HashMap<WindowId, Cached> = HashMap::new();
    for (windows, out) in requests {
        let now = Instant::now();
        cache.retain(|id, entry| entry.until > now && windows.iter().any(|(_, w)| w == id));
        for (index, window) in windows {
            let entry = cache.entry(window).or_insert_with(|| {
                render(window, &encoder).unwrap_or_else(|| Cached {
                    details: WindowDetails::default(),
                    until: now + Duration::from_secs(2),
                    upgrade: None,
                })
            });
            // If this list has already timed out, finish warming the cache.
            let _ = out.send((index, entry.poll()));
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

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    #[test]
    fn cold_failures_never_poison_registration_cache() {
        let mut cache = RegistrationCache::default();
        assert!(cache.lookup(false, || None).is_empty());
        assert!(cache.lookup(false, || Some(vec![])).is_empty());
        let good = cache.lookup(false, || Some(vec![("App".into(), "id".into())]));
        assert_eq!(good.len(), 1);
        assert!(cache.lookup(true, || None).is_empty());
        assert_eq!(cache.lookup(false, || panic!()), good);
    }

    fn resolve_widget_alias(id: &str) -> Sources {
        let mut index = RunningArtwork::default();
        associate(
            &mut index.paths,
            "tray-exe:widget".into(),
            &wide(r"C:\App\widget.exe"),
        );
        index.resolve(
            &["Widget.exe".into()],
            &[("Widget Helper".into(), id.into())],
            |_| Ok(None),
        )
    }

    #[test]
    fn tray_alias_accepts_matching_bare_filename() {
        assert_eq!(
            resolve_widget_alias("widget.exe")["Widget.exe"]
                .exe()
                .as_deref(),
            Some(r"c:\app\widget.exe")
        );
    }

    #[test]
    fn tray_alias_rejects_different_full_path() {
        assert!(resolve_widget_alias(r"D:\Other\widget.exe").is_empty());
    }

    #[test]
    fn audit_cold_shell_uses_unique_local_path_and_rejects_conflicts() {
        let mut index = RunningArtwork::default();
        let path = wide(r"c:\app\widget.exe");
        let resolve = |i: &RunningArtwork| i.resolve(&["Widget".into()], &[], |_| Ok(None));
        associate(&mut index.paths, "tray-exe:widget".into(), &path);
        assert_eq!(
            resolve(&index)["Widget"].exe().as_deref(),
            Some(r"c:\app\widget.exe")
        );
        assert_eq!(
            index.resolve(&["Widget.EXE".into()], &[], |_| Ok(None))["Widget.EXE"]
                .exe()
                .as_deref(),
            Some(r"c:\app\widget.exe")
        );
        assert!(index
            .resolve(
                &["Widget".into()],
                &[("Widget".into(), "widget.exe".into())],
                |_| Ok(None)
            )
            .contains_key("Widget"));
        associate(&mut index.paths, "tray-product:widget".into(), &path);
        assert!(resolve(&index).contains_key("Widget"));
        associate(
            &mut index.paths,
            "tray-exe:widget".into(),
            &wide(r"d:\other\widget.exe"),
        );
        assert!(resolve(&index).is_empty());
    }
    #[test]
    fn cold_generic_exe_uses_package_and_missing_first_can_upgrade() {
        let stock = draw(unsafe { LoadIconW(0, 32512 as *const u16) }, EDGE).unwrap();
        let package = || Some(Artwork::raster(128, [12, 55, 91, 255].repeat(128 * 128)));
        assert_eq!(
            first_art(Some(Artwork::raster(EDGE, stock)), package)
                .unwrap()
                .edge(),
            128
        );
        let source = TraySource {
            path: Some(wide(r"c:\app\widget.exe")),
            item: None,
        };
        let anchors = Anchors::from([(
            "Widget".into(),
            TrayAnchor {
                source: source.clone(),
                reference: None,
            },
        )]);
        let result = upgraded_pngs(
            &anchors,
            Sources::from([("Widget".into(), source)]),
            &JpegEncoder::new().unwrap(),
            |_| package(),
        );
        assert_eq!(result["Widget"][0][19], 128);
    }

    #[test]
    fn registration_conflict_cannot_lend_a_running_icon_or_identity() {
        let mut index = RunningArtwork::default();
        let path = r"c:\appa\app.exe";
        associate(&mut index.paths, "tray-exe:app".into(), &wide(path));
        let resolve = |index: &RunningArtwork, id: &str| {
            index.resolve(&["App".into()], &[("App".into(), id.into())], |_| Ok(None))
        };
        assert!(resolve(&index, r"d:\appb\app.exe").is_empty());
        assert!(resolve(&index, "Other_123456789abcd!App").is_empty());
        assert_eq!(resolve(&index, path)["App"].exe().as_deref(), Some(path));
        associate(
            &mut index.packages,
            path.into(),
            &app_item(&wide("Example_123456789abcd!App")).unwrap(),
        );
        assert!(resolve(&index, "Example_123456789abcd!Second").is_empty());
        assert!(resolve(&index, "Other_123456789abcd!App").is_empty());
        assert!(resolve(&index, "Example_123456789abcd!App").contains_key("App"));
        assert!(index.resolve(&["App".into()], &[], |_| Ok(None)).is_empty());
    }

    #[test]
    fn conflicting_startup_and_installed_paths_do_not_resolve() {
        let mut index = RunningArtwork::default();
        let a = r"c:\appa\widget.exe";
        let b = r"d:\appb\widget.exe";
        associate(&mut index.paths, "tray-exe:widget".into(), &wide(a));
        let names = ["Widget".into()];
        let entries = [("Widget".into(), a.into()), ("Widget".into(), b.into())];
        assert!(index.resolve(&names, &entries, |_| Ok(None)).is_empty());
        assert!(index
            .resolve(&names, &entries[..1], |_| Ok(Some(wide(b))))
            .is_empty());
        assert!(index.resolve(&names, &entries[..1], |_| Err(())).is_empty());
        let other_label = [("Widget".into(), a.into()), ("Other".into(), b.into())];
        assert!(index.resolve(&names, &other_label, |_| Ok(None)).is_empty());
        let unrelated = [("Unrelated".into(), "Example_123456789abcd!Main".into())];
        assert!(index.resolve(&names, &unrelated, |_| Ok(None)).is_empty());
        let confirmed = index.resolve(&names, &entries[..1], |_| Ok(Some(wide(a))));
        assert_eq!(confirmed["Widget"].exe().as_deref(), Some(a));
        for host in ["python", "electron", "host"] {
            assert!(!RunningArtwork::is_tray_executable(&format!(
                r"c:\appa\{host}.exe"
            )));
        }
    }

    #[test]
    fn product_match_cannot_override_a_differently_named_registration() {
        let mut index = RunningArtwork::default();
        let path = r"c:\appa\agent.exe";
        associate(&mut index.paths, "tray-product:widget".into(), &wide(path));
        let resolve = |id: &str| {
            index.resolve(&["Widget".into()], &[("Other".into(), id.into())], |_| {
                Ok(None)
            })
        };
        // Without a resolved source neither tray filtering nor icon extraction can borrow A.
        assert!(resolve(r"D:\AppB\widget.exe").is_empty());
        assert_eq!(
            resolve(r"D:\AppB\unrelated.exe")["Widget"].exe().as_deref(),
            Some(path)
        );
    }

    #[test]
    fn foreground_shape_and_colour_must_match_before_hd_replacement() {
        let bar = |edge: usize, vertical: bool, colour: [u8; 4]| {
            let mut data = vec![0; edge * edge * 4];
            for (i, pixel) in data.chunks_exact_mut(4).enumerate() {
                let pos = if vertical { i % edge } else { i / edge };
                if (edge * 3 / 8..edge * 5 / 8).contains(&pos) {
                    pixel.copy_from_slice(&colour);
                }
            }
            Artwork::raster(edge, data)
        };
        let black = [0, 0, 0, 255];
        let source = TraySource {
            path: Some(wide(r"c:\appa\agent.exe")),
            item: None,
        };
        let first = Anchors::from([(
            "Widget".into(),
            TrayAnchor {
                source: source.clone(),
                reference: Some(bar(32, false, black).small),
            },
        )]);
        let encoder = JpegEncoder::new().unwrap();
        let upgrade = |vertical, colour| {
            upgraded_pngs(
                &first,
                Sources::from([("Widget".into(), source.clone())]),
                &encoder,
                |_| Some(bar(128, vertical, colour)),
            )
        };
        assert!(
            upgrade(true, black).is_empty(),
            "vertical bar replaced horizontal bar"
        );
        assert!(
            upgrade(false, [0, 0, 255, 255]).is_empty(),
            "red bar replaced black bar"
        );
        assert_eq!(upgrade(false, black)["Widget"][0][19], 128);
        assert!(!same_icon(&[0; BYTES], &[0; BYTES]));
        // The same colour at different coverage should still match, even
        // when the resampled antialiasing fringe has a slightly different alpha.
        assert!(same_icon(
            &bar(32, false, [0, 0, 180, 200]).small,
            &bar(128, false, [0, 0, 225, 250]).small
        ));
    }

    #[test]
    fn async_upgrade_cannot_replace_first_icon_from_a_different_source() {
        let encoder = JpegEncoder::new().unwrap();
        let source = |path: &str| TraySource {
            path: Some(wide(path)),
            item: None,
        };
        let a = source(r"c:\appa\app.exe");
        let b = source(r"d:\appb\app.exe");
        let art = |edge| Artwork::raster(edge, [8, 32, 80, 255].repeat(edge * edge));
        let small = art(32);
        let first = Anchors::from([(
            "App".into(),
            TrayAnchor {
                source: a.clone(),
                reference: Some(small.small.clone()),
            },
        )]);
        assert_eq!(badge_sizes(&encoder, small, EDGE, 32)[0][19], 32);
        let upgrade = |src| {
            let (reply, rx) = mpsc::channel();
            let anchors = first.clone();
            let worker = std::thread::spawn(move || {
                let encoder = JpegEncoder::new().unwrap();
                let current = Sources::from([("App".into(), src)]);
                reply
                    .send(upgraded_pngs(&anchors, current, &encoder, |_| {
                        Some(art(128))
                    }))
                    .unwrap();
            });
            let images = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            worker.join().unwrap();
            images
        };
        let same = upgrade(a.clone());
        assert_eq!(same["App"][0][19], 128);
        assert_eq!(same["App"][0][25], 6);
        assert!(upgrade(b).is_empty());
        let mut different_package = a.clone();
        different_package.item = app_item(&wide("Other_123456789abcd!App"));
        assert!(upgrade(different_package).is_empty());
        let same_sources = Sources::from([("App".into(), a)]);
        for edge in [32, 64, 96, 128] {
            let images = upgraded_pngs(&first, same_sources.clone(), &encoder, |_| Some(art(edge)));
            if edge == 32 {
                assert_eq!(images["App"][0][19], 64);
            } else {
                assert_eq!(images["App"][0][19] as usize, edge);
            }
        }
        assert!(
            upgraded_pngs(&first, same_sources, &encoder, |_| Some(Artwork::raster(
                128,
                vec![255; 128 * 128 * 4]
            )))
            .is_empty()
        );
        assert!(upgraded_pngs(&first, Sources::new(), &encoder, |_| panic!()).is_empty());
        let (initial, receiver) = RunningArtwork::tray_upgrades(&[]);
        assert!(initial.is_empty() && receiver.is_none());
    }

    #[test]
    fn audit_small_only_survives_failed_revalidation() {
        let encoder = JpegEncoder::new().unwrap();
        let art = Artwork::raster(32, [8, 32, 80, 255].repeat(32 * 32));
        let native = badge_sizes(&encoder, art.clone(), EDGE, 32);
        let (first, rx) = mpsc::sync_channel(0);
        drop(rx);
        let (tx, rx) = mpsc::channel();
        let mut result = BatchReply::begin(
            first,
            tx,
            &Sources::new(),
            TrayPngs::from([("App".into(), native.clone())]),
            true,
        );
        result.merge(TrayPngs::from([("App".into(), pull_pngs(&encoder, &art))]));
        result.merge(TrayPngs::new());
        drop(result);
        let images = rx.recv().unwrap();
        assert_eq!(images["App"][0][19], 64);
        assert_eq!(&images["App"][1..], native);
        assert_eq!(native[0][19], 32);
    }

    #[test]
    fn tray_upgrade_requires_matching_art_and_keeps_only_hd_sizes() {
        let encoder = JpegEncoder::new().unwrap();
        let solid =
            |edge, color| Artwork::raster(edge, [color, color, color, 255].repeat(edge * edge));
        let image = better_icon(Some(solid(24, 12)), Some(solid(128, 12))).unwrap();
        assert_eq!(image.edge(), 128);
        let image = better_icon(Some(image), Some(solid(256, 240))).unwrap();
        assert_eq!(image.edge(), 128);
        let versions = badge_sizes(&encoder, image, 64, 128);
        let mut sizes: Vec<_> = versions.iter().map(|png| png[19]).collect();
        sizes.dedup();
        assert_eq!(sizes, [128, 96, 64]);
        assert!(versions.iter().all(|png| png[25] == 6));
        assert!(badge_sizes(&encoder, solid(128, 12), EDGE, 32)
            .iter()
            .all(|png| png[19] <= 32));
        assert!(TraySource::default().high().is_none());
        assert!(badge_pngs(&encoder, Artwork::raster(128, vec![0; 128 * 128 * 4])).is_empty());
    }

    #[test]
    fn packaged_full_trust_registration_binds_dotted_exe_and_repeated_tray() {
        let file = r"d:\windowsapps\vendor.example_1.2.3.4_x64__123456789abcd\example.root.exe";
        let id = "Vendor.Example_123456789abcd!Desktop";
        let mut entries = vec![("Example".into(), id.into())];
        let (name, item) = registered_package(file, &entries).unwrap();
        assert_eq!(name, "Example");
        assert_eq!(item, app_item(&wide(id)).unwrap());
        let mut index = RunningArtwork::default();
        associate(&mut index.paths, "tray-product:example".into(), &wide(file));
        let names = ["Example - Example".into()];
        let matched = index.resolve(&names, &entries, |_| Ok(None));
        assert_eq!(matched[&names[0]].aumid(), Some(id.to_lowercase()));
        entries.push((
            "Second".into(),
            "Vendor.Example_123456789abcd!Second".into(),
        ));
        assert!(registered_package(file, &entries).is_none());
        assert!(index.resolve(&names, &entries, |_| Ok(None)).is_empty());
    }

    #[test]
    fn hd_package_logo_wins_over_small_window_art() {
        let low = || Artwork::raster(32, [12, 55, 91, 255].repeat(32 * 32));
        let hd = || Some(Artwork::raster(128, [230, 90, 1, 255].repeat(128 * 128)));
        assert_eq!(better_icon(Some(low()), hd()).unwrap().edge(), 128);
        assert_eq!(first_art(Some(low()), hd).unwrap().edge(), 128);
    }

    #[test]
    fn tray_identity_rejects_hosts_conflicting_paths_and_multiple_package_entries() {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        for stem in [
            "explorer",
            "ApplicationFrameHost",
            "dllhost",
            "pythonw",
            "msedgewebview2",
        ] {
            let source = TraySource {
                path: Some(wide(&format!(r"c:\bin\{stem}.exe"))),
                item: None,
            };
            assert_eq!(source.exe(), None);
        }
        let mut index = RunningArtwork {
            expires: Some(Instant::now() + Duration::from_secs(30)),
            ..RunningArtwork::default()
        };
        let names = ["Example".into()];
        let path = r"d:\bin\example.exe";
        associate(&mut index.paths, "tray-exe:example".into(), &wide(path));
        let app = app_item(&wide("Example_123456789abcd!App")).unwrap();
        associate(&mut index.packages, path.into(), &app);
        let resolve = |index: &RunningArtwork| {
            index.resolve(
                &names,
                &[("Example".into(), "Example_123456789abcd!App".into())],
                |_| Ok(None),
            )
        };
        let app = resolve(&index).remove("Example").unwrap();
        assert_eq!(app.aumid().as_deref(), Some("example_123456789abcd!app"));
        assert_eq!(app.exe().as_deref(), Some(path));
        let second = app_item(&wide("Example_123456789abcd!Second")).unwrap();
        associate(&mut index.packages, path.into(), &second);
        assert!(resolve(&index).is_empty());
        index.packages.clear();
        associate(
            &mut index.paths,
            "tray-product:example".into(),
            &wide(r"c:\other\app.exe"),
        );
        assert!(resolve(&index).is_empty());
        associate(
            &mut index.paths,
            "tray-exe:example".into(),
            &wide(r"c:\other\example.exe"),
        );
        assert!(resolve(&index).is_empty());
        assert!(RunningArtwork::window_source(WindowId {
            hwnd: 1,
            pid: 0,
            created_filetime: 1
        })
        .is_none());
    }

    #[test]
    fn badge_crops_asymmetric_padding_and_preserves_alpha_and_dark_art() {
        let mut pixels = vec![0; 128 * 128 * 4];
        for y in 17..105 {
            for x in 2..70 {
                let end = (y * 128 + x) * 4 + 4;
                pixels[end - 4..end].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        pixels[..4].copy_from_slice(&[12, 8, 4, 0]);
        let (side, canvas) = badge_canvas(&pixels, 128).unwrap();
        assert!(side >= 96 && side < 128);
        assert!(canvas[..side * 4].iter().all(|value| *value == 0));
        let center = (side / 2 * side + side / 2) * 4;
        assert_eq!(&canvas[center..center + 4], &[0, 0, 0, 255]);
        let versions = badge_pngs(&JpegEncoder::new().unwrap(), Artwork::raster(128, pixels));
        assert!(versions[0][19] >= 96);
        assert_eq!(versions[0][25], 6); // PNG truecolour with alpha
        assert!(versions.iter().any(|png| png[19] == 64));
    }

    #[test]
    fn ambiguous_tray_product_is_omitted_and_main_program_identity_is_excluded() {
        let mut paths = HashMap::new();
        associate(&mut paths, "tray-product:华为云盘".into(), &[1]);
        associate(&mut paths, "tray-product:华为云盘".into(), &[2]);
        let mut artwork = RunningArtwork {
            paths,
            ..RunningArtwork::default()
        };
        assert!(artwork.tray_path("华为云盘").is_none());
        assert!(artwork
            .notification(r"C:\Example\Apps\ChatGPTnx.exe")
            .is_empty());
        assert!(artwork
            .notification("OpenAI.ChatGPTnx_123456789abcd!App")
            .is_empty());
    }

    #[test]
    #[ignore = "read-only Shell/EXE icon smoke on a host with installed apps"]
    fn installed_continuity_badges() {
        let mut artwork = RunningArtwork::default();
        let cases = std::env::var("NX_BADGE_APP_IDS").expect("app labels and IDs separated by |");
        let dir = std::path::PathBuf::from(std::env::var_os("NX_BADGE_SAMPLE_DIR").unwrap());
        for line in cases.split(';') {
            let (label, id) = line.split_once('|').unwrap();
            let images = if id == "tray" {
                artwork
                    .icons(&[label.to_owned()])
                    .remove(label)
                    .unwrap_or_default()
            } else {
                artwork.notification(id)
            };
            let png = images
                .first()
                .unwrap_or_else(|| panic!("no installed badge for {label}"));
            assert!(png[19] >= 24 && png[25] == 6, "{label}");
            let payload_budget = if id == "tray" { 5 * 1024 } else { 16 * 1024 };
            let transmitted = images
                .iter()
                .find(|bytes| 22 + bytes.len().div_ceil(3) * 4 <= payload_budget)
                .unwrap_or_else(|| panic!("{label} has no PNG under its protocol budget"));
            assert!(transmitted[19] >= 64, "{label} lost its high-DPI icon");
            let filename = label.replace(' ', "");
            assert!(filename.bytes().all(|b| b.is_ascii_alphanumeric()));
            std::fs::write(dir.join(format!("{filename}.png")), transmitted).unwrap();
            println!(
                "{label}: {}px RGBA sent ({}px source variant), {} bytes",
                transmitted[19],
                png[19],
                transmitted.len()
            );
        }
    }

    #[test]
    fn shell_label_updates_pe_name_without_needing_new_artwork() {
        let (tx, rx) = mpsc::channel();
        let mut cached = Cached {
            details: WindowDetails {
                app: Some("Codex".into()),
                png: Some(vec![1]),
                large: vec![],
                label_pending: true,
            },
            until: Instant::now(),
            upgrade: Some(rx),
        };
        let label = app_label([Some(&[1]), Some(&[2])], Some("Codex".into()), |item| {
            Some(
                if item == [1] {
                    "ChatGPT"
                } else {
                    "Package label"
                }
                .into(),
            )
        });
        tx.send(WindowDetails {
            app: label,
            ..Default::default()
        })
        .unwrap();
        let next = cached.poll();
        assert_eq!(next.app.as_deref(), Some("ChatGPT"));
        assert_eq!(next.png, Some(vec![1]));
        assert_eq!(
            fallback_name("ApplicationFrameHost", Some("Windows Host".into())),
            None
        );
        assert_eq!(fallback_name("ChatGPT", None).as_deref(), Some("ChatGPT"));
        assert_eq!(
            app_label([Some(&[1]), Some(&[2])], Some("Codex".into()), |_| None).as_deref(),
            Some("Codex")
        );
    }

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
    fn packaged_icon_lookup_accepts_only_local_app_identifiers() {
        let item = |s: &str| app_item(&s.encode_utf16().chain([0]).collect::<Vec<u16>>());
        for invalid in [
            "",
            "demo.exe",
            r"\\host\app",
            r"App_123456789abcd!c:\path",
            "App_123456789abcd!../Foo",
            "App_123456789abcd!https:example",
            "App_123456789abcd!",
            "App_123456789abcd!bad!id",
        ] {
            assert!(item(invalid).is_none());
        }
        let id = "Local.App_123456789abcd!Main";
        let utf16 = item(id).unwrap();
        assert_eq!(
            String::from_utf16(&utf16[..utf16.len() - 1]).unwrap(),
            format!(r"shell:AppsFolder\{id}")
        );
    }

    #[test]
    fn shell_icon_converts_visible_alpha_and_rejects_empty_images() {
        assert!(!normalize_icon(&mut [255, 255, 255, 0]));
        let mut px = [255, 130, 20, 128, 255, 255, 255, 0];
        assert!(normalize_icon(&mut px));
        assert_eq!(px, [128, 65, 10, 128, 0, 0, 0, 0]);
        assert!(normalize_icon(&mut px));
        assert_eq!(px, [128, 65, 10, 128, 0, 0, 0, 0]);
        assert!(!same_icon(&[255; BYTES], &[0; BYTES]));
    }

    #[test]
    fn later_shell_icon_is_nonblocking_and_preserves_initial_result_on_failure() {
        let (tx, rx) = mpsc::channel();
        let mut entry = Cached {
            details: WindowDetails {
                png: Some(vec![1]),
                ..Default::default()
            },
            until: Instant::now(),
            upgrade: Some(rx),
        };
        assert_eq!(entry.poll().png, Some(vec![1]));
        drop(tx);
        assert_eq!(entry.poll().png, Some(vec![1]));
        assert!(entry.upgrade.is_none());
        let (tx, rx) = mpsc::channel();
        entry.upgrade = Some(rx);
        tx.send(WindowDetails {
            png: Some(vec![2]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(entry.poll().png, Some(vec![2]));
        assert!(entry.upgrade.is_none());
        assert!(entry.until > Instant::now());
    }

    #[test]
    fn measured_resources_bound_requested_icon_size() {
        let mut dib = [0; 24];
        dib[0] = 40;
        dib[4] = 32;
        dib[8] = 64;
        assert_eq!(resource_edge(&dib), Some(32));
        let mut png = [0; 24];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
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
    fn native_variants_filter_corner_placeholders_without_rejecting_padding() {
        let mut data = vec![0u8; 256 * 256 * 4];
        for start in [0, 108] {
            data.fill(0);
            for y in start..start + 40 {
                data[(y * 256 + start) * 4..(y * 256 + start + 40) * 4].fill(255);
            }
            assert_eq!(usable_extent(&data, 256), start == 108);
        }
        let images = variants(&JpegEncoder::new().unwrap(), 256, data);
        for (png, edge) in images.iter().zip([256u32, 192, 128]) {
            assert_eq!(png[16..20], edge.to_be_bytes());
        }
        assert!(images.len() >= 3);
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
            "Microsoft® Windows® Operating System",
            "Microsoft Windows Operating System",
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
        for pass in 0..2 {
            if pass == 1 {
                std::thread::sleep(Duration::from_millis(520));
            }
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
        }
    }
}
