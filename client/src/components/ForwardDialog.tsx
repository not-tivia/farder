import { useEffect, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { useApp } from "../context/ServerContext";
import { getOwnPk } from "../hooks/useServerEvents";
import * as api from "../lib/tauri-bridge";
import { buildBuddyState, findEntries, type BuddyEntry, type MessengerScreen } from "../lib/buddy";
import { toast } from "../lib/toast";
import { deliver, forwardOf, type Forward } from "../lib/forward";
import { publicKeyToString } from "../lib/types";
import Dialog from "./Dialog";
import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";

const FORWARD_SHOW_EVENT = "forward:show";
/** At once, so that nobody floods everybody. */
const MOST = 5;
type Asked = { forward: Forward } | { server_id: string; channel_id: number; message_id: number };
/** Opens the dialog in the main window, from any window: with what is to be forwarded, or (chat windows) with where the message is. */
export const showForward = (what: Asked): void => void emit(FORWARD_SHOW_EVENT, what);

const idOf = (e: BuddyEntry) => `${e.server_id}:${e.channel_id}:${e.who?.key ?? ""}`;

function ForwardDialog({ forward, own, onClose }: { forward: Forward; own: string | null; onClose: () => void }) {
  const { state, dispatch } = useApp();
  const [picked, setPicked] = useState<string[]>([]), [find, setFind] = useState(""), [note, setNote] = useState("");
  const [busy, setBusy] = useState(false), [errors, setErrors] = useState<string[]>([]);
  const order = state.serverList.map((s) => s.id).filter((id) => state.servers[id]?.connected);
  // Only the open server's conversations are kept up to date: ask the others.
  useEffect(() => { for (const id of order) void api.listDms(id).then((payload) => dispatch({ type: "SET_DMS", serverId: id, payload }), () => {}); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const all = buildBuddyState(state.servers, order, own, null, true).entries;
  const chosen = all.filter((e) => picked.includes(idOf(e)));
  const shown = [...chosen, ...findEntries(all, find).filter((e) => !picked.includes(idOf(e)))].slice(0, 60);
  const open = chosen.filter((e) => e.kind === "channel" && !e.encrypted);

  const send = async () => {
    setBusy(true); setErrors([]);
    const failed: string[] = [];
    for (const to of chosen) {
      try {
        await deliver(forward, to, state.servers[to.server_id], note, (payload) => dispatch({ type: "OWN_SEALED_SENT", serverId: to.server_id, payload }));
        setPicked((p) => p.filter((id) => id !== idOf(to)));
      } catch (e) { failed.push(`${to.label}: ${e instanceof Error ? e.message : e}`); }
    }
    setBusy(false); setErrors(failed);
    if (failed.length === 0) { toast.success("Forwarded."); onClose(); }
  };

  return (
    <Dialog title="Forward" onClose={onClose} width={440}>
      <div className="group-dialog">
        <blockquote className="forward-what">
          {forward.text && <span>{forward.text}</span>}
          {forward.files.map((f) => <span key={f.file_id} className="forward-file"><Icon name="attach" />{f.name}</span>)}
        </blockquote>
        <input className="connect-input" type="search" autoFocus aria-label="Find a person or channel" placeholder="Find a person or channel" value={find} onChange={(e) => setFind(e.target.value)} />
        <div className="group-list">
          {shown.map((e) => (
            <label key={idOf(e)} className="group-person">
              {e.who ? <MemberAvatar className="dm-avatar-mini" serverId={e.server_id} publicKey={e.who.key} profileHash={e.who.profile} name={e.label} /> : <span className="group-face"><Icon name={e.group ? "people" : e.encrypted ? "lock" : "channel"} /></span>}
              <span className="group-name">{e.label}{order.length > 1 && <small> {e.server_name}</small>}</span>
              <input type="checkbox" checked={picked.includes(idOf(e))} disabled={busy || (picked.length >= MOST && !picked.includes(idOf(e)))} onChange={(x) => setPicked(x.target.checked ? [...picked, idOf(e)] : picked.filter((i) => i !== idOf(e)))} />
            </label>
          ))}
          {shown.length === 0 && <p className="settings-help">Nobody and nothing with that name.</p>}
        </div>
        <input className="connect-input" aria-label="Add a line of your own" placeholder="Add a line of your own" maxLength={1000} value={note} disabled={busy} onChange={(e) => setNote(e.target.value)} />
        {forward.locked && open.length > 0 && <p className="settings-help" role="status">This is from a private conversation. Everybody in {open.map((e) => `#${e.label}`).join(", ")} will be able to read it.</p>}
        {errors.map((e) => <div key={e} className="error-text" role="alert">{e}</div>)}
        <div className="group-foot"><button className="xp-button quiet" disabled={busy} onClick={onClose}>Cancel</button><button className="xp-button" disabled={busy || chosen.length === 0} onClick={() => void send()}>{busy ? "Sending..." : "Forward"}</button></div>
      </div>
    </Dialog>
  );
}

/** Lives in the main window, once. In messenger mode that window comes up for it and goes away after. */
export default function ForwardHost({ go }: { go: (s: MessengerScreen) => void }) {
  const { state } = useApp();
  const [at, setAt] = useState<{ forward: Forward; own: string | null; n: number } | null>(null), [asked, setAsked] = useState<Asked | null>(null);
  useEffect(() => { const un = listen<Asked>(FORWARD_SHOW_EVENT, (e) => setAsked({ ...e.payload })); return () => { void un.then((u) => u()); }; }, []);
  useEffect(() => {
    if (!asked) return;
    void getOwnPk().then((own) => {
      let forward = "forward" in asked ? asked.forward : null;
      if (!("forward" in asked)) {
        const v = state.servers[asked.server_id], m = v?.messages[asked.channel_id]?.find((x) => x.id === asked.message_id);
        if (m) forward = forwardOf(asked.server_id, m, publicKeyToString(m.author) === own, v.sealedDecrypts?.[m.id], v.dms.some((d) => d.channel.id === asked.channel_id));
      }
      if (!forward) return;
      setAt({ forward, own, n: Date.now() });
      go("dialog");
    });
  }, [asked]); // eslint-disable-line react-hooks/exhaustive-deps
  return at && <ForwardDialog key={at.n} forward={at.forward} own={at.own} onClose={() => { setAt(null); go("nothing"); }} />;
}
