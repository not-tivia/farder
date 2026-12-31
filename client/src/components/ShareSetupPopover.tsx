import { useEffect } from "react";
import Icon from "./Icon";
import type { ShareSetup } from "../hooks/useVoice";

export default function ShareSetupPopover({ voice, onClose }: { voice: ShareSetup; onClose: () => void }) {
  useEffect(() => { void voice.refreshDisplaySources(); }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const screens = voice.displaySources.filter((s) => s.kind === "Screen");
  const windows = voice.displaySources.filter((s) => s.kind === "Window");

  const only = voice.shareSoundOnly;

  const isWindow = windows.some((s) => s.id === voice.sourceId);

  return (
    <div className="share-modal-backdrop" onClick={onClose}>
    <div className="share-popover" role="dialog" aria-label="Start sharing" onClick={(e) => e.stopPropagation()}>
      <div className="share-popover-head">
        <span>Start sharing</span>
        <button className="share-popover-refresh" title="Refresh sources" onClick={() => void voice.refreshDisplaySources()}><Icon name="refresh" /></button>
      </div>
      <label className="settings-check">
        <input type="checkbox" checked={only} onChange={(e) => voice.setShareSoundOnly(e.target.checked)} />
        <span>Only the sound, no picture</span>
      </label>
      {only && <div className="share-popover-sources">
        <div className="share-popover-group"><Icon name="voice-channel" slot="share-sound" />Whose sound</div>
        <button className={`share-popover-item${voice.shareSound == null ? " selected" : ""}`} aria-pressed={voice.shareSound == null} onClick={() => voice.setShareSound(null)}>Everything except Farder</button>
        {windows.map((s) => (
          <button key={s.id} title={s.label} className={`share-popover-item${voice.shareSound === s.id ? " selected" : ""}`} aria-pressed={voice.shareSound === s.id} onClick={() => voice.setShareSound(s.id)}>{s.label}</button>
        ))}
      </div>}
      {only && <p className="share-popover-note">{voice.shareSound == null
        ? "Your friends hear every program on this computer but Farder. They see nothing."
        : "Your friends hear only this program, with all of its windows and tabs. They see nothing."}</p>}
      {!only && <div className="share-popover-sources">
        {screens.length > 0 && <div className="share-popover-group"><Icon name="screen" slot="share-screens" />Screens</div>}
        {screens.map((s) => (
          <button key={s.id} title={s.label} className={`share-popover-item${voice.sourceId === s.id ? " selected" : ""}`} onClick={() => voice.setSourceId(s.id)}>{s.label}</button>
        ))}
        {windows.length > 0 && <div className="share-popover-group"><Icon name="window" slot="share-windows" />Windows</div>}
        {windows.map((s) => (
          <button key={s.id} title={s.label} className={`share-popover-item${voice.sourceId === s.id ? " selected" : ""}`} onClick={() => voice.setSourceId(s.id)}>{s.label}</button>
        ))}
        {voice.displaySources.length === 0 && <div className="share-popover-empty">{voice.displayProblem ?? "No screen or window was found."}</div>}
      </div>}
      {!only && <label className="share-popover-audio">
        <span><Icon name="voice-channel" slot="share-sound" />Sound</span>
        {/* The usual is null, so that it follows a change from a window to a screen. */}
        <select value={(!isWindow && voice.shareSound === "others" ? null : voice.shareSound) ?? ""} onChange={(e) => voice.setShareSound(e.target.value || null)}>
          <option value="">{isWindow ? "Only this window" : "Everything except Farder"}</option>
          {isWindow && <option value="others">Everything except Farder</option>}
          <option value="none">No sound</option>
          {!isWindow && windows.length > 0 && <optgroup label="Only one program">
            {windows.map((s) => <option key={s.id} value={s.id}>{s.label}</option>)}
          </optgroup>}
          <optgroup label="Everything on one output, with the call">
            {voice.audioDevices.map((d) => (
              <option key={d.id} value={d.id}>{d.name}{d.is_default ? " (default)" : ""}</option>
            ))}
          </optgroup>
        </select>
      </label>}
      {!only && voice.audioDevices.some((d) => d.id === voice.shareSound) && (
        <p className="share-popover-note">Whoever watches also hears the call, so your friends hear themselves.</p>
      )}
      {!only && <div className="share-popover-quality">
        <label>
          <span>Quality</span>
          <select value={voice.shareResId} onChange={(e) => voice.setShareResId(e.target.value as "720" | "1080" | "source")}>
            <option value="720">720p</option>
            <option value="1080">1080p</option>
            <option value="source">Source (no downscale)</option>
          </select>
        </label>
        <label>
          <span>FPS</span>
          <select value={voice.shareFps} onChange={(e) => voice.setShareFps(Number(e.target.value))}>
            <option value={30}>30</option>
            <option value={60}>60</option>
            <option value={120}>120</option>
          </select>
        </label>
      </div>}
      <div className="share-popover-actions">
        <button className="share-popover-cancel" onClick={onClose}>Cancel</button>
        <button className="share-popover-go" disabled={!only && !voice.sourceId} onClick={() => { void voice.startShare(); onClose(); }}>{only ? "Share the sound" : "Go Live"}</button>
      </div>
    </div>
    </div>
  );
}
