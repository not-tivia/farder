import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { EVERY, momentOf, timesFor } from "../lib/repeat";
import PlanList from "./PlanList";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** Messages the server posts again and again, and the events that repeat. For who manages the server. */
export default function RepeatingPosts({ serverId }: { serverId: string }) {
  const [plans, setPlans] = useState<api.PlanInfo[] | null>(null);
  const [channel, setChannel] = useState<number | null>(null);
  const [text, setText] = useState(""), [date, setDate] = useState(""), [time, setTime] = useState(""), [every, setEvery] = useState<api.Every>("Day");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const show = (all: api.PlanInfo[]) => setPlans(all.filter((p) => !("Reminder" in p.what)));
  useEffect(() => { api.listPlans(serverId).then(show).catch((e) => setError(String(e))); }, [serverId]);
  const first = momentOf(date, time);

  async function add() {
    if (channel == null || !first) return;
    setBusy(true); setError(null);
    try { show(await api.makePlan(serverId, channel, { Post: { text } }, every, timesFor(first, every))); setText(""); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <>
      <p className="settings-help">The server posts a message at a fixed time, for a year from the first one. Events that repeat are in this list too; those are made with the event command in a channel.</p>
      {plans && <PlanList serverId={serverId} plans={plans} onChange={show} />}
      <div className="connect-section">
        <label className="connect-label" htmlFor="post-channel">Channel</label>
        <ServerChannelSelect id="post-channel" serverId={serverId} value={channel} onChange={setChannel} none="Choose a channel" />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="post-text">Message</label>
        <textarea id="post-text" className="connect-input" rows={2} maxLength={2000} value={text} placeholder="Good morning! What are you playing today?" onChange={(e) => setText(e.target.value)} />
      </div>
      <div className="connect-section repeat-row">
        <label className="connect-label">First day<input className="connect-input" type="date" value={date} onChange={(e) => setDate(e.target.value)} /></label>
        <label className="connect-label">Time (yours)<input className="connect-input" type="time" value={time} onChange={(e) => setTime(e.target.value)} /></label>
        <label className="connect-label">How often<select className="connect-input" value={every} onChange={(e) => setEvery(e.target.value as api.Every)}>{EVERY.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
      </div>
      <div className="connect-actions"><button className="xp-button" disabled={busy || channel == null || !text.trim() || !first} onClick={() => void add()}>{busy ? "Saving..." : "Start"}</button></div>
      {error && <div className="error-text">{error}</div>}
    </>
  );
}
