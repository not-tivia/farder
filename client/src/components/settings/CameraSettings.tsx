import { useEffect, useRef, useState } from "react";
import * as api from "../../lib/tauri-bridge";
import { cameraTrouble, chooseCamera, chosenCamera, closeCamera, openCamera } from "../../lib/camera";
import SettingsSection from "./SettingsSection";

/** Which camera, and a look at it that nobody else sees. */
export default function CameraSettings() {
  const [chosen, setChosen] = useState(chosenCamera), [list, setList] = useState<{ id: string; name: string }[]>([]);
  const [stream, setStream] = useState<MediaStream | null>(null), [trouble, setTrouble] = useState<string | null>(null), [busy, setBusy] = useState(false);
  const video = useRef<HTMLVideoElement>(null), open = useRef<MediaStream | null>(null);
  useEffect(() => () => closeCamera(open.current), []);
  useEffect(() => { if (video.current) video.current.srcObject = stream; }, [stream]);

  const close = () => { closeCamera(open.current); open.current = null; setStream(null); };
  const look = async () => {
    close(); setTrouble(null); setBusy(true);
    try {
      await api.allowOwnCamera().catch(() => {});
      const s = await openCamera();
      open.current = s; setStream(s);
      s.getVideoTracks()[0]?.addEventListener("ended", close);
      // Their names are only told once a camera may be used.
      setList((await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "videoinput" && d.deviceId).map((d, i) => ({ id: d.deviceId, name: d.label || `Camera ${i + 1}` })));
    } catch (e) { setTrouble(cameraTrouble(e)); }
    setBusy(false);
  };
  return (
    <SettingsSection label="Camera">
      <p className="settings-help">Your camera is off until you press the camera button in a call. "Try my camera" shows it only to you.</p>
      {list.length > 0 && (
        <select className="connect-input" aria-label="Which camera" value={chosen && list.some((d) => d.id === chosen) ? chosen : ""} onChange={(e) => { chooseCamera(e.target.value || null); setChosen(e.target.value || null); void look(); }}>
          <option value="">The first one Windows finds</option>
          {list.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}
        </select>
      )}
      {stream && <video ref={video} className="camera-try" autoPlay muted playsInline />}
      <div><button className="xp-button" disabled={busy} onClick={() => (stream ? close() : void look())}>{stream ? "Turn it off" : "Try my camera"}</button></div>
      {trouble && <div className="error-text" role="alert">{trouble}</div>}
    </SettingsSection>
  );
}
