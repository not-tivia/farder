import * as api from "../lib/tauri-bridge";
import { AVAILABILITY, useMyStatus } from "../lib/myStatus";
import StatusDot from "./StatusDot";
import { menuItem } from "../lib/pressable";

/** Online, Away, Busy: the first rows of the menu on your own name. */
export default function StatusItems({ onDone }: { onDone: () => void }) {
  const now = useMyStatus();
  return <>
    {AVAILABILITY.map((a) => (
      <div key={a.id} className="context-menu-item status-item" {...menuItem} role="menuitemradio" aria-checked={now === a.id}
        onClick={() => { api.setMyStatus(a.id).catch((e) => console.warn("[status]", e)); onDone(); }}>
        <StatusDot is={a.id} className="status-mark" />
        <span>{a.name}{a.note && <span className="status-note"> ({a.note})</span>}</span>
      </div>
    ))}
  </>;
}
