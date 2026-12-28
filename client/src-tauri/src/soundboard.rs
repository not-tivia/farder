//! Short sounds played into a call (docs/modules/soundboard.md).
//!
//! A sound is mixed into what this person's microphone sends, so it is locked and allowed like their voice and every app
//! hears it. The sounds are files of this computer (`soundboard/` in the data folder); the page turns whatever file is added
//! into 48 kHz mono, because the web view can read them all.

use crate::opus_codec::OPUS_FRAME_SAMPLES_MONO as FRAME;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const RATE: usize = 48_000;
pub const LONGEST: usize = 10 * RATE;
const MOST: usize = 48;
const LONGEST_NAME: usize = 30;

/// The sound that is playing, read by the send task and the mixer, each at its own pace.
#[derive(Default)]
pub struct Clip(Mutex<Option<Playing>>);
struct Playing { pcm: Arc<Vec<f32>>, sent: usize, heard: usize }

impl Clip {
    /// In place of the one that is playing.
    pub fn play(&self, pcm: Vec<f32>) { *self.lock() = Some(Playing { pcm: Arc::new(pcm), sent: 0, heard: 0 }); }
    pub fn stop(&self) { *self.lock() = None; }
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Playing>> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
    /// The next 20 ms for the others.
    pub fn next_sent(&self) -> Option<Vec<f32>> { self.next(|p| &mut p.sent) }
    /// The next 20 ms for one's own ears.
    pub fn next_heard(&self) -> Option<Vec<f32>> { self.next(|p| &mut p.heard) }
    fn next(&self, at: fn(&mut Playing) -> &mut usize) -> Option<Vec<f32>> {
        let mut now = self.lock();
        let p = now.as_mut()?;
        let pcm = p.pcm.clone();
        let i = at(p);
        let mut out: Vec<f32> = pcm.get(*i..).unwrap_or_default().iter().take(FRAME).copied().collect();
        *i = (*i + FRAME).min(pcm.len());
        if p.sent >= pcm.len() && p.heard >= pcm.len() { *now = None; }
        if out.is_empty() { return None; }
        out.resize(FRAME, 0.0);
        Some(out)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sound { pub id: String, pub name: String, pub ms: u32 }

fn default_volume() -> f32 { 0.7 }
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Board { #[serde(default = "default_volume")] pub volume: f32, #[serde(default)] pub sounds: Vec<Sound> }

/// The sounds in a folder. One at a time: commands of several windows would overwrite each other's list.
struct Shelf(PathBuf);
static ONE: Mutex<()> = Mutex::new(());
fn shelf() -> Shelf { Shelf(crate::commands::farder_data_dir().join("soundboard")) }

impl Shelf {
    fn file(&self, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || id.len() > 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) { return Err("no such sound".into()); }
        Ok(self.0.join(format!("{id}.wav")))
    }
    /// The first time there are a few to begin with.
    fn load(&self) -> Result<Board, String> {
        let list = self.0.join("list.json");
        match std::fs::read(&list) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("The list of sounds cannot be read: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
                let mut b = Board { volume: default_volume(), sounds: vec![] };
                for (name, pcm) in starters() { b.sounds.push(self.write(name, level(pcm))?); }
                self.save(&b)?;
                Ok(b)
            }
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self, b: &Board) -> Result<(), String> {
        let (new, list) = (self.0.join("list.new"), self.0.join("list.json"));
        std::fs::write(&new, serde_json::to_vec(b).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(new, list).map_err(|e| e.to_string())
    }
    fn write(&self, name: &str, pcm: Vec<f32>) -> Result<Sound, String> {
        let id = hex::encode(rand::random::<[u8; 8]>());
        let spec = hound::WavSpec { channels: 1, sample_rate: RATE as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(self.file(&id)?, spec).map_err(|e| e.to_string())?;
        for s in &pcm { w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?; }
        w.finalize().map_err(|e| e.to_string())?;
        Ok(Sound { id, name: name.to_string(), ms: (pcm.len() * 1000 / RATE) as u32 })
    }
    fn read(&self, id: &str) -> Result<Vec<f32>, String> {
        let mut wav = hound::WavReader::open(self.file(id)?).map_err(|_| "This sound is not there any more.".to_string())?;
        Ok(wav.samples::<i16>().take(LONGEST).filter_map(Result::ok).map(|s| s as f32 / 32768.0).collect())
    }
    fn add(&self, name: &str, pcm: Vec<f32>) -> Result<Board, String> {
        let mut b = self.load()?;
        if b.sounds.len() >= MOST { return Err(format!("There is room for {MOST} sounds. Take one out first.")); }
        if pcm.len() > LONGEST { return Err("This sound is too long.".into()); }
        if pcm.iter().all(|s| s.abs() < 0.001) { return Err("There is no sound in this file.".into()); }
        b.sounds.push(self.write(&tidy(name)?, level(pcm))?);
        self.save(&b)?;
        Ok(b)
    }
    fn change(&self, id: &str, name: Option<String>) -> Result<Board, String> {
        let mut b = self.load()?;
        match name {
            Some(n) => { let n = tidy(&n)?; b.sounds.iter_mut().find(|s| s.id == id).ok_or("no such sound")?.name = n; }
            None => { let f = self.file(id)?; b.sounds.retain(|s| s.id != id); let _ = std::fs::remove_file(f); }
        }
        self.save(&b)?;
        Ok(b)
    }
}

fn tidy(name: &str) -> Result<String, String> {
    let n: String = name.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(LONGEST_NAME).collect();
    if n.is_empty() { Err("It needs a name.".into()) } else { Ok(n) }
}

/// Every sound about as loud as somebody talking, however it was recorded, and without a click at its ends.
fn level(mut pcm: Vec<f32>) -> Vec<f32> {
    pcm.iter_mut().for_each(|s| if !s.is_finite() { *s = 0.0 });
    let loudest = pcm.chunks(RATE / 5).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).fold(0.0, f32::max);
    let peak = pcm.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let gain = (0.16 / loudest.max(1e-6)).min(0.8 / peak.max(1e-6)).min(20.0);
    let (n, edge) = (pcm.len(), (RATE / 200).min(pcm.len() / 2));
    for (i, s) in pcm.iter_mut().enumerate() { *s *= gain * (i.min(n - 1 - i) as f32 / edge.max(1) as f32).min(1.0); }
    pcm
}

/// Made here, so nobody else's recordings are in Farder.
fn starters() -> Vec<(&'static str, Vec<f32>)> {
    use std::f32::consts::TAU;
    let make = |secs: f32, f: &dyn Fn(f32) -> f32| -> Vec<f32> { (0..(secs * RATE as f32) as usize).map(|i| f(i as f32 / RATE as f32)).collect() };
    // A brass-like tone: the first overtones of a saw.
    let brass = |hz: f32, t: f32| (1..=8).map(|k| (TAU * hz * k as f32 * t).sin() / k as f32).sum::<f32>();
    let hiss = |t: f32| { let x = (t * 91_337.0).sin() * 43_758.547; (x - x.floor()) * 2.0 - 1.0 };
    let hit = |t: f32, at: f32, hz: f32| if t < at { 0.0 } else { let u = t - at; (-u * 18.0).exp() * ((TAU * hz * u).sin() + 0.5 * hiss(u)) };
    vec![
        ("Ding", make(1.6, &|t| (-t * 3.5).exp() * ((TAU * 1318.5 * t).sin() + 0.5 * (TAU * 2637.0 * t).sin() + 0.25 * (TAU * 3951.0 * t).sin()))),
        ("Sad trombone", make(2.7, &|t| {
            let (hz, u, len) = match t { t if t < 0.4 => (233.1, t, 0.4), t if t < 0.8 => (220.0, t - 0.4, 0.4), t if t < 1.2 => (207.7, t - 0.8, 0.4), _ => (196.0, t - 1.2, 1.5) };
            // The last note wobbles: the phase is the pitch added up.
            let wobble = if len > 1.0 { 0.35 * (TAU * 5.5 * u).sin() } else { 0.0 };
            brass(hz, u + wobble / (TAU * hz)) * (u * 30.0).min(1.0) * ((len - u) * 12.0).clamp(0.0, 1.0)
        })),
        ("Ba dum tss", make(1.5, &|t| hit(t, 0.0, 180.0) + hit(t, 0.18, 120.0) + if t < 0.42 { 0.0 } else { 0.7 * (-(t - 0.42) * 5.0).exp() * hiss(t) })),
        ("Horn", make(1.3, &|t| (brass(440.0, t) + brass(554.4, t) + brass(659.3, t)) * (t * 40.0).min(1.0) * ((1.3 - t) * 10.0).min(1.0))),
    ]
}

fn locked<T>(f: impl FnOnce(Shelf) -> Result<T, String>) -> Result<T, String> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    f(shelf())
}

#[tauri::command]
pub async fn list_sounds() -> Result<Board, String> { locked(|s| s.load()) }

/// `pcm`: base64 of 16-bit 48 kHz mono.
#[tauri::command]
pub async fn add_sound(name: String, pcm: String) -> Result<Board, String> {
    use base64::Engine;
    if pcm.len() > LONGEST * 3 { return Err("This sound is too long.".into()); }
    let b = base64::engine::general_purpose::STANDARD.decode(pcm).map_err(|e| e.to_string())?;
    let pcm = b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
    locked(|s| s.add(&name, pcm))
}

/// Another name, or (without one) away with it.
#[tauri::command]
pub async fn change_sound(id: String, name: Option<String>) -> Result<Board, String> { locked(|s| s.change(&id, name)) }

/// How loud the sounds are for everybody, 0 to 1.
#[tauri::command]
pub async fn set_sound_volume(volume: f32) -> Result<(), String> {
    if !volume.is_finite() { return Err("no such volume".into()); }
    locked(|s| { let mut b = s.load()?; b.volume = volume.clamp(0.0, 1.0); s.save(&b) })
}

/// The file itself (base64 WAV), to listen to it alone.
#[tauri::command]
pub async fn get_sound(id: String) -> Result<String, String> {
    use base64::Engine;
    locked(|s| std::fs::read(s.file(&id)?).map_err(|_| "This sound is not there any more.".into())).map(|b| base64::engine::general_purpose::STANDARD.encode(b))
}

#[tauri::command]
pub async fn play_sound(voice: tauri::State<'_, Arc<crate::voice::VoiceController>>, id: String) -> Result<(), String> {
    let (pcm, volume) = locked(|s| Ok((s.read(&id)?, s.load()?.volume)))?;
    voice.play_sound(pcm.into_iter().map(|x| x * volume).collect()).await
}

#[tauri::command]
pub async fn stop_sound(voice: tauri::State<'_, Arc<crate::voice::VoiceController>>) -> Result<(), String> { voice.stop_sound(); Ok(()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_read_once_by_each_side_and_is_gone_after() {
        let c = Clip::default();
        assert!(c.next_sent().is_none());
        c.play(vec![0.5; FRAME + 10]);
        assert_eq!(c.next_sent().unwrap(), vec![0.5; FRAME]);
        let last = c.next_sent().unwrap();
        assert_eq!((last.len(), last[9], last[10]), (FRAME, 0.5, 0.0));
        assert!(c.next_sent().is_none());
        assert!(c.next_heard().is_some() && c.next_heard().is_some());
        assert!(c.lock().is_none());
        c.play(vec![0.5; FRAME * 5]);
        c.stop();
        assert!(c.next_sent().is_none() && c.next_heard().is_none());
    }

    #[test]
    fn sounds_are_kept_named_and_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let s = Shelf(dir.path().join("sounds"));
        let first = s.load().unwrap();
        assert_eq!(first.sounds.len(), 4);
        for x in &first.sounds {
            let pcm = s.read(&x.id).unwrap();
            assert!(x.ms > 1000 && pcm.iter().all(|v| v.abs() <= 0.81) && pcm.iter().any(|v| v.abs() > 0.1), "{}", x.name);
        }
        let b = s.add("  Quack\n ", vec![0.01; RATE]).unwrap();
        let id = b.sounds[4].id.clone();
        assert_eq!((b.sounds[4].name.as_str(), b.sounds[4].ms), ("Quack", 1000));
        // A quiet recording was made louder.
        assert!((s.read(&id).unwrap()[RATE / 2] - 0.16).abs() < 0.01);
        assert_eq!(s.change(&id, Some("Duck".into())).unwrap().sounds[4].name, "Duck");
        assert!(s.change(&id, Some(" ".into())).is_err());
        s.change(&id, None).unwrap();
        assert!(s.read(&id).is_err());
        assert_eq!(s.load().unwrap().sounds, first.sounds);
        assert!(s.add("silence", vec![0.0; 100]).is_err());
        assert!(s.add("long", vec![0.5; LONGEST + 1]).is_err());
        assert!(s.read("../list").is_err());
    }
}
