// client/src-tauri/src/voice/gate.rs
//
// Transmission gating: decides whether each captured frame is forwarded to
// the encoder by the microphone mode. The noise gate is a separate step (`apm::Detector`).
// See docs/superpowers/specs/2026-05-26-voice-client-pipeline-design.md.

use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

#[derive(Clone, Debug)]
pub enum GateMode {
    Open,
    /// While `push_to_talk` is on, only what is said with the key held (`talking`) passes. Both change during a call.
    Live { push_to_talk: Arc<AtomicBool>, talking: Arc<AtomicBool> },
}

impl GateMode {
    pub fn pass(&self) -> bool {
        match self {
            GateMode::Open => true,
            GateMode::Live { push_to_talk, talking } => !push_to_talk.load(Ordering::Acquire) || talking.load(Ordering::Acquire),
        }
    }

    /// A key decides what is sent, so the noise gate must not.
    pub fn by_key(&self) -> bool {
        matches!(self, GateMode::Live { push_to_talk, .. } if push_to_talk.load(Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_always_passes() {
        let g = GateMode::Open;
        assert!(g.pass());
    }

    #[test]
    fn ptt_false_blocks_true_passes() {
        let flag = Arc::new(AtomicBool::new(false));
        let mode = Arc::new(AtomicBool::new(true));
        let g = GateMode::Live { push_to_talk: mode.clone(), talking: flag.clone() };
        assert!(!g.pass());
        flag.store(true, Ordering::Release);
        assert!(g.pass());
        flag.store(false, Ordering::Release);
        mode.store(false, Ordering::Release);
        assert!(g.pass(), "switched to Open Mic during the call");
    }
}
