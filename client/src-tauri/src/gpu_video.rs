//! Shrinking and compressing a shared picture on the graphics card (docs/modules/screen-video.md). Windows only.
//!
//! The captured picture is a texture and stays one: `Shrinker` scales it and turns it into NV12 with the card's video
//! processor, `GpuEncoder` hands it to the card's H.264 encoder (NVIDIA, AMD and Intel all offer theirs through Media
//! Foundation). Only the finished stream, a few kilobytes a picture, comes into normal memory.
//! Anything that fails here is an `Err`, and the caller goes on with the processor (`video_encoder.rs`).
#![cfg(windows)]

use crate::video_encoder::EncodedFrame;
use std::mem::ManuallyDrop;
use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc};
use std::time::{Duration, Instant};
use windows_062::core::{Interface, BOOL, GUID, HRESULT, PCSTR};
use windows_062::Win32::Foundation::RECT;
use windows_062::Win32::Graphics::Direct3D11::*;
use windows_062::Win32::Graphics::Dxgi::Common::*;
use windows_062::Win32::Media::MediaFoundation::*;
use windows_062::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows_062::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
use windows_062::Win32::System::Variant::VARIANT;

type R<T> = Result<T, String>;
trait Say<T> { fn say(self, what: &str) -> R<T>; }
impl<T> Say<T> for windows_062::core::Result<T> {
    fn say(self, what: &str) -> R<T> { self.map_err(|e| format!("{what}: {e}")) }
}

/// A picture that is still on the graphics card, already in the size and colours the encoder wants.
pub struct GpuFrame {
    texture: Arc<Slot>,
    device: ID3D11Device,
    pub width: u32,
    pub height: u32,
    /// Set when the card cannot compress it: from then on the capture hands over ordinary pictures.
    refused: Arc<AtomicBool>,
}
struct Slot(ID3D11Texture2D);
// The device is set to protect itself when several threads use it (`Shrinker::new`).
unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}
unsafe impl Send for Slot {}
unsafe impl Sync for Slot {}

impl GpuFrame {
    pub fn refuse(&self) { self.refused.store(true, Relaxed); }
    /// Into normal memory, for the processor. Slow, and only needed when the card has just given up.
    pub fn read(&self, timestamp_ms: u64) -> R<crate::display::VideoFrame> {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut pixels = vec![255u8; w * h * 4];
        unsafe {
            let context = self.device.GetImmediateContext().say("context")?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            self.texture.0.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut t = None;
            self.device.CreateTexture2D(&d, None, Some(&mut t)).say("copy")?;
            let t = t.ok_or("copy")?;
            context.CopyResource(&t, &self.texture.0);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m)).say("copy")?;
            let pitch = m.RowPitch as usize;
            let nv12 = std::slice::from_raw_parts(m.pData as *const u8, pitch * h * 3 / 2);
            for y in 0..h {
                for x in 0..w {
                    let c = pitch * h + y / 2 * pitch + x / 2 * 2;
                    let (l, u, v) = ((nv12[y * pitch + x] as f32 - 16.0) * 1.1644, nv12[c] as f32 - 128.0, nv12[c + 1] as f32 - 128.0);
                    let i = (y * w + x) * 4;
                    pixels[i] = (l + 1.7927 * v) as u8; // `as` stops at 0 and 255
                    pixels[i + 1] = (l - 0.2132 * u - 0.5329 * v) as u8;
                    pixels[i + 2] = (l + 2.1124 * u) as u8;
                }
            }
            context.Unmap(&t, 0);
        }
        Ok(crate::display::VideoFrame { width: self.width, height: self.height, stride: w * 4, pixels, timestamp_ms, gpu: None })
    }

    pub fn again(&self) -> GpuFrame {
        GpuFrame { texture: self.texture.clone(), device: self.device.clone(), refused: self.refused.clone(), ..*self }
    }
}

/// Scales captured textures and turns them into NV12. For one size in and one size out.
pub struct Shrinker {
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    parts: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    slots: Vec<(Arc<Slot>, ID3D11VideoProcessorOutputView)>,
    pub from: (u32, u32),
    pub to: (u32, u32),
}
unsafe impl Send for Shrinker {}

/// Cards compress H.264 up to this many pixels a side; a very wide screen is shrunk to it.
pub const LARGEST: u32 = 4096;

/// Pictures that can be on their way at once: waiting for the encoder, in it, and the last one kept for a new viewer.
const SLOTS: usize = 8;

impl Shrinker {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, from: (u32, u32), to: (u32, u32), fps: u32) -> R<Self> {
        unsafe {
            if let Ok(m) = context.cast::<ID3D11Multithread>() { let _ = m.SetMultithreadProtected(true); }
            let video: ID3D11VideoDevice = device.cast().say("no video device")?;
            let context: ID3D11VideoContext = context.cast().say("no video context")?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let parts = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate, InputWidth: from.0, InputHeight: from.1,
                OutputFrameRate: rate, OutputWidth: to.0, OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            }).say("video processor")?;
            let processor = video.CreateVideoProcessor(&parts, 0).say("video processor")?;
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // No "improvements" by the driver: the picture as it is.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let c1: ID3D11VideoContext1 = context.cast().say("video context 1")?;
            c1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            c1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            let mut slots = Vec::new();
            for _ in 0..SLOTS {
                let mut t = None;
                device.CreateTexture2D(&D3D11_TEXTURE2D_DESC {
                    Width: to.0, Height: to.1, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32, CPUAccessFlags: 0, MiscFlags: 0,
                }, None, Some(&mut t)).say("NV12 texture")?;
                let t = t.ok_or("NV12 texture")?;
                let mut view = None;
                video.CreateVideoProcessorOutputView(&t, &parts, &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, Anonymous: Default::default(),
                }, Some(&mut view)).say("output view")?;
                slots.push((Arc::new(Slot(t)), view.ok_or("output view")?));
            }
            Ok(Self { device: device.clone(), video, context, parts, processor, slots, from, to })
        }
    }

    /// None: every slot is still on its way, so the encoder is behind and this picture is left out.
    pub fn shrink(&mut self, picture: &ID3D11Texture2D, refused: &Arc<AtomicBool>) -> R<Option<GpuFrame>> {
        let Some((slot, out)) = self.slots.iter().find(|(s, _)| Arc::strong_count(s) == 1) else { return Ok(None) };
        unsafe {
            let mut view = None;
            self.video.CreateVideoProcessorInputView(picture, &self.parts, &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, Anonymous: Default::default(),
            }, Some(&mut view)).say("input view")?;
            // The texture can be larger than the window in it.
            let src = RECT { left: 0, top: 0, right: self.from.0 as i32, bottom: self.from.1 as i32 };
            self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&src));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: BOOL(1), pInputSurface: ManuallyDrop::new(view), ..Default::default() };
            let r = self.context.VideoProcessorBlt(&self.processor, out, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r.say("scaling")?;
        }
        Ok(Some(GpuFrame { texture: slot.clone(), device: self.device.clone(), width: self.to.0, height: self.to.1, refused: refused.clone() }))
    }
}

/// The functions of mfplat.dll. Looked up when needed: Windows "N" comes without it, and a program that names it does not even start there.
struct Mf {
    enum_ex: unsafe extern "system" fn(GUID, u32, *const MFT_REGISTER_TYPE_INFO, *const MFT_REGISTER_TYPE_INFO, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT,
    manager: unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT,
    surface: unsafe extern "system" fn(*const GUID, *mut core::ffi::c_void, u32, BOOL, *mut Option<IMFMediaBuffer>) -> HRESULT,
    sample: unsafe extern "system" fn(*mut Option<IMFSample>) -> HRESULT,
    media_type: unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT,
}

impl Mf {
    fn load() -> R<Mf> {
        unsafe {
            let dll = LoadLibraryA(PCSTR(b"mfplat.dll\0".as_ptr())).say("this Windows has no media support")?;
            macro_rules! f { ($n:literal) => { std::mem::transmute(GetProcAddress(dll, PCSTR(concat!($n, "\0").as_ptr())).ok_or($n)?) } }
            let start: unsafe extern "system" fn(u32, u32) -> HRESULT = f!("MFStartup");
            start(MF_VERSION, MFSTARTUP_LITE).ok().say("MFStartup")?;
            Ok(Mf { enum_ex: f!("MFTEnumEx"), manager: f!("MFCreateDXGIDeviceManager"), surface: f!("MFCreateDXGISurfaceBuffer"), sample: f!("MFCreateSample"), media_type: f!("MFCreateMediaType") })
        }
    }
    fn new_type(&self) -> R<IMFMediaType> {
        let mut t = None;
        unsafe { (self.media_type)(&mut t).ok().say("media type")?; }
        t.ok_or("media type".into())
    }
}

pub struct GpuEncoder {
    mf: Mf,
    mft: IMFTransform,
    codec: ICodecAPI,
    events: IMFMediaEventGenerator,
    activate: IMFActivate,
    _manager: IMFDXGIDeviceManager,
    pub name: String,
    pub size: (u32, u32),
    fps: u32,
    device: ID3D11Device,
    /// SPS and PPS, for cards that do not put them before every key picture.
    header: Vec<u8>,
    wants: u32,
    ready: u32,
    /// This card gives a picture back only when the next one comes in.
    late: bool,
    n: u64,
    /// Handed over and not back yet, with their times.
    inside: std::collections::VecDeque<(GpuFrame, u64)>,
}

impl GpuEncoder {
    /// On the thread that will use it.
    pub fn new(first: &GpuFrame, fps: u32, bitrate: u32) -> R<Self> {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let mut why = String::from("this graphics card has no H.264 encoder");
        for a in Self::cards(&Mf::load()?)? {
            match Self::with(a, first, fps.clamp(1, 240), bitrate) { Ok(e) => return Ok(e), Err(e) => why = e }
        }
        Err(why)
    }

    fn cards(mf: &Mf) -> R<Vec<IMFActivate>> {
        let of = |t| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: t };
        let (input, output) = (of(MFVideoFormat_NV12), of(MFVideoFormat_H264));
        let (mut list, mut n) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
        unsafe {
            (mf.enum_ex)(MFT_CATEGORY_VIDEO_ENCODER, (MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0) as u32, &input, &output, &mut list, &mut n).ok().say("looking for encoders")?;
            let all = (0..n as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
            CoTaskMemFree(Some(list as _));
            Ok(all)
        }
    }

    fn with(activate: IMFActivate, first: &GpuFrame, fps: u32, bitrate: u32) -> R<Self> {
        let mf = Mf::load()?;
        unsafe {
            let mut text = [0u16; 128];
            let name = activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut text, None).map(|_| String::from_utf16_lossy(&text).trim_end_matches('\0').to_string()).unwrap_or_default();
            let mft: IMFTransform = activate.ActivateObject().say(&format!("starting {name}"))?;
            let about = mft.GetAttributes().say("attributes")?;
            if about.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 { return Err(format!("{name} does not take pictures from the card")); }
            about.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).say("unlock")?;
            let _ = about.SetUINT32(&MF_LOW_LATENCY, 1);
            let (mut token, mut manager) = (0, None);
            (mf.manager)(&mut token, &mut manager).ok().say("device manager")?;
            let manager = manager.ok_or("device manager")?;
            manager.ResetDevice(&first.device, token).say("device manager")?;
            // An encoder of another card than the one that draws the screen says no here.
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize).say(&format!("{name} and this screen's graphics card"))?;

            let codec: ICodecAPI = mft.cast().say("codec settings")?;
            let set = |k: &GUID, v: VARIANT| codec.SetValue(k, &v);
            // Not every card knows all of these; what has to be right is looked at in the stream.
            let _ = set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
            let _ = set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate));
            let _ = set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps * 2));
            let _ = set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
            let _ = set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));

            let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
            let describe = |t: &IMFMediaType, sub: &GUID| -> windows_062::core::Result<()> {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(first.width, first.height))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
            };
            let out = mf.new_type()?;
            describe(&out, &MFVideoFormat_H264).say("output type")?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).say("output type")?;
            // The one profile that every Farder asks its decoder for (ScreenShareStage.tsx).
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32).say("output type")?;
            mft.SetOutputType(0, &out, 0).say(&format!("{name}, {}x{}", first.width, first.height))?;
            let input = mf.new_type()?;
            describe(&input, &MFVideoFormat_NV12).say("input type")?;
            mft.SetInputType(0, &input, 0).say(&format!("{name}, input"))?;
            let events: IMFMediaEventGenerator = mft.cast().say("events")?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).say("begin")?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).say("begin")?;
            let mut e = Self {
                mf, mft, codec, events, activate, _manager: manager, name, size: (first.width, first.height), fps, device: first.device.clone(),
                header: Vec::new(), wants: 0, ready: 0, late: false, n: 0, inside: Default::default(),
            };
            e.read_header();
            Ok(e)
        }
    }

    /// Is this frame for this encoder, or was the window resized (or is it another card)?
    pub fn fits(&self, f: &GpuFrame) -> bool {
        self.size == (f.width, f.height) && self.device == f.device
    }

    fn read_header(&mut self) {
        unsafe {
            let Ok(t) = self.mft.GetOutputCurrentType(0) else { return };
            let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return };
            let mut b = vec![0u8; n as usize];
            if t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut b, None).is_ok() { self.header = b; }
        }
    }

    /// Takes in what the encoder said, without waiting.
    fn look(&mut self) -> R<()> {
        loop {
            match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => {
                    let kind = unsafe { e.GetType() }.say("event")?;
                    if kind == METransformNeedInput.0 as u32 { self.wants += 1 }
                    else if kind == METransformHaveOutput.0 as u32 { self.ready += 1 }
                    else if kind == MEError.0 as u32 { return Err(format!("{} stopped", self.name)); }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(format!("{}: {e}", self.name)),
            }
        }
    }

    fn wait(&mut self, longest: Duration, mut done: impl FnMut(&Self) -> bool) -> R<bool> {
        let end = Instant::now() + longest;
        loop {
            self.look()?;
            if done(self) { return Ok(true); }
            if Instant::now() > end { return Ok(false); }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn encode(&mut self, frame: &GpuFrame, timestamp_ms: u64, key: bool) -> R<Vec<EncodedFrame>> {
        if !self.wait(Duration::from_millis(500), |s| s.wants > 0)? { return Err(format!("{} does not answer", self.name)); }
        unsafe {
            if key { self.codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)).say("key picture")?; }
            let mut buffer = None;
            (self.mf.surface)(&ID3D11Texture2D::IID, frame.texture.0.as_raw(), 0, BOOL(0), &mut buffer).ok().say("picture")?;
            let buffer = buffer.ok_or("picture")?;
            if let Ok(n) = buffer.cast::<IMF2DBuffer>().and_then(|b| b.GetContiguousLength()) { let _ = buffer.SetCurrentLength(n); }
            let mut sample = None;
            (self.mf.sample)(&mut sample).ok().say("sample")?;
            let sample = sample.ok_or("sample")?;
            sample.AddBuffer(&buffer).say("sample")?;
            // Evenly spaced times: the bitrate is shared out by them.
            let each = 10_000_000 / self.fps as i64;
            sample.SetSampleTime(self.n as i64 * each).say("sample")?;
            sample.SetSampleDuration(each).say("sample")?;
            self.mft.ProcessInput(0, &sample, 0).say(&self.name)?;
        }
        self.n += 1;
        self.wants -= 1;
        self.inside.push_back((frame.again(), timestamp_ms));
        if !self.late && !self.wait(Duration::from_millis(300), |s| s.ready > 0)? { self.late = true; }
        if self.late && self.inside.len() > SLOTS / 2 { return Err(format!("{} gives nothing back", self.name)); }
        self.look()?;
        let mut out = Vec::new();
        while self.ready > 0 {
            self.ready -= 1;
            if let Some(data) = self.take()? {
                let (_, ts) = self.inside.pop_front().ok_or("more pictures out than in")?;
                out.push(self.finished(data, ts));
            }
        }
        Ok(out)
    }

    fn take(&mut self) -> R<Option<Vec<u8>>> {
        unsafe {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut out, &mut status);
            let sample = ManuallyDrop::take(&mut out[0].pSample);
            drop(ManuallyDrop::take(&mut out[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(0, 0).say("new output type")?;
                    self.mft.SetOutputType(0, &t, 0).say("new output type")?;
                    self.read_header();
                    return Ok(None);
                }
                Err(e) => return Err(format!("{}: {e}", self.name)),
            }
            let buffer = sample.ok_or("no sample")?.ConvertToContiguousBuffer().say("stream")?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut p, None, Some(&mut n)).say("stream")?;
            let data = std::slice::from_raw_parts(p, n as usize).to_vec();
            let _ = buffer.Unlock();
            Ok(Some(data))
        }
    }

    fn finished(&mut self, data: Vec<u8>, timestamp_ms: u64) -> EncodedFrame {
        let kinds = crate::video_encoder::nal_kinds(&data);
        let is_keyframe = kinds.contains(&5);
        if is_keyframe && !kinds.contains(&7) {
            if self.header.is_empty() { self.read_header(); }
            return EncodedFrame { data: [&self.header[..], &data[..]].concat(), is_keyframe, timestamp_ms };
        }
        EncodedFrame { data, is_keyframe, timestamp_ms }
    }
}

impl Drop for GpuEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{display::VideoFrame, screenshare::run_encode_loop, video_encoder::VideoEncoder};
    use windows_062::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;

    /// Needs a graphics card with an encoder, but no window: `cargo test --lib -- --ignored --nocapture whole_pictures`.
    /// A viewer who comes later, or lost a part, waits for a whole picture: one has to come every two seconds, whatever moves.
    #[test]
    #[ignore]
    fn whole_pictures_keep_coming_whatever_moves() {
        const SIZE: (u32, u32) = (872, 960);
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, Default::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).unwrap();
        }
        let (device, context) = (device.unwrap(), context.unwrap());
        let mut small = Shrinker::new(&device, &context, SIZE, (436, 480), 30).unwrap();
        let mut picture = None;
        unsafe {
            device.CreateTexture2D(&D3D11_TEXTURE2D_DESC {
                Width: SIZE.0, Height: SIZE.1, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: 0,
            }, None, Some(&mut picture)).unwrap();
        }
        let picture = picture.unwrap();
        let refused = Arc::new(AtomicBool::new(false));
        let began = Instant::now();
        let mut n = 0u32;
        // A new picture; `all`: everything in it is another, else only a small spot.
        let mut next = |all: bool| {
            n += 1;
            let (w, h) = if all { SIZE } else { (8, 24) };
            let mut x = n.wrapping_mul(2654435761) | 1;
            let pixels: Vec<u32> = (0..w * h).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; if all { x } else { n.wrapping_mul(0x00ff_00ff) } }).collect();
            let at = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            unsafe { context.UpdateSubresource(&picture, 0, Some(&at), pixels.as_ptr() as _, w * 4, 0); }
            let gpu = small.shrink(&picture, &refused).unwrap()?;
            Some(VideoFrame { width: gpu.width, height: gpu.height, stride: 0, pixels: vec![], timestamp_ms: began.elapsed().as_millis() as u64, gpu: Some(gpu) })
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let (stop, ask) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let asked = ask.clone();
        let done = std::thread::spawn(move || {
            let mut out = Vec::new();
            run_encode_loop(rx, VideoEncoder::new(30, 3_000_000), stop, asked, 30, 1280, 720, |e| out.push((began.elapsed().as_secs_f32(), e.is_keyframe, e.data.len())));
            out
        });
        for (what, every, times, all) in [("noise", 33, 180, true), ("still", 6000, 1, false), ("a blinking cursor", 530, 12, false), ("typing", 90, 70, false), ("faster than we send", 7, 800, false)] {
            println!("{:.1} s: {what}", began.elapsed().as_secs_f32());
            for i in 0..times {
                if let Some(f) = next(all) { let _ = tx.try_send(f); }
                if i == times / 2 { println!("{:.1} s: asked", began.elapsed().as_secs_f32()); ask.store(true, Relaxed); }
                std::thread::sleep(Duration::from_millis(every));
            }
        }
        let end = began.elapsed().as_secs_f32();
        drop(tx);
        let out = done.join().unwrap();
        println!("{} pictures, the card: {}", out.len(), !refused.load(Relaxed));
        let whole: Vec<_> = out.iter().filter(|o| o.1).collect();
        for w in &whole { println!("whole at {:.2} s, {} bytes", w.0, w.2); }
        let mut last = 0.0;
        for at in whole.iter().map(|w| w.0).chain([end]) { assert!(at - last < 2.8, "nothing whole from {last} to {at}"); last = at; }
    }
}
