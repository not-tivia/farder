import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import More from "./settings/More";
import { ServerChannelSelect } from "./ServerChannelSelect";

const SERVICES = { YouTube: "YouTube: a new video", Twitch: "Twitch: somebody goes live" };

/** Which channels on YouTube and Twitch the server watches, and where it tells about them. For who manages the server. */
export default function Follows({ serverId }: { serverId: string }) {
  const channels = useApp().state.servers[serverId]?.channels ?? [];
  const [now, setNow] = useState<api.Follows | null>(null);
  const [service, setService] = useState<api.FollowService>("YouTube"), [account, setAccount] = useState(""), [channel, setChannel] = useState<number | null>(null), [text, setText] = useState(""), [shorts, setShorts] = useState(false);
  const [clientId, setClientId] = useState(""), [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let here = true;
    const look = () => api.listFollows(serverId).then((f) => { if (here) setNow(f); }).catch((e) => { if (here) setError(String(e)); });
    void look();
    // The first answer of the service comes some seconds after adding one.
    const timer = window.setInterval(() => void look(), 15000);
    return () => { here = false; window.clearInterval(timer); };
  }, [serverId]);

  async function run(what: () => Promise<api.Follows>, after?: () => void) {
    setBusy(true); setError(null);
    try { setNow(await what()); after?.(); } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }
  const needsKey = service === "Twitch" && now?.twitch_ready === false;

  return (
    <>
      <p className="settings-help">The server looks every few minutes and posts a message when there is something new. Only your server asks YouTube and Twitch; they learn nothing about your members.</p>
      {now?.follows.map((f) => (
        <div key={f.id} className="organizer-row plan-row">
          <span className="plan-what">
            <span className="plan-text">{f.name}</span>
            <span className="settings-help">
              {f.service} in #{channels.find((c) => c.id === f.channel_id)?.name ?? "a deleted channel"}. {f.trouble ? <span className="error-text">{f.trouble}. It keeps trying.</span> : f.looked_at ? "Working." : "Not looked yet."}
            </span>
          </span>
          <button className="organizer-btn organizer-delete" disabled={busy} onClick={() => void run(() => api.removeFollow(serverId, f.id))}>Remove</button>
        </div>
      ))}
      <div className="connect-section">
        <label className="connect-label" htmlFor="follow-service">What to watch</label>
        <select id="follow-service" className="connect-input" value={service} onChange={(e) => { setService(e.target.value as api.FollowService); setAccount(""); setError(null); }}>
          {Object.entries(SERVICES).map(([v, l]) => <option key={v} value={v}>{l}</option>)}
        </select>
      </div>
      {needsKey ? (
        <>
          <p className="settings-help">Twitch only answers with a key of your own. You make it once:</p>
          <ol className="settings-help follow-steps">
            <li>Go to dev.twitch.tv/console and sign in. Twitch wants two-step sign-in turned on for that.</li>
            <li>Choose Register Your Application. Any name, http://localhost as the address, and Confidential as the type.</li>
            <li>Open it with Manage, press New Secret, and copy the client ID and the secret to here.</li>
          </ol>
          <div className="connect-section"><label className="connect-label" htmlFor="twitch-id">Client ID</label><input id="twitch-id" className="connect-input" autoComplete="off" value={clientId} onChange={(e) => setClientId(e.target.value)} /></div>
          <div className="connect-section"><label className="connect-label" htmlFor="twitch-secret">Client secret</label><input id="twitch-secret" className="connect-input" type="password" autoComplete="off" value={secret} onChange={(e) => setSecret(e.target.value)} /></div>
          <div className="connect-actions"><button className="xp-button" disabled={busy || !clientId.trim() || !secret.trim()} onClick={() => void run(() => api.setTwitchKey(serverId, clientId, secret), () => { setClientId(""); setSecret(""); })}>Save the key</button></div>
        </>
      ) : (
        <>
          <div className="connect-section">
            <label className="connect-label" htmlFor="follow-account">{service === "YouTube" ? "Channel ID" : "Name on Twitch"}</label>
            <input id="follow-account" className="connect-input" value={account} placeholder={service === "YouTube" ? "UC..." : "twitch.tv/name"} onChange={(e) => setAccount(e.target.value)} />
            {service === "YouTube" && <p className="settings-help">On YouTube, open the channel, press the line under its name for more, then Share channel, Copy channel ID.</p>}
          </div>
          <div className="connect-section"><label className="connect-label" htmlFor="follow-channel">Tell it in</label><ServerChannelSelect id="follow-channel" serverId={serverId} value={channel} onChange={setChannel} none="Choose a channel" /></div>
          <div className="connect-section">
            <label className="connect-label" htmlFor="follow-text">Message (can stay empty)</label>
            <textarea id="follow-text" className="connect-input" rows={2} maxLength={1000} value={text} placeholder={service === "YouTube" ? "{name} has a new video: {title} {link}" : "{name} is live with {game}: {title} {link}"} onChange={(e) => setText(e.target.value)} />
          </div>
          {service === "YouTube" && <label className="settings-check"><input type="checkbox" checked={shorts} onChange={(e) => setShorts(e.target.checked)} /> Short videos too</label>}
          <div className="connect-actions"><button className="xp-button" disabled={busy || !now || !account.trim() || channel == null} onClick={() => void run(() => api.addFollow(serverId, { service, account, channel_id: channel!, text, shorts }), () => { setAccount(""); setText(""); })}>Add</button></div>
          {service === "Twitch" && <More label="The key"><button className="xp-button quiet" disabled={busy} onClick={() => void run(() => api.setTwitchKey(serverId, "", ""))}>Take the Twitch key off this server</button></More>}
        </>
      )}
      {error && <div className="error-text">{error}</div>}
    </>
  );
}
