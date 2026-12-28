use super::{guid, Com, Guid, Hr, Raw, Surface};
use std::{
    ffi::c_void,
    io,
    ptr::{null, null_mut},
};

#[repr(C)]
struct Startup {
    version: u32,
    callback: Raw,
    suppress_thread: i32,
    suppress_codecs: i32,
}

#[repr(C)]
struct EncoderParameter {
    key: Guid,
    count: u32,
    kind: u32,
    value: *const u32,
}

#[repr(C)]
struct EncoderParameters {
    count: u32,
    values: [EncoderParameter; 1],
}

#[link(name = "gdiplus")]
unsafe extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const Startup, output: Raw) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdipCreateBitmapFromScan0(
        width: i32,
        height: i32,
        stride: i32,
        format: i32,
        pixels: *mut u8,
        image: *mut Raw,
    ) -> i32;
    fn GdipSaveImageToStream(
        image: Raw,
        stream: Raw,
        encoder: *const Guid,
        parameters: *const EncoderParameters,
    ) -> i32;
    fn GdipDisposeImage(image: Raw) -> i32;
}

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn SHCreateMemStream(initial: *const u8, len: u32) -> Raw;
}

struct Gdi(usize);
impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: the token belongs to a successful startup on this thread.
        unsafe { GdiplusShutdown(self.0) };
    }
}

struct Bitmap(Raw);
impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: owns the bitmap while the source pixels remain alive.
        unsafe { GdipDisposeImage(self.0) };
    }
}

fn check(status: i32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Image encoding failed ({status})"
        )))
    }
}

pub struct JpegEncoder(Gdi);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    Jpeg(u32),
}

impl JpegEncoder {
    pub fn new() -> io::Result<Self> {
        let input = Startup {
            version: 1,
            callback: null_mut(),
            suppress_thread: 0,
            suppress_codecs: 0,
        };
        let mut token = 0;
        // SAFETY: startup reads the documented input and writes one token.
        check(unsafe { GdiplusStartup(&mut token, &input, null_mut()) })?;
        Ok(Self(Gdi(token)))
    }

    pub fn encode(&self, surface: &Surface, edge: usize) -> io::Result<Vec<u8>> {
        self.encode_bounded(surface, edge, 255 * 1024, false)
    }

    pub fn encode_bounded(
        &self,
        surface: &Surface,
        edge: usize,
        budget: usize,
        lossless: bool,
    ) -> io::Result<Vec<u8>> {
        let format = if lossless {
            RasterFormat::Png
        } else {
            RasterFormat::Jpeg(75)
        };
        self.encode_raster(surface, edge, budget, &[format])
            .map(|(bytes, _)| bytes)
    }

    /// Try each encoding on the same scaled raster before reducing resolution.
    pub fn encode_raster(
        &self,
        surface: &Surface,
        edge: usize,
        budget: usize,
        formats: &[RasterFormat],
    ) -> io::Result<(Vec<u8>, RasterFormat)> {
        let largest = surface.width.max(surface.height);
        if surface.width == 0
            || surface.height == 0
            || largest > 16384
            || surface.bgra.len() != surface.width * surface.height * 4
            || !(1..=3840).contains(&edge)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Match the canvas' round-to-nearest sizing, especially the short
        // edge of a landscape window fitted to a high-DPI portrait phone.
        let scale = |n: usize| ((n * edge.min(largest) + largest / 2) / largest).max(1);
        let width = scale(surface.width);
        let height = scale(surface.height);
        let mut pixels = super::scaled_pixels(surface, width, height);
        for &format in formats {
            let quality = match format {
                RasterFormat::Png => None,
                RasterFormat::Jpeg(q) if q <= 100 => Some(q),
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            };
            match self.encode_pixels(&mut pixels, width, height, budget, quality, false) {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => continue,
                result => return result.map(|bytes| (bytes, format)),
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }

    pub(super) fn icon_png(&self, pixels: &mut [u8]) -> io::Result<Vec<u8>> {
        self.encode_pixels(pixels, 24, 24, 2400, None, true)
    }

    pub(super) fn native_icon_png(&self, pixels: &mut [u8], edge: usize) -> io::Result<Vec<u8>> {
        self.encode_pixels(pixels, edge, edge, 320 * 1024, None, true)
    }

    pub(super) fn large_icon_png(&self, pixels: &mut [u8], edge: usize) -> io::Result<Vec<u8>> {
        self.encode_pixels(pixels, edge, edge, 12 * 1024, None, true)
    }

    fn encode_pixels(
        &self,
        pixels: &mut [u8],
        width: usize,
        height: usize,
        budget: usize,
        jpeg_quality: Option<u32>,
        alpha: bool,
    ) -> io::Result<Vec<u8>> {
        let _startup = &self.0;
        if pixels.len() != width * height * 4 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bitmap = null_mut();
        // SAFETY: the bitmap borrows the aligned-by-stride BGRA buffer until it is disposed.
        check(unsafe {
            GdipCreateBitmapFromScan0(
                width as i32,
                height as i32,
                (width * 4) as i32,
                // Transparent icons use premultiplied ARGB, frames use RGB.
                if alpha { 0xe200b } else { 0x22009 },
                pixels.as_mut_ptr(),
                &mut bitmap,
            )
        })?;
        let bitmap = Bitmap(bitmap);
        // SAFETY: a null initial source creates an owned, empty IStream.
        let stream = Com::take(unsafe { SHCreateMemStream(null(), 0) })?;
        let encoder = guid(if jpeg_quality.is_none() {
            0x557cf4061a0411d39a730000f81ef32e
        } else {
            0x557cf4011a0411d39a730000f81ef32e
        });
        let params = jpeg_quality.as_ref().map(|quality| EncoderParameters {
            count: 1,
            values: [EncoderParameter {
                key: guid(0x1d5be4b5fa4a452d9cdd5db35105e7eb), // EncoderQuality
                count: 1,
                kind: 4, // EncoderParameterValueTypeLong
                value: quality,
            }],
        });
        // SAFETY: bitmap, stream, parameters and quality live through the synchronous save.
        // PNG (including icons) still receives a null parameter list.
        check(unsafe {
            GdipSaveImageToStream(
                bitmap.0,
                stream.raw(),
                &encoder,
                params.as_ref().map_or(null(), std::ptr::from_ref),
            )
        })?;
        let mut len = 0u64;
        // SAFETY: IStream::Seek is slot five, with a 64-bit offset and optional new position.
        super::check(
            unsafe { com!(stream.raw(), 5, (i64, u32, *mut u64) -> Hr, 0, 2, &mut len) },
            "Image size",
        )?;
        if len > budget as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // SAFETY: rewind the same IStream before reading its contents.
        super::check(
            unsafe { com!(stream.raw(), 5, (i64, u32, *mut u64) -> Hr, 0, 0, null_mut()) },
            "Image rewind",
        )?;
        let mut data = vec![0; len as usize];
        let mut read = 0;
        // SAFETY: ISequentialStream::Read writes at most the provided buffer length.
        super::check(
            unsafe {
                com!(stream.raw(), 3, (*mut c_void, u32, *mut u32) -> Hr, data.as_mut_ptr().cast(), len as u32, &mut read)
            },
            "Image read",
        )?;
        if u64::from(read) != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(data)
    }
}

#[test]
fn photographic_still_falls_back_at_same_resolution_before_resizing() {
    use RasterFormat::{Jpeg, Png};
    let mut state = 123u32;
    let surface = Surface {
        width: 128,
        height: 128,
        bgra: (0..128 * 128 * 4)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect(),
        sample_us: 0,
    };
    let encoder = JpegEncoder::new().unwrap();
    let (fine, _) = encoder
        .encode_raster(&surface, 128, 65536, &[Jpeg(94)])
        .unwrap();
    let coarse = encoder.encode(&surface, 128).unwrap();
    assert!(fine.len() > coarse.len());
    let (fallback, format) = encoder
        .encode_raster(&surface, 128, fine.len(), &[Png, Jpeg(94)])
        .unwrap();
    assert_eq!(format, Jpeg(94));
    assert_eq!(fallback, fine);
    assert_eq!(
        encoder
            .encode_raster(&surface, 128, 1, &[Png, Jpeg(94)])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
}
