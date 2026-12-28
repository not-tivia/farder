//! Farder's own shrinking and compressing on the graphics card, tried on this computer's card. Windows only. Nothing is shown and
//! nothing of the screen is read: the pictures are made here. It says whether an ordinary decoder gets them back in the right
//! colours, whether a key picture comes when it is asked for, and how much work both ways are for the processor.
#![allow(dead_code)]
#[path = "../../../../client/src-tauri/src/display.rs"]
mod display;
#[path = "../../../../client/src-tauri/src/display_wgc.rs"]
mod display_wgc;
#[path = "../../../../client/src-tauri/src/gpu_video.rs"]
mod gpu_video;
#[path = "../../../../client/src-tauri/src/video_encoder.rs"]
mod video_encoder;
/// Only for `display.rs`.
mod audio { pub fn log_once(_: &str, what: &str) { println!("{what}"); } }

use display::{Pace, VideoFrame};
use gpu_video::Shrinker;
use openh264::{decoder::Decoder, formats::YUVSource, nal_units};
use std::{sync::{atomic::AtomicBool, Arc}, time::{Duration, Instant}};
use video_encoder::{nal_kinds, running, EncodedFrame, VideoEncoder};
use windows_062::Win32::Foundation::{FILETIME, HMODULE};
use windows_062::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*};
use windows_062::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const BARS: [[u8; 3]; 8] = [[235, 235, 235], [220, 200, 20], [20, 200, 210], [30, 190, 40], [200, 30, 190], [210, 30, 30], [30, 40, 210], [20, 20, 20]];

struct Card { device: ID3D11Device, context: ID3D11DeviceContext, picture: ID3D11Texture2D, w: u32, h: u32 }

impl Card {
    /// Eight coloured bars. `move_to` moves a bright block over their lower half.
    fn new(w: u32, h: u32) -> Card {
        let mut px = vec![255u8; (w * h * 4) as usize];
        for y in 0..h { for x in 0..w { let i = ((y * w + x) * 4) as usize; px[i..i + 3].copy_from_slice(&BARS[(x * 8 / w) as usize]); } }
        unsafe {
            let (mut d, mut c, mut t) = (None, None, None);
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)).unwrap();
            let (device, context) = (d.unwrap(), c.unwrap());
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr() as _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
            device.CreateTexture2D(&D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, CPUAccessFlags: 0, MiscFlags: 0 }, Some(&data), Some(&mut t)).unwrap();
            Card { device, context, picture: t.unwrap(), w, h }
        }
    }
    fn move_to(&self, n: u32) {
        let (bw, bh) = (self.w / 6, self.h / 4);
        let x = (n * 37) % (self.w - bw);
        let px: Vec<u8> = (0..bw * bh * 4).map(|i| ((i * 7 + n * 13) % 251) as u8).collect();
        let at = D3D11_BOX { left: x, top: self.h * 5 / 8, front: 0, right: x + bw, bottom: self.h * 5 / 8 + bh, back: 1 };
        unsafe { self.context.UpdateSubresource(&self.picture, 0, Some(&at), px.as_ptr() as _, bw * 4, 0); }
    }
    /// The way of the processor: the whole picture into normal memory, as the capture does.
    fn copy(&self) -> VideoFrame {
        unsafe {
            let mut t = None;
            self.device.CreateTexture2D(&D3D11_TEXTURE2D_DESC { Width: self.w, Height: self.h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0 }, None, Some(&mut t)).unwrap();
            let t = t.unwrap();
            self.context.CopyResource(&t, &self.picture);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let mut pixels = Vec::with_capacity((self.w * self.h * 4) as usize);
            for y in 0..self.h { pixels.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add((y * m.RowPitch) as usize), self.w as usize * 4)); }
            self.context.Unmap(&t, 0);
            VideoFrame { width: self.w, height: self.h, stride: self.w as usize * 4, pixels, timestamp_ms: 0, gpu: None }
        }
    }
}

fn nearest(f: &VideoFrame, dw: u32, dh: u32) -> VideoFrame {
    let mut pixels = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh { for x in 0..dw {
        let (s, d) = (((y * f.height / dh) as usize * f.stride + (x * f.width / dw) as usize * 4), ((y * dw + x) * 4) as usize);
        pixels[d..d + 4].copy_from_slice(&f.pixels[s..s + 4]);
    } }
    VideoFrame { width: dw, height: dh, stride: dw as usize * 4, pixels, timestamp_ms: 0, gpu: None }
}

fn cpu_time() -> Duration {
    unsafe {
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).unwrap();
        let t = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        Duration::from_nanos((t(k) + t(u)) * 100)
    }
}

/// The colours that come out, against what BT.709 says, in the middle of the upper half of each bar.
fn colours(all: &[EncodedFrame], to: (u32, u32)) -> (usize, f32) {
    let (mut d, mut n, mut worst) = (Decoder::new().unwrap(), 0, 0.0f32);
    for f in all {
        for nal in nal_units(&f.data) {
            if let Ok(Some(p)) = d.decode(nal) {
                n += 1;
                assert_eq!(p.dimensions(), (to.0 as usize, to.1 as usize));
                for (i, c) in BARS.iter().enumerate() {
                    let (x, y) = ((to.0 as usize * (2 * i + 1)) / 16, to.1 as usize / 4);
                    let (sy, suv, _) = p.strides();
                    let [r, g, b] = c.map(|v| v as f32 / 255.0);
                    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let want = [16.0 + 219.0 * l, 128.0 + 224.0 * (b - l) / 1.8556, 128.0 + 224.0 * (r - l) / 1.5748];
                    let got = [p.y()[y * sy + x], p.u()[y / 2 * suv + x / 2], p.v()[y / 2 * suv + x / 2]];
                    for (a, b) in want.iter().zip(got) { worst = worst.max((a - b as f32).abs()); }
                }
            }
        }
    }
    (n, worst)
}

fn main() {
    let mut bad = 0;
    let mut check = |name: &str, r: Result<String, String>| match r { Ok(s) => println!("PASS {name}  -- {s}"), Err(s) => { bad += 1; println!("FAIL {name}  -- {s}") } };
    for (from, to, fps, rate) in [((5120, 1440), (1280, 360), 30, 2_700_000), ((2560, 1440), (1920, 1080), 60, 12_000_000), ((1017, 733), (1016, 732), 30, 2_700_000), ((2560, 1440), (2560, 1440), 60, 16_000_000), ((300, 200), (300, 200), 30, 1_000_000), ((5120, 1440), (4096, 1152), 60, 16_000_000)] {
        let what = format!("{}x{} as {}x{} at {fps}", from.0, from.1, to.0, to.1);
        let card = Card::new(from.0, from.1);
        let refused = Arc::new(AtomicBool::new(false));
        let mut e = VideoEncoder::new(fps, rate);
        let r = (|| -> Result<String, String> {
            let mut s = Shrinker::new(&card.device, &card.context, from, to, fps)?;
            let (mut all, mut longest) = (Vec::new(), Duration::ZERO);
            for n in 0..90u32 {
                card.move_to(n);
                let t0 = Instant::now();
                let g = s.shrink(&card.picture, &refused)?.ok_or("no free slot")?;
                all.extend(e.encode(&VideoFrame { width: to.0, height: to.1, stride: 0, pixels: vec![], timestamp_ms: n as u64, gpu: Some(g) }, n == 0 || n == 40)?);
                if n > 5 { longest = longest.max(t0.elapsed()); }
            }
            let keys: Vec<u64> = all.iter().filter(|f| f.is_keyframe).map(|f| f.timestamp_ms).collect();
            let bits = all.iter().map(|f| f.data.len()).sum::<usize>() * 8 / 3 * fps as usize / 30;
            if all.len() < 85 { return Err(format!("{} pictures of 90", all.len())); }
            if !keys.contains(&0) || !keys.contains(&40) { return Err(format!("key pictures at {keys:?}")); }
            for f in all.iter().filter(|f| f.is_keyframe) { let k = nal_kinds(&f.data); if !(k.contains(&7) && k.contains(&8)) { return Err(format!("a key picture without headers: {k:?}")); } }
            let sps = &all[0].data[all[0].data.windows(4).position(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7).unwrap() + 4..][..3];
            // For trying it in a browser: a length and a key flag before each picture.
            if let Ok(dir) = std::env::var("KEEP") {
                let b: Vec<u8> = all.iter().flat_map(|f| [&(f.data.len() as u32).to_le_bytes()[..], &[f.is_keyframe as u8], &f.data].concat()).collect();
                std::fs::write(format!("{dir}\\{}x{}.bin", to.0, to.1), b).map_err(|e| e.to_string())?;
            }
            let (n, off) = colours(&all, to);
            let say = format!("{}, {} pictures, {n} decoded, colours off by at most {off:.0}, keys {keys:?}, profile {} level {}, {} kbit/s of {}, longest {longest:?}", running().map(|r| r.name).unwrap_or_default(), all.len(), sps[0], sps[2], bits / 1000, rate / 1000);
            if n + 1 < all.len() || off > 6.0 || sps[0] != 66 || sps[2] > 52 { return Err(say); }
            Ok(say)
        })();
        check(&what, r);
    }
    // A card that cannot do it, here because the picture is too wide: it is told to stop, and the processor goes on with a key picture.
    check("the card says no", (|| {
        let card = Card::new(5120, 1440);
        let refused = Arc::new(AtomicBool::new(false));
        let mut e = VideoEncoder::new(30, 2_000_000);
        let g = Shrinker::new(&card.device, &card.context, (5120, 1440), (5120, 1440), 30)?.shrink(&card.picture, &refused)?.ok_or("no slot")?;
        let whole = g.read(0)?;
        for (i, c) in BARS.iter().enumerate() {
            let at = (400 * 5120 + 320 + i * 640) * 4;
            if whole.pixels[at..at + 3].iter().zip(c).any(|(a, b)| a.abs_diff(*b) > 4) { return Err(format!("read back as {:?} instead of {c:?}", &whole.pixels[at..at + 3])); }
        }
        // The picture it could not do is not lost: nothing may move for a while.
        let first = e.encode(&VideoFrame { width: 5120, height: 1440, stride: 0, pixels: vec![], timestamp_ms: 0, gpu: Some(g) }, true)?;
        if !refused.load(std::sync::atomic::Ordering::Relaxed) { return Err("the capture was not told, or this card does it".into()); }
        let out = e.encode(&nearest(&card.copy(), 640, 180), false)?;
        let now = running().ok_or("nothing runs")?;
        let why = now.instead.clone().unwrap_or_default();
        if !first[0].is_keyframe || out.is_empty() || now.by != video_encoder::Choice::Cpu || why.is_empty() { return Err(format!("{now:?}")); }
        Ok(why)
    })());
    // How much work it is, at the pace of a real sharing.
    for (to, fps, rate) in [((1280, 360), 30, 2_700_000), ((1920, 540), 60, 12_000_000)] {
        let card = Card::new(5120, 1440);
        let mut cost = Vec::new();
        for gpu in [true, false] {
            let mut s = Shrinker::new(&card.device, &card.context, (5120, 1440), to, fps).unwrap();
            let (mut e, refused, mut pace) = (VideoEncoder::new(fps, rate), Arc::new(AtomicBool::new(false)), Pace::new(fps));
            let one = |e: &mut VideoEncoder, s: &mut Shrinker, n: u32| {
                card.move_to(n);
                if gpu { if let Some(g) = s.shrink(&card.picture, &refused).unwrap() { let _ = e.encode(&VideoFrame { width: to.0, height: to.1, stride: 0, pixels: vec![], timestamp_ms: 0, gpu: Some(g) }, n == 0).unwrap(); } }
                else { let f = nearest(&card.copy(), to.0, to.1); let _ = e.encode(&f, n == 0).unwrap(); }
            };
            one(&mut e, &mut s, 0);
            let (t0, c0, mut n) = (Instant::now(), cpu_time(), 0);
            while t0.elapsed() < Duration::from_secs(6) { if pace.due(Instant::now()) { n += 1; one(&mut e, &mut s, n); } else { std::thread::sleep(Duration::from_millis(1)); } }
            let share = (cpu_time() - c0).as_secs_f32() / t0.elapsed().as_secs_f32() * 100.0;
            println!("     5120x1440 as {}x{} at {fps}, {}: {n} pictures in 6 s, {share:.0}% of one processor core", to.0, to.1, if gpu { "graphics card" } else { "processor    " });
            cost.push(share);
        }
        check(&format!("less work at {fps} a second"), if cost[0] < cost[1] / 3.0 { Ok(format!("{:.0} times less", cost[1] / cost[0].max(0.1))) } else { Err(format!("{cost:?}")) });
    }
    println!("{}", if bad == 0 { "GPU VIDEO OK" } else { "GPU VIDEO FAILED" });
    std::process::exit(bad);
}
