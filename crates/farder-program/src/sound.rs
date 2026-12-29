//! Sound for a call: 48 kHz, one channel, in pieces of 20 ms. From a WAV file, or raw from any file or pipe.
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

pub const RATE: u32 = 48_000;
pub const PIECE: usize = 960;
/// Half a second is read ahead.
const AHEAD: usize = 25;
const LARGEST_WAV: u64 = 1024 * 1024 * 1024;

/// The pieces of a WAV file: 16 bit, 24 bit or float, any rate, any number of channels.
pub fn from_wav(path: &Path) -> Result<Receiver<Vec<f32>>> {
    let size = std::fs::metadata(path).with_context(|| format!("cannot open {}", path.display()))?.len();
    if size > LARGEST_WAV { bail!("that file is larger than 1 GB"); }
    let samples = decode_wav(&std::fs::read(path)?)?;
    let (tx, rx) = sync_channel(AHEAD);
    std::thread::spawn(move || {
        for p in samples.chunks(PIECE) {
            let mut p = p.to_vec();
            p.resize(PIECE, 0.0);
            if tx.send(p).is_err() { return; }
        }
    });
    Ok(rx)
}

/// Raw sound as it comes: 48 kHz, one channel, 16 bit, little-endian. A named pipe works, so another program can feed it.
pub fn from_raw(path: &Path) -> Result<Receiver<Vec<f32>>> {
    // Opening a pipe waits for the program at its other end, so that is done by the thread.
    if !path.exists() { bail!("cannot open {}", path.display()); }
    let path = path.to_path_buf();
    let (tx, rx) = sync_channel(AHEAD);
    std::thread::spawn(move || { if let Ok(f) = std::fs::File::open(path) { read_raw(f, tx); } });
    Ok(rx)
}

fn read_raw(mut from: impl Read, tx: SyncSender<Vec<f32>>) {
    let mut buf = [0u8; PIECE * 2];
    loop {
        let mut n = 0;
        while n < buf.len() {
            match from.read(&mut buf[n..]) { Ok(0) | Err(_) => break, Ok(k) => n += k }
        }
        if n < 2 { return; }
        buf[n..].fill(0);
        let whole = n == buf.len();
        let piece = buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        if tx.send(piece).is_err() || !whole { return; }
    }
}

fn decode_wav(b: &[u8]) -> Result<Vec<f32>> {
    if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" { bail!("that is not a WAV file"); }
    let (mut at, mut format) = (12usize, None);
    while at + 8 <= b.len() {
        let (name, len) = (&b[at..at + 4], u32::from_le_bytes(b[at + 4..at + 8].try_into()?) as usize);
        let body = &b[at + 8..b.len().min(at.saturating_add(8).saturating_add(len))];
        match name {
            b"fmt " if body.len() >= 16 => {
                let two = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                // 0xFFFE: the real kind stands further on.
                let kind = if two(0) == 0xFFFE && body.len() >= 26 { two(24) } else { two(0) };
                format = Some((kind, two(2) as usize, u32::from_le_bytes(body[4..8].try_into()?), two(14)));
            }
            b"data" => {
                let Some((kind, channels, rate, bits)) = format else { bail!("that WAV file is damaged") };
                if channels == 0 || channels > 32 || !(4_000..=384_000).contains(&rate) { bail!("that WAV file is damaged"); }
                let one: fn(&[u8]) -> f32 = match (kind, bits) {
                    (1, 16) => |s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                    (1, 24) => |s| (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                    (3, 32) => |s| { let v = f32::from_le_bytes([s[0], s[1], s[2], s[3]]); if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 } },
                    _ => bail!("only WAV files with 16 bit, 24 bit or float sound can be played"),
                };
                let wide = bits as usize / 8;
                let mono: Vec<f32> = body.chunks_exact(wide * channels).map(|f| f.chunks_exact(wide).map(one).sum::<f32>() / channels as f32).collect();
                return Ok(to_48k(mono, rate));
            }
            _ => {}
        }
        // Parts begin at even places.
        at = at.saturating_add(8).saturating_add(len).saturating_add(len & 1);
    }
    bail!("that WAV file holds no sound")
}

fn to_48k(x: Vec<f32>, rate: u32) -> Vec<f32> {
    if rate == RATE || x.is_empty() { return x; }
    let step = rate as f64 / RATE as f64;
    (0..(x.len() as f64 / step) as usize).map(|i| {
        let at = i as f64 * step;
        let (a, part) = (at as usize, at.fract() as f32);
        x[a] + (x.get(a + 1).copied().unwrap_or(x[a]) - x[a]) * part
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn wav(kind: u16, bits: u16, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend(16u32.to_le_bytes()); w.extend(kind.to_le_bytes()); w.extend(channels.to_le_bytes()); w.extend(rate.to_le_bytes());
        w.extend((rate * channels as u32 * bits as u32 / 8).to_le_bytes()); w.extend((channels * bits / 8).to_le_bytes()); w.extend(bits.to_le_bytes());
        // A part nobody knows, of odd length, stands in between.
        w.extend(b"LIST"); w.extend(3u32.to_le_bytes()); w.extend(b"abc\0");
        w.extend(b"data"); w.extend((data.len() as u32).to_le_bytes()); w.extend(data);
        w
    }

    #[test]
    fn every_kind_of_wav_becomes_the_same_sound() {
        // Left at half loudness, right silent: a quarter in the middle.
        let s16: Vec<u8> = (0..4800).flat_map(|_| [16384i16.to_le_bytes(), 0i16.to_le_bytes()].concat()).collect();
        let s24: Vec<u8> = (0..4800).flat_map(|_| [0u8, 0, 0x40, 0, 0, 0]).collect();
        let f32s: Vec<u8> = (0..4800).flat_map(|_| [0.5f32.to_le_bytes(), 0f32.to_le_bytes()].concat()).collect();
        for w in [wav(1, 16, 2, 48_000, &s16), wav(1, 24, 2, 48_000, &s24), wav(3, 32, 2, 48_000, &f32s)] {
            let x = decode_wav(&w).unwrap();
            assert_eq!(x.len(), 4800);
            assert!(x.iter().all(|v| (v - 0.25).abs() < 1e-4), "{}", x[7]);
        }
        assert_eq!(decode_wav(&wav(1, 16, 1, 24_000, &s16)).unwrap().len(), 19_200, "half the rate, twice the pieces");
    }

    #[test]
    fn damaged_files_are_refused_and_never_crash() {
        for bad in [&b""[..], b"RIFF", b"RIFF\0\0\0\0WAVE", b"OggS\0\0\0\0\0\0\0\0\0\0"] { assert!(decode_wav(bad).is_err()); }
        assert!(decode_wav(&wav(1, 16, 0, 48_000, &[0; 8])).is_err());
        assert!(decode_wav(&wav(2, 4, 1, 48_000, &[0; 8])).is_err());
        let whole = wav(1, 16, 1, 44_100, &[1; 400]);
        for n in 0..whole.len() { let _ = decode_wav(&whole[..n]); }
    }

    #[test]
    fn raw_sound_is_read_to_its_end() {
        let (tx, rx) = sync_channel(10);
        read_raw(&[0x00u8, 0x40].repeat(PIECE + 10)[..], tx);
        let got: Vec<Vec<f32>> = rx.iter().collect();
        assert_eq!(got.len(), 2);
        assert!(got[0].iter().all(|v| *v == 0.5) && got[1][9] == 0.5 && got[1][10] == 0.0);
    }
}
