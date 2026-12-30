import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { compared, lastDays, niceTop } from "../lib/statistics";

const many = (n: number, one: string, more = one + "s") => `${n.toLocaleString()} ${n === 1 ? one : more}`;
const hour = (h: number) => new Date(2000, 0, 1, h).toLocaleTimeString([], { hour: "numeric" });

/** One row of columns. Pointing at one says its number in the line above; all numbers stand in the table below too. */
function Columns({ title, values, names, say, ends }: { title: string; values: number[]; names: string[]; say: (n: number) => string; ends: string[] }) {
  const [at, setAt] = useState<number | null>(null);
  const top = niceTop(values), most = values.indexOf(Math.max(...values));
  return <div className="connect-section stat-chart" role="group" aria-label={title}>
    <div className="stat-head"><span className="connect-label">{title}</span><span className="stat-said">{at !== null ? `${names[at]}: ${say(values[at])}` : values[most] ? `Most: ${names[most]}, ${say(values[most])}` : ""}</span></div>
    <div className="stat-plot" aria-hidden="true" onMouseLeave={() => setAt(null)}>
      <div className="stat-scale"><span>{top.toLocaleString()}</span><span>{(top / 2).toLocaleString()}</span><span>0</span></div>
      <div className="stat-columns">{values.map((v, i) => <div key={i} className={`stat-slot${at === i ? " on" : ""}`} onMouseEnter={() => setAt(i)}><div style={{ height: v ? `max(2px, ${(v / top) * 100}%)` : 0 }} /></div>)}</div>
    </div>
    <div className="stat-ends" aria-hidden="true">{ends.map((e, i) => <span key={i}>{e}</span>)}</div>
  </div>;
}

/** How busy the server is (docs/modules/statistics.md), in Server Settings. */
export default function StatisticsTab({ serverId }: { serverId: string }) {
  const channels = useApp().state.servers[serverId]?.channels ?? [];
  const [days, setDays] = useState(30);
  const [found, setFound] = useState<{ days: number; at: Date; s: api.Statistics } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    setError(null);
    api.getStatistics(serverId, days).then((s) => { if (!gone) setFound({ days, at: new Date(), s }); }).catch((e) => { if (!gone) { setFound(null); setError(String(e)); } });
    return () => { gone = true; };
  }, [serverId, days]);

  const s = found?.s, dates = found && s ? lastDays(s.days.length, found.at) : [];
  const names = dates.map((d) => d.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" }));
  const ends = dates.length ? [dates[0].toLocaleDateString([], { month: "short", day: "numeric" }), "Today"] : [];
  const joined = s?.days.reduce((n, d) => n + d.joined, 0) ?? 0, most = s?.channels[0]?.[1] ?? 1;
  return <>
    <div className="stat-choice" role="group" aria-label="How far back">{[7, 30, 90].map((n) => <button key={n} className="xp-button quiet" aria-pressed={days === n} onClick={() => setDays(n)}>{n} days</button>)}</div>
    {error && <div className="error-text">{error}</div>}
    {!s && !error && <p className="settings-help">Loading...</p>}
    {s && found && <>
      <div className="stat-tiles">
        <div><span>Messages</span><strong>{s.messages.toLocaleString()}</strong><small>{compared(s.messages, s.messages_before, found.days)}</small></div>
        <div><span>People who wrote</span><strong>{s.people.toLocaleString()}</strong><small>of {many(s.members, "member")} now</small></div>
        <div><span>New members</span><strong>{joined.toLocaleString()}</strong><small>who are still here</small></div>
      </div>
      <Columns title="Messages each day" values={s.days.map((d) => d.messages)} names={names} say={(n) => many(n, "message")} ends={ends} />
      <Columns title="People who wrote each day" values={s.days.map((d) => d.people)} names={names} say={(n) => many(n, "person", "people")} ends={ends} />
      <Columns title="Messages by the hour of the day" values={s.hours} names={s.hours.map((_, h) => hour(h))} say={(n) => many(n, "message")} ends={[0, 6, 12, 18, 23].map(hour)} />
      {s.channels.length > 0 && <div className="connect-section"><span className="connect-label">Busiest channels</span>
        <div className="stat-bars">{s.channels.map(([id, n]) => <div key={id}><span className="stat-name">{channels.find((c) => c.id === id)?.name ?? "A channel that is gone"}</span><span className="stat-bar"><span style={{ width: `${(n / most) * 100}%` }} /></span><span className="stat-number">{n.toLocaleString()}</span></div>)}</div></div>}
      <details className="helper"><summary className="connect-label">As a table</summary>
        <table className="stat-table"><thead><tr><th>Day</th><th>Messages</th><th>People who wrote</th><th>New members</th></tr></thead>
          <tbody>{s.days.map((d, i) => <tr key={i}><td>{names[i]}</td><td>{d.messages}</td><td>{d.people}</td><td>{d.joined}</td></tr>).reverse()}</tbody></table>
        <table className="stat-table"><thead><tr><th>Hour</th><th>Messages</th></tr></thead><tbody>{s.hours.map((n, h) => <tr key={h}><td>{hour(h)}</td><td>{n}</td></tr>)}</tbody></table></details>
      <p className="settings-help">Counted now, from the messages that are still there, in the channels you can see. Bots, private messages and deleted messages do not count. Nothing is written down for this, and nobody is named. Everybody who may change the server&apos;s settings can see this page.</p>
    </>}
  </>;
}
