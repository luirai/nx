use nx_media::Tier;
use nx_vault::json::Json;

pub(super) const FRAME_BYTES: usize = 1536 * 1024;
pub(super) const CHUNK_BYTES: usize = 48 * 1024;
const REGION_UNITS: usize = 10_000;
pub(super) const SCROLL_INTERVAL_US: u64 = 1_000_000 / 30;
pub(super) const STILL_DELAY_US: u64 = 105_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    physical: [usize; 2],
    preset: Preset,
    region: Option<[usize; 4]>,
    pub(super) still_jpeg: bool,
    pub(super) revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Preset {
    Smooth,
    Auto,
    Hd,
}

impl Viewport {
    pub(super) fn parse(value: &Json) -> Option<Self> {
        let number = |name, min, max| {
            value
                .get(name)?
                .as_i64()
                .filter(|n| (min..=max).contains(n))
        };
        let w = number("cssWidth", 1, 4096)? as usize;
        let h = number("cssHeight", 1, 4096)? as usize;
        let dpr = number("dpr", 25, 800)? as usize;
        let zoom = number("zoom", 100, 600)?;
        let revision = number("revision", 1, 9_007_199_254_740_991)?;
        let preset = match value.str_at("preset")? {
            "smooth" => Preset::Smooth,
            "auto" => Preset::Auto,
            "hd" => Preset::Hd,
            _ => return None,
        };
        let region = if zoom > 105 {
            let Json::Array(items) = value.get("roi")? else {
                return None;
            };
            let mut region = [0; 4];
            if items.len() != region.len() {
                return None;
            }
            for (dest, source) in region.iter_mut().zip(items) {
                *dest = usize::try_from(source.as_i64()?).ok()?.min(REGION_UNITS);
            }
            let [l, t, r, b] = region;
            if l >= r || t >= b {
                return None;
            }
            Some(region)
        } else {
            None
        };
        // The canvas is rounded once, after multiplying fractional CSS pixels
        // by DPR. Rounding CSS first can force a second, nearly 1:1 resample
        // on the phone, visibly softening small lettering.
        let mut physical = [w, h].map(|n| ((n * dpr + 50) / 100).clamp(1, 3072));
        if let Some([Json::Int(pw), Json::Int(ph)]) = value.get("physical").and_then(Json::as_array)
        {
            let precise = [*pw, *ph];
            let valid = precise
                .iter()
                .zip(physical)
                .zip([w, h])
                .all(|((&n, estimated), css)| {
                    // At most half a CSS px and half a DPR hundredth of rounding.
                    let tolerance = (css + dpr).div_ceil(200) + 1;
                    (1..=3072).contains(&n) && (n as usize).abs_diff(estimated) <= tolerance
                });
            if valid {
                physical = precise.map(|n| n as usize);
            }
        }
        Some(Self {
            physical,
            preset,
            region,
            still_jpeg: value.bool_at("stillJpeg") == Some(true),
            revision,
        })
    }

    pub(super) fn crop(self, [w, h]: [usize; 2]) -> Option<[usize; 4]> {
        let [l, t, r, b] = self.region?;
        let left = l * w / REGION_UNITS;
        let top = t * h / REGION_UNITS;
        Some([
            left,
            top,
            (r * w).div_ceil(REGION_UNITS) - left,
            (b * h).div_ceil(REGION_UNITS) - top,
        ])
    }

    pub(super) fn plan(self, tier: Tier, video: bool) -> (usize, u32, u64) {
        let (edge, rate, fps) = match (self.preset, tier) {
            (Preset::Smooth, Tier::Low) => (1024, 1_500_000, 10),
            (Preset::Smooth, Tier::Medium) => (1200, 2_200_000, 14),
            (Preset::Smooth, Tier::High) => (1280, 2_700_000, 18),
            (Preset::Auto, Tier::Low) => (1280, 3_000_000, 14),
            (Preset::Auto, Tier::Medium) => (1728, 5_800_000, 22),
            (Preset::Auto, Tier::High) => (1920, 7_500_000, 27),
            (Preset::Hd, Tier::Low) => (1600, 5_000_000, 12),
            (Preset::Hd, Tier::Medium) => (1760, 6_500_000, 24),
            (Preset::Hd, Tier::High) => (1920, 8_000_000, 30),
        };
        (edge, rate, 1_000_000 / if video { fps } else { 10 })
    }

    // Keep the MFT configuration stable during interaction. Changing its
    // dimensions or bitrate on each wheel burst would force a new keyframe.
    pub(super) fn interval(self, tier: Tier, video: bool, scrolling: bool) -> u64 {
        match (scrolling, tier, video) {
            (true, Tier::Medium | Tier::High, _) => SCROLL_INTERVAL_US,
            (true, Tier::Low, false) => 1_000_000 / 12,
            _ => self.plan(tier, video).2,
        }
    }

    pub(super) fn fit(self, [w, h]: [usize; 2], edge: usize) -> usize {
        let largest = w.max(h);
        let [pw, ph] = self.physical;
        if (w * ph).abs_diff(h * pw) <= largest {
            return largest.min(edge).min(if w >= h { pw } else { ph });
        }
        largest
            .min(edge)
            .min((largest * self.physical[0]).div_ceil(w))
            .min((largest * self.physical[1]).div_ceil(h))
            .max(1)
    }

    // The phone reports the *visible* physical size. Motion frames cover the
    // whole window, even while pinched in. Derive their sampling density from
    // the visible source rectangle. Bucket zoom changes to avoid a new IDR
    // every time a rounded CSS dimension or pan changes by a pixel.
    pub(super) fn motion_edge(self, size: [usize; 2], cap: usize) -> usize {
        let Some([_, _, w, h]) = self.crop(size) else {
            return self.fit(size, cap);
        };
        let largest = size[0].max(size[1]);
        let wanted = (largest * self.physical[0])
            .div_ceil(w)
            .min((largest * self.physical[1]).div_ceil(h));
        (wanted.div_ceil(64) * 64).min(cap).min(largest)
    }

    pub(super) fn still_edge(self, size: [usize; 2], tier: Tier) -> usize {
        let cap = match (self.preset, tier) {
            (Preset::Smooth, _) | (_, Tier::Low) => self.plan(tier, false).0,
            (_, Tier::Medium) => 1920,
            (_, Tier::High) => 2304,
        };
        self.fit(size, cap)
    }

    // Protect the interactive path: a single photographic motion frame
    // should not occupy the entire fragmented-frame allowance.
    pub(super) fn motion_jpeg(self, tier: Tier) -> (u32, usize) {
        match (self.preset, tier) {
            (Preset::Smooth, _) | (_, Tier::Low) => (78, 192 * 1024),
            (_, Tier::Medium) => (88, 320 * 1024),
            (_, Tier::High) => (92, 512 * 1024),
        }
    }

    // JPEG fallback sends independently decodable images. Limit each moving
    // image to two chunks including headers. The still path retains its ROI
    // and larger budget once the last wheel event has settled.
    pub(super) fn scrolling_jpeg(self, tier: Tier) -> (usize, u32, usize) {
        let (edge, quality, chunks) = match (self.preset, tier) {
            (_, Tier::Low) | (Preset::Smooth, _) => (832, 76, 1),
            (_, Tier::Medium) => (1088, 84, 2),
            (_, Tier::High) => (1280, 88, 2),
        };
        (edge, quality, chunks * CHUNK_BYTES - 4096)
    }
}

#[derive(Default)]
pub(super) struct Stillness {
    last: Option<(u64, i64)>,
    since: u64,
    after_scroll: bool,
}

impl Stillness {
    pub(super) fn scrolling(&mut self) {
        self.last = None;
        self.after_scroll = true;
    }

    pub(super) fn ready(&mut self, digest: u64, revision: i64, sample: u64, now: u64) -> bool {
        if self.last != Some((digest, revision)) {
            self.last = Some((digest, revision));
            // A retained capture has already been quiet since its sample time.
            self.since = if std::mem::take(&mut self.after_scroll) {
                sample.min(now)
            } else {
                now
            };
        }
        now.saturating_sub(self.since) >= STILL_DELAY_US
    }
}

pub(super) struct Fragments {
    pub(super) payload: Vec<u8>,
    pub(super) index: usize,
}

impl Fragments {
    pub(super) fn chunk(
        &self,
        media_epoch: u64,
        capture_epoch: u64,
        frame_id: u64,
    ) -> (Vec<u8>, bool) {
        let start = self.index * CHUNK_BYTES;
        let end = (start + CHUNK_BYTES).min(self.payload.len());
        let mut packet = Vec::with_capacity(34 + end - start);
        packet.extend_from_slice(b"NXF1");
        for value in [media_epoch, capture_epoch, frame_id] {
            packet.extend_from_slice(&value.to_be_bytes());
        }
        packet.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        packet.extend_from_slice(&(self.index as u16).to_be_bytes());
        packet.extend_from_slice(&self.payload[start..end]);
        (packet, end == self.payload.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dpr_fit_and_roi_round_outward() {
        let view = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":350,"dpr":300,"zoom":200,"roi":[1250,0,8750,9999],"revision":1,"preset":"hd"}"#).unwrap()).unwrap();
        assert_eq!(view.fit([3840, 2160], view.plan(Tier::High, true).0), 1170);
        assert_eq!(view.fit([320, 240], 1920), 320);
        assert_eq!(view.crop([1921, 1081]), Some([240, 0, 1441, 1081]));
        assert_eq!(view.plan(Tier::High, false).2, 100_000);
        assert_eq!(
            Viewport {
                preset: Preset::Smooth,
                ..view
            }
            .plan(Tier::High, true),
            (1280, 2_700_000, 55_555)
        );
        assert_eq!(
            Viewport {
                preset: Preset::Auto,
                ..view
            }
            .plan(Tier::Medium, true),
            (1728, 5_800_000, 45_454)
        );
        assert_eq!(view.plan(Tier::High, true), (1920, 8_000_000, 33_333));
    }
    #[test]
    fn zoom_samples_visible_pixels_without_upscaling_or_exceeding_decoder() {
        let mut view = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":220,"dpr":300,"zoom":100,"revision":1,"preset":"auto"}"#).unwrap()).unwrap();
        assert!(!view.still_jpeg);
        assert_eq!(view.plan(Tier::High, true), (1920, 7_500_000, 37_037));
        assert_eq!(view.motion_edge([3840, 2160], 1920), 1170);
        view.region = Some([2500, 2500, 7500, 7500]);
        assert_eq!(view.motion_edge([3840, 2160], 1920), 1920);
        assert_eq!(view.motion_edge([3840, 2160], 1280), 1280);
        assert_eq!(view.motion_edge([1024, 576], 1920), 1024);
        assert_eq!(view.still_edge([1920, 1080], Tier::High), 1170);
    }

    #[test]
    fn actual_phone_canvas_prevents_resampling_a_rounded_css_dimension() {
        let mut request = Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":219,"dpr":300,"physical":[1170,658],"zoom":100,"revision":1,"preset":"auto"}"#).unwrap();
        let view = Viewport::parse(&request).unwrap();
        assert_eq!(view.physical, [1170, 658]);
        assert_eq!(view.still_edge([1920, 1080], Tier::Medium), 1170);
        request.set(
            "physical",
            Json::Array(vec![Json::Int(-1), Json::Int(4000)]),
        );
        assert_eq!(Viewport::parse(&request).unwrap().physical, [1170, 657]);
    }

    #[test]
    fn still_detail_respects_network_and_motion_budget() {
        let view = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":960,"cssHeight":540,"dpr":300,"zoom":100,"stillJpeg":true,"revision":1,"preset":"auto"}"#).unwrap()).unwrap();
        assert!(view.still_jpeg);
        assert_eq!(view.still_edge([3840, 2160], Tier::High), 2304);
        assert_eq!(view.still_edge([3840, 2160], Tier::Medium), 1920);
        assert_eq!(view.still_edge([3840, 2160], Tier::Low), 1280);
        assert_eq!(view.motion_jpeg(Tier::Low), (78, 192 * 1024));
        assert!(view.motion_jpeg(Tier::High).1 < FRAME_BYTES);
    }
    #[test]
    fn scrolling_targets_thirty_hz_with_congested_rates_and_jpeg_bytes_bounded() {
        let view = Viewport::parse(&Json::parse_bytes(br#"{"cssWidth":390,"cssHeight":220,"dpr":300,"zoom":100,"revision":1,"preset":"auto"}"#).unwrap()).unwrap();
        for video in [true, false] {
            for tier in [Tier::High, Tier::Medium] {
                assert_eq!(view.interval(tier, video, true), 33_333);
                assert_eq!(view.interval(tier, video, false), view.plan(tier, video).2);
            }
            assert_eq!(
                view.interval(Tier::Low, video, true),
                if video {
                    view.plan(Tier::Low, true).2
                } else {
                    83_333
                }
            );
        }
        assert_eq!(
            view.scrolling_jpeg(Tier::High),
            (1280, 88, CHUNK_BYTES * 2 - 4096)
        );
        assert!(view.scrolling_jpeg(Tier::Low).2 < CHUNK_BYTES);
        assert_eq!(view.still_edge([3840, 2160], Tier::High), 1170);
    }

    #[test]
    fn new_motion_or_view_restarts_still_timer() {
        let mut state = Stillness::default();
        assert!(!state.ready(2, 1, 0, 0));
        assert!(!state.ready(2, 1, 0, 104_999));
        assert!(state.ready(2, 1, 0, 105_000));
        assert!(!state.ready(2, 2, 0, 106_000));
        assert!(!state.ready(3, 2, 150_000, 211_000));
        state.scrolling();
        assert!(!state.ready(4, 2, 250_000, 354_999));
        assert!(state.ready(4, 2, 250_000, 355_000));
        state.scrolling();
        assert!(!state.ready(4, 2, 400_000, 400_000));
    }
    #[test]
    fn frame_above_legacy_limit_has_bounded_records() {
        let data: Vec<u8> = (0..FRAME_BYTES).map(|n| (n % 251) as u8).collect();
        let mut fragments = Fragments {
            payload: data.clone(),
            index: 0,
        };
        let mut assembled = Vec::new();
        loop {
            let (chunk, last) = fragments.chunk(20, 35, 7);
            assert!(chunk.len() <= CHUNK_BYTES + 34);
            assert_eq!(&chunk[..4], b"NXF1");
            assert_eq!(&chunk[4..12], &20u64.to_be_bytes());
            assembled.extend_from_slice(&chunk[34..]);
            if last {
                break;
            }
            fragments.index += 1;
        }
        assert_eq!(assembled, data);
    }
}
