import { useEffect, useState } from "react";
import { listen } from "../lib/events";
import {
  getVoiceMode,
  setVoiceMode,
  getVoiceSensitivity,
  setVoiceSensitivity,
  startRecording,
  stopRecording,
  playAudioFile,
  listInputDevices,
  listOutputDevices,
  getInputDevice,
  setInputDevice,
  getOutputDevice,
  setOutputDevice,
  getSoundCleaning,
  setSoundCleaning,
  type SoundCleaning,
  type AudioDeviceInfo,
  type VoiceInputLevelPayload,
} from "../lib/tauri-bridge";
import SettingsSection from "./settings/SettingsSection";
import { PHONE } from "../lib/system";
import RadioOption from "./settings/RadioOption";
import SoundCleaningSettings from "./settings/SoundCleaningSettings";
import VoiceKeySettings from "./settings/VoiceKeySettings";
import TalkOverlaySettings from "./settings/TalkOverlaySettings";
import Soundboard from "./Soundboard";
import CameraSettings from "./settings/CameraSettings";
import VideoEncoderSettings from "./settings/VideoEncoderSettings";
import ScreensharePreview from "./ScreensharePreview";

// Keep in sync with sensitivity_to_threshold() in the Rust voice module.
function thresholdFor(sensitivity: number): number {
  return Math.max(0.0005, 0.05 - 0.049 * (Math.min(100, sensitivity) / 100));
}
// Map an RMS value to a 0-100% meter position (full scale = rms 0.1).
const meterPct = (rms: number) => Math.min(100, Math.max(0, rms * 1000));

type MicTestPhase = "idle" | "recording" | "playing";

const MIC_TEST_DURATION_MS = 3000;

// System-default sentinel shown in the dropdown.
const SYSTEM_DEFAULT = "";

export default function VoiceSettings() {
  const [mode, setMode] = useState<string>("OpenMic");
  const [sensitivity, setSensitivity] = useState<number>(85);
  const [cleaning, setCleaning] = useState<SoundCleaning | null>(null);
  const [cleaningError, setCleaningError] = useState(false);
  // null: no call, so nothing to show.
  const [input, setInput] = useState<VoiceInputLevelPayload | null>(null);
  const [micTestPhase, setMicTestPhase] = useState<MicTestPhase>("idle");
  const [micTestError, setMicTestError] = useState<string | null>(null);
  const [inputDevices, setInputDevices] = useState<AudioDeviceInfo[]>([]);
  const [outputDevices, setOutputDevices] = useState<AudioDeviceInfo[]>([]);
  // Empty string = system default.
  const [selectedInput, setSelectedInput] = useState<string>(SYSTEM_DEFAULT);
  const [selectedOutput, setSelectedOutput] = useState<string>(SYSTEM_DEFAULT);

  useEffect(() => {
    void getVoiceMode().then(setMode).catch(() => {});
    void getVoiceSensitivity().then(setSensitivity).catch(() => {});
    void getSoundCleaning().then(setCleaning).catch(() => setCleaningError(true));
    void listInputDevices().then(setInputDevices).catch(() => {});
    void listOutputDevices().then(setOutputDevices).catch(() => {});
    void getInputDevice().then((n) => setSelectedInput(n ?? SYSTEM_DEFAULT)).catch(() => {});
    void getOutputDevice().then((n) => setSelectedOutput(n ?? SYSTEM_DEFAULT)).catch(() => {});
    // Live mic level (only flows while a voice call is active).
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void listen<VoiceInputLevelPayload>("voice://input-level", (e) => setInput(e.payload))
      .then((u) => { if (cancelled) u(); else unlisten = u; });
    let unlistenState: (() => void) | undefined;
    void listen<{ channel_id: unknown }>("voice://state-changed", (e) => { if (e.payload.channel_id == null) setInput(null); })
      .then((u) => { if (cancelled) u(); else unlistenState = u; });
    return () => { cancelled = true; unlisten?.(); unlistenState?.(); };
  }, []);

  const chooseInputDevice = (name: string) => {
    setSelectedInput(name);
    const value = name === SYSTEM_DEFAULT ? null : name;
    void setInputDevice(value).catch((e) =>
      console.error("[voice-settings] failed to save input device:", e)
    );
  };

  const chooseOutputDevice = (name: string) => {
    setSelectedOutput(name);
    const value = name === SYSTEM_DEFAULT ? null : name;
    void setOutputDevice(value).catch((e) =>
      console.error("[voice-settings] failed to save output device:", e)
    );
  };

  const chooseMode = (next: string) => {
    setMode(next);
    void setVoiceMode(next).catch((e) => console.error("[voice-settings] failed to save mic mode:", e));
  };

  const chooseSensitivity = (v: number) => {
    setSensitivity(v);
    void setVoiceSensitivity(v).catch((e) => console.error("[voice-settings] failed to save sensitivity:", e));
  };

  const chooseCleaning = (next: SoundCleaning) => {
    const before = cleaning;
    setCleaning(next);
    setCleaningError(false);
    void setSoundCleaning(next).catch(() => { setCleaning(before); setCleaningError(true); });
  };

  const runMicTest = async () => {
    if (micTestPhase !== "idle") return;
    setMicTestError(null);
    setMicTestPhase("recording");
    try {
      const session = await startRecording();
      await new Promise<void>((resolve) => setTimeout(resolve, MIC_TEST_DURATION_MS));
      const wavPath = await stopRecording(session, true);
      setMicTestPhase("playing");
      await playAudioFile(wavPath);
    } catch (err) {
      console.error("[voice-settings] mic test error:", err);
      setMicTestError(String(err));
    } finally {
      setMicTestPhase("idle");
    }
  };

  const micTestLabel =
    micTestPhase === "recording"
      ? "Recording..."
      : micTestPhase === "playing"
      ? "Playing back..."
      : "Test Mic";

  const threshold = thresholdFor(sensitivity);
  const markerPct = meterPct(threshold);
  const bySlider = mode === "OpenMic" && cleaning?.send_when === "level";

  return (
    <div className="settings-panel">
      <h2 className="settings-panel-title">Voice</h2>

      {/* A phone chooses the microphone and the loudspeaker itself, and has no keys. */}
      {!PHONE && <>
      <SettingsSection label="Microphone (input device)">
        <select
          aria-label="Microphone"
          value={selectedInput}
          onChange={(e) => chooseInputDevice(e.target.value)}
          style={{ width: "100%" }}
        >
          <option value={SYSTEM_DEFAULT}>System default</option>
          {inputDevices.map((d) => (
            <option key={d.name} value={d.name}>
              {d.name}{d.is_default ? " (default)" : ""}
            </option>
          ))}
        </select>
        <p className="settings-help">
          The microphone used for voice calls and voice message recording.
        </p>
      </SettingsSection>

      <div className="settings-divider" />
      <SettingsSection label="Output device (speakers / headphones)">
        <select
          aria-label="Speakers or headphones"
          value={selectedOutput}
          onChange={(e) => chooseOutputDevice(e.target.value)}
          style={{ width: "100%" }}
        >
          <option value={SYSTEM_DEFAULT}>System default</option>
          {outputDevices.map((d) => (
            <option key={d.name} value={d.name}>
              {d.name}{d.is_default ? " (default)" : ""}
            </option>
          ))}
        </select>
        <p className="settings-help">
          The device used to play incoming voice and mic test playback.
        </p>
      </SettingsSection>

      <div className="settings-divider" />
      <SettingsSection label="Microphone Mode">
        <RadioOption
          selected={mode === "OpenMic"}
          label="Open Mic"
          description="Your mic is always live - transmit whenever you speak."
          onSelect={() => chooseMode("OpenMic")}
        />
        <RadioOption
          selected={mode === "PushToTalk"}
          label="Push to Talk"
          description="Nobody hears you unless you hold your key."
          onSelect={() => chooseMode("PushToTalk")}
        />
      </SettingsSection>

      <div className="settings-divider" />
      <SettingsSection label="Keys">
        <VoiceKeySettings pushToTalk={mode === "PushToTalk"} />
      </SettingsSection>

      <div className="settings-divider" />
      </>}
      {cleaningError && <p className="settings-help" role="alert">Farder could not read or save these sound settings. Try again.</p>}
      {cleaning && (
        <SoundCleaningSettings value={cleaning} onChange={chooseCleaning} pushToTalk={mode === "PushToTalk"}>
          <div className="mic-meter" title="Your microphone right now">
            <div
              className={`mic-meter-fill${input?.sent ? " active" : ""}`}
              style={{ width: `${meterPct(input?.level ?? 0)}%` }}
            />
            {bySlider && <div className="mic-meter-marker" style={{ left: `${markerPct}%` }} />}
          </div>
          {bySlider && (
            <input
              type="range"
              aria-label="Sensitivity"
              min={0}
              max={100}
              step={1}
              value={sensitivity}
              onChange={(e) => chooseSensitivity(Number(e.target.value))}
              style={{ width: "100%" }}
            />
          )}
          <p className="settings-help">
            {input ? "The bar is green while friends hear you." : "Join a voice channel to see your microphone here. The bar turns green while friends hear you."}
            {bySlider && " Drag until it is green only when you talk."}
          </p>
        </SoundCleaningSettings>
      )}

      {!PHONE && <>
      <div className="settings-divider" />
      <TalkOverlaySettings />

      <div className="settings-divider" />
      <SettingsSection label="Mic Test">
        <button
          className="xp-button"
          disabled={micTestPhase !== "idle"}
          onClick={() => void runMicTest()}
        >
          {micTestLabel}
        </button>
        <p className="settings-help">
          Records 3 seconds and plays it back the way friends hear it, with the choices above. Silence means nothing would be sent.
        </p>
        {micTestError !== null && (
          <p className="settings-help" style={{ color: "var(--color-error, #f04747)" }}>
            Mic test failed: {micTestError}
          </p>
        )}
      </SettingsSection>

      <div className="settings-divider" />
      <CameraSettings />
      <SettingsSection label="Soundboard"><Soundboard inCall={false} /></SettingsSection>

      <div className="settings-divider" />
      <VideoEncoderSettings />

      <div className="settings-divider" />
      <SettingsSection label="Try screen sharing">
        <p className="settings-help">Shows your screen here the way friends would see it. Nobody else sees it.</p>
        <ScreensharePreview />
      </SettingsSection>
      </>}
    </div>
  );
}
