//! H.264 for the screenshare pipeline: `VideoEncoder` uses the graphics card (`gpu_video.rs`) unless the person chose the
//! processor or the card cannot do it, and then the software encoder of the `openh264` crate, which turns RGBA
//! `VideoFrame`s (from the DisplayBackend) into Annex-B H.264 frames. Decode happens in the webview (WebCodecs); the
//! openh264 decoder is used here only in tests to prove the output is valid.

use crate::display::VideoFrame;
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod};
use openh264::OpenH264API;
use openh264::formats::{RgbaSliceU8, YUVBuffer};

/// One encoded H.264 frame.
pub struct EncodedFrame {
    /// Annex-B NAL byte stream (start codes; SPS/PPS inline before each IDR).
    pub data: Vec<u8>,
    /// True for an IDR/I keyframe — the frontend tags the WebCodecs chunk
    /// `'key'` vs `'delta'` from this.
    pub is_keyframe: bool,
    pub timestamp_ms: u64,
}

pub struct H264Encoder {
    enc: Encoder,
}

impl H264Encoder {
    /// Build an encoder for the given frame rate + bitrate. Keyframe every ~2 s
    /// (2×fps frames). `fps`/`bitrate_bps` are chosen by the user-facing quality
    /// settings.
    pub fn new(fps: u32, bitrate_bps: u32) -> Result<Self, String> {
        let fps = fps.clamp(1, 240);
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate_bps.max(100_000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            // ~2 seconds between keyframes at the chosen rate.
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps.saturating_mul(2).max(2)));
        let enc = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| format!("openh264 encoder init: {e}"))?;
        Ok(Self { enc })
    }

    /// Force the NEXT encoded frame to be an IDR keyframe (call once before the
    /// first frame so a fresh decoder can start; later phases call it again
    /// when a new viewer attaches).
    pub fn force_keyframe(&mut self) {
        self.enc.force_intra_frame();
    }

    /// Encode one RGBA frame. The encoder derives width/height from the frame.
    pub fn encode(&mut self, frame: &VideoFrame) -> Result<EncodedFrame, String> {
        let w = frame.width as usize;
        let h = frame.height as usize;
        // RgbaSliceU8 expects packed rows (stride == width*4). VideoFrame's
        // contract is packed RGBA8888; assert it so a padded frame fails loudly
        // rather than producing garbage.
        if frame.stride != w * 4 || frame.pixels.len() < h * w * 4 {
            return Err(format!(
                "frame not packed RGBA: stride={} expected={} pixels={} expected>={}",
                frame.stride, w * 4, frame.pixels.len(), h * w * 4
            ));
        }
        let src = RgbaSliceU8::new(&frame.pixels[..h * w * 4], (w, h));
        let yuv = YUVBuffer::from_rgb_source(src);
        let bitstream = self.enc.encode(&yuv).map_err(|e| format!("openh264 encode: {e}"))?;
        let is_keyframe = matches!(bitstream.frame_type(), FrameType::IDR | FrameType::I);
        Ok(EncodedFrame {
            data: bitstream.to_vec(),
            is_keyframe,
            timestamp_ms: frame.timestamp_ms,
        })
    }
}

/// Who compresses a shared picture (Settings > Voice).
#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    Gpu,
    Cpu,
}

/// What the sharing that goes on now really uses.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Running {
    pub by: Choice,
    /// The graphics card's encoder by name.
    pub name: String,
    /// Why it is the processor although the graphics card was chosen.
    pub instead: Option<String>,
}

static RUNNING: std::sync::Mutex<Option<Running>> = std::sync::Mutex::new(None);
pub fn running() -> Option<Running> { RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone() }

/// The kinds of the parts of an Annex-B stream: 7 and 8 are the headers a decoder starts with, 5 a key picture, 1 any other.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn nal_kinds(data: &[u8]) -> Vec<u8> {
    let mut kinds = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i..i + 3] == [0, 0, 1] { kinds.push(data[i + 3] & 31); i += 3; } else { i += 1; }
    }
    kinds
}

/// Compresses whatever comes: a picture on the graphics card there, one in normal memory with the processor. When the card
/// fails, at the start or later, it is told to stop (`GpuFrame::refuse`), and the pictures after that come in normal memory.
pub struct VideoEncoder {
    fps: u32,
    /// The most bits a second. How many it takes depends on the picture (`bits_for`).
    limit: u32,
    #[cfg(windows)]
    gpu: Option<crate::gpu_video::GpuEncoder>,
    cpu: Option<H264Encoder>,
    /// The size `cpu` was made for.
    cpu_size: (u32, u32),
    failed: Option<String>,
    /// Called when it is known who does it, and when that changes.
    pub tell: Box<dyn FnMut(&Running)>,
}

impl VideoEncoder {
    pub fn new(fps: u32, limit: u32) -> Self {
        Self { fps, limit, #[cfg(windows)] gpu: None, cpu: None, cpu_size: (0, 0), failed: None, tell: Box::new(|_| {}) }
    }

    /// A tenth of a bit for each pixel of the picture that is really sent, not of the largest allowed one; small ones get enough for letters.
    fn bits_for(&self, (w, h): (u32, u32)) -> u32 {
        (w as u64 * h as u64 * self.fps as u64 / 10).max(2_500_000).min(self.limit as u64) as u32
    }

    fn say(&mut self, by: Choice, name: String) {
        let now = Running { by, name, instead: self.failed.clone() };
        let mut r = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if r.as_ref() == Some(&now) { return; }
        *r = Some(now.clone());
        drop(r);
        (self.tell)(&now);
    }

    /// None or more pictures: some cards give one back only when the next comes in.
    pub fn encode(&mut self, frame: &VideoFrame, key: bool) -> Result<Vec<EncodedFrame>, String> {
        #[cfg(windows)]
        if let Some(g) = &frame.gpu {
            // After it stopped, the last ones that were on their way, and a still screen that delivers no other.
            if self.failed.is_some() { return self.on_processor(&g.read(frame.timestamp_ms)?, key); }
            return match self.on_card(g, frame.timestamp_ms, key) {
                Ok(all) => Ok(all),
                Err(e) => {
                    g.refuse();
                    self.gpu = None;
                    eprintln!("[screenshare] the graphics card stopped, the processor goes on: {e}");
                    self.failed = Some(e);
                    self.on_processor(&g.read(frame.timestamp_ms)?, true)
                }
            };
        }
        self.on_processor(frame, key)
    }

    fn on_processor(&mut self, frame: &VideoFrame, key: bool) -> Result<Vec<EncodedFrame>, String> {
        // openh264 takes no more than this, either way up.
        let (mw, mh) = if frame.width >= frame.height { (3840, 2160) } else { (2160, 3840) };
        let small;
        let frame = if frame.width > mw || frame.height > mh {
            let (w, h) = crate::display::fit_dims(frame.width, frame.height, mw, mh);
            small = crate::display::downscale(frame, w & !1, h & !1);
            &small
        } else { frame };
        let size = (frame.width, frame.height);
        if self.cpu.is_some() && self.bits_for(self.cpu_size) != self.bits_for(size) { self.cpu = None; }
        // The capture may have found out that the card cannot do it, before any picture came.
        let fresh = self.cpu.is_none();
        if fresh {
            self.cpu = Some(H264Encoder::new(self.fps, self.bits_for(size))?);
            self.cpu_size = size;
            #[cfg(windows)]
            { if self.failed.is_none() { self.failed = frame_refused(); } }
        }
        let cpu = self.cpu.as_mut().expect("just made");
        if key || fresh { cpu.force_keyframe(); }
        let out = cpu.encode(frame)?;
        self.say(Choice::Cpu, String::new());
        // Too much moved for the bitrate, and it skipped this one: there is nothing to send.
        Ok(if out.data.is_empty() { Vec::new() } else { vec![out] })
    }

    #[cfg(windows)]
    fn on_card(&mut self, g: &crate::display::GpuFrame, timestamp_ms: u64, key: bool) -> Result<Vec<EncodedFrame>, String> {
        let fresh = !self.gpu.as_ref().is_some_and(|e| e.fits(g));
        if fresh {
            self.gpu = None; // before the new one: some cards allow only a few at once
            self.gpu = Some(crate::gpu_video::GpuEncoder::new(g, self.fps, self.bits_for((g.width, g.height)))?);
        }
        let e = self.gpu.as_mut().expect("just made");
        let all = e.encode(g, timestamp_ms, key || fresh)?;
        let name = e.name.clone();
        if !all.is_empty() { self.say(Choice::Gpu, name); }
        Ok(all)
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
        #[cfg(windows)]
        { *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = None; }
    }
}

/// Why the capture could not leave its pictures on the graphics card.
#[cfg(windows)]
pub static REFUSED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
#[cfg(windows)]
fn frame_refused() -> Option<String> { REFUSED.lock().unwrap_or_else(|e| e.into_inner()).clone() }

#[cfg(test)]
mod tests {
    use super::*;

    /// A packed RGBA test frame with a simple gradient (gives the encoder real
    /// content, not a flat color that could degenerate).
    fn gradient_frame(w: u32, h: u32, t: u64) -> VideoFrame {
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                pixels[i] = (x.wrapping_add(t as u32) % 256) as u8;
                pixels[i + 1] = (y % 256) as u8;
                pixels[i + 2] = ((x + y) % 256) as u8;
                pixels[i + 3] = 255;
            }
        }
        VideoFrame { width: w, height: h, stride: (w * 4) as usize, pixels, timestamp_ms: t, gpu: None }
    }

    #[test]
    fn first_forced_frame_is_keyframe_and_nonempty() {
        let mut enc = H264Encoder::new(30, 3_000_000).unwrap();
        enc.force_keyframe();
        let out = enc.encode(&gradient_frame(320, 240, 0)).unwrap();
        assert!(out.is_keyframe, "first forced frame must be a keyframe");
        assert!(!out.data.is_empty(), "encoded data must be non-empty");
        // Annex-B start code at the front.
        assert_eq!(&out.data[..4], &[0x00, 0x00, 0x00, 0x01], "expected Annex-B start code");
    }

    #[test]
    fn the_parts_of_a_stream_are_found() {
        assert_eq!(nal_kinds(&[0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 1, 2]), [7, 8, 5]);
        assert_eq!(nal_kinds(&[0, 0, 1, 0x41]), [1]);
        assert!(nal_kinds(&[0, 0, 1]).is_empty());
        let mut e = VideoEncoder::new(30, 1_000_000);
        let out = e.encode(&gradient_frame(320, 240, 0), true).unwrap();
        assert_eq!(nal_kinds(&out[0].data)[..2], [7, 8]);
        assert_eq!(running().unwrap().by, Choice::Cpu);
    }

    #[test]
    fn a_very_wide_screen_is_shrunk_to_what_the_encoder_takes() {
        let mut e = VideoEncoder::new(30, 8_000_000);
        for (w, h) in [(5120, 1440), (1440, 5120)] {
            let out = e.encode(&gradient_frame(w, h, 0), true).unwrap();
            assert!(out[0].is_keyframe, "{w}x{h}");
        }
    }

    #[test]
    fn rejects_unpacked_frame() {
        let mut enc = H264Encoder::new(30, 3_000_000).unwrap();
        let mut f = gradient_frame(16, 16, 0);
        f.stride = 999; // not width*4
        assert!(enc.encode(&f).is_err());
    }

    #[test]
    fn encoder_output_decodes_back_with_openh264() {
        // Proves the encoder emits valid H.264 a real decoder can consume.
        use openh264::decoder::Decoder;
        use openh264::formats::YUVSource;
        use openh264::nal_units;

        let mut enc = H264Encoder::new(30, 3_000_000).unwrap();
        let mut dec = Decoder::new().unwrap();
        enc.force_keyframe();

        let mut decoded_any = false;
        for t in 0..5u64 {
            let out = enc.encode(&gradient_frame(320, 240, t)).unwrap();
            for nal in nal_units(&out.data) {
                if let Ok(Some(yuv)) = dec.decode(nal) {
                    let (dw, dh) = yuv.dimensions();
                    assert_eq!((dw, dh), (320, 240), "decoded dims must match");
                    decoded_any = true;
                }
            }
        }
        assert!(decoded_any, "openh264 decoder must decode at least one frame from the encoder output");
    }
}
