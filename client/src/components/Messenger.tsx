import { showGroup } from "./GroupHost";
import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { parseInviteLink } from "../lib/invite";
import { changeLayout } from "../lib/layoutWindow";
import { refreshServerClasses } from "../lib/refreshServerClasses";
import type { MessengerScreen } from "../lib/buddy";
import InviteDialog from "./InviteDialog";
import More from "./settings/More";
import SettingsModal from "./settings/SettingsModal";
import TitleBar from "./TitleBar";

/**
 * Messenger mode's main window: only the screens the buddy list asks for (settings, adding somebody). Farder itself keeps running in
 * this window, out of sight. Servers are never mentioned: a friends' server is "your circle" here.
 * `alone`: nothing else in the window draws the title bar.
 */
export default function Messenger({ screen, go, alone }: { alone?: boolean; screen: MessengerScreen; go: (s: MessengerScreen) => void }) {
  const done = () => go("nothing");
  return (
    <div className="messenger-panel">
      {alone && <TitleBar />}
      {screen === "add" ? <AddSomeone onApps={() => go("apps")} onDone={done} /> : (
        <div className="messenger-idle">
          <p>Farder is a messenger now: your people are in the buddy list.</p>
          <button className="xp-button" onClick={() => { api.openBuddyList().then(done).catch(() => {}); }}>Open the buddy list</button>
          <button className="xp-button quiet" onClick={() => go("settings")}>Your settings</button>
          <button className="xp-button quiet" onClick={() => changeLayout("full")}>Use the full window again</button>
        </div>
      )}
      {(screen === "settings" || screen === "apps" || screen === "look") && (
        <SettingsModal key={screen} start={screen === "apps" ? "buddy" : screen === "look" ? "layout" : "appearance"} onClose={done} />
      )}
    </div>
  );
}

function AddSomeone({ onApps, onDone }: { onApps: () => void; onDone: () => void }) {
  const { state, dispatch } = useApp();
  const [link, setLink] = useState("");
  const [own, setOwn] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [inviting, setInviting] = useState(false);
  useEffect(() => { api.getPublicKey().then(setOwn).catch(() => {}); }, []);

  function join() {
    const l = link.trim();
    if (!parseInviteLink(l).address) { setError("That is not a Farder invite link. Ask your friend to send it again."); return; }
    setError(null); setLink("");
    dispatch({ type: "OPEN_JOIN_CONFIRM", link: l });
  }

  /** Farder people meet on a server. Whoever has none of their own gets one here, without having to know that. */
  async function invite() {
    setBusy(true); setError(null);
    try {
      const mine = state.serverList.filter((s) => own && state.servers[s.id]?.ownerPublicKey === own);
      let id = (mine.find((s) => s.id === state.activeServerId) ?? mine[0])?.id;
      if (!id) {
        const name = (await api.getDisplayName().catch(() => null)) ?? "My";
        const { address, ...made } = await api.createLocalServer(`${name}'s circle`, "friend-group", "invite-only");
        dispatch({ type: "SERVER_ADDED", serverId: address, payload: made });
        refreshServerClasses(address, dispatch, api);
        dispatch({ type: "SET_MEMBERS", serverId: address, payload: await api.getMembers(address) });
        id = address;
      }
      dispatch({ type: "SET_ACTIVE_SERVER", serverId: id });
      setInviting(true);
    } catch (e) { setError(String(e)); } finally { setBusy(false); }
  }

  return (
    <div className="messenger-add">
      <h2>Add someone</h2>
      <section>
        <h3>They sent you a link</h3>
        <div className="messenger-row">
          <input className="connect-input" aria-label="Invite link" placeholder="https://farder.xyz/join/..." value={link} onChange={(e) => setLink(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && link.trim()) join(); }} />
          <button className="xp-button" disabled={!link.trim()} onClick={join}>Add</button>
        </div>
      </section>
      <section>
        <h3>Invite a friend</h3>
        <p>Make a link and send it to them. When they open it, you are in each other's list.</p>
        <button className="xp-button" disabled={busy} onClick={() => void invite()}>{busy ? "One moment..." : "Make a link"}</button>
        <More>Everybody you invite this way is in the same circle and can see and write to each other. The circle runs on this computer, so messages in it only arrive while Farder is open here. It can also run on a computer that is always on.</More>
      </section>
      <section>
        <h3>Group chat</h3>
        <p>Write with several of your people at once, up to ten. Only they can read it.</p>
        <button className="xp-button" onClick={() => showGroup(null, null)}>Make a group</button>
      </section>
      <section>
        <h3>People from other apps</h3>
        <p>Discord, Twitter, Signal and others can be in the same list.</p>
        <button className="xp-button quiet" onClick={onApps}>Choose apps</button>
      </section>
      {error && <div className="error-text">{error}</div>}
      <div className="messenger-foot"><button className="xp-button quiet" onClick={onDone}>Done</button></div>
      {inviting && <InviteDialog onClose={() => setInviting(false)} />}
    </div>
  );
}
