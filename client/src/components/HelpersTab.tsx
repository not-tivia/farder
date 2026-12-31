import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import Icon from "./Icon";
import RoleChecks from "./RoleChecks";
import CardForm from "./CardForm";
import Crowd from "./Crowd";
import Misuse from "./Misuse";
import Counting from "./Counting";
import CheckSettings from "./CheckSettings";
import GameSwitch from "./GameSwitch";
import LevelsSettings from "./LevelsSettings";
import RepeatingPosts from "./RepeatingPosts";
import Follows from "./Follows";
import Rules from "./Rules";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** What the server does by itself, so nobody has to add a bot for it (docs/modules/helpers.md). For who manages the server. */
export default function HelpersTab({ serverId }: { serverId: string }) {
  const roles = useApp().state.servers[serverId]?.roles ?? [];
  const [welcome, setWelcome] = useState<api.Welcome | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [posted, setPosted] = useState<string | null>(null);
  const [ask, setAsk] = useState<api.JoinQuestions | null>(null);
  const [log, setLog] = useState<{ days: number; said: { ok: boolean; text: string } | null } | null>(null);
  const [crowd, setCrowd] = useState<api.Crowd | null>(null);
  const [misuse, setMisuse] = useState<api.Misuse | null>(null);
  const [check, setCheck] = useState<api.NewcomerCheck | null>(null);
  const [games, setGames] = useState<boolean | null>(null);
  const [counting, setCounting] = useState<api.Counting | null>(null);
  const [levels, setLevels] = useState<api.LevelSettings | null>(null);
  const [askSaid, setAskSaid] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => { api.getHelpers(serverId).then((h) => { setWelcome(h.welcome); setAsk(h.questions); setCrowd(h.crowd ?? null); setMisuse(h.misuse ?? null); setGames(h.games ?? null); setCheck(h.check ?? null); setCounting(h.counting ?? null); setLevels(h.levels ?? null); setLog({ days: h.message_log?.days ?? 0, said: null }); }).catch((e) => setError(String(e))); }, [serverId]);
  const change = (part: Partial<api.Welcome>) => { setWelcome((w) => w && { ...w, ...part }); setSaved(false); };

  async function save() {
    if (!welcome) return;
    setBusy(true); setSaveError(null); setSaved(false);
    try { setWelcome((await api.setHelper(serverId, { Welcome: welcome })).welcome); setSaved(true); }
    catch (e) { setSaveError(String(e)); }
    finally { setBusy(false); }
  }

  const changeAsk = (part: Partial<api.JoinQuestions>) => { setAsk((q) => q && { ...q, ...part }); setAskSaid(null); };
  async function saveQuestions() {
    if (!ask) return;
    setBusy(true); setAskSaid(null);
    try { setAsk((await api.setHelper(serverId, { Questions: ask })).questions); setAskSaid({ ok: true, text: "Saved!" }); }
    catch (e) { setAskSaid({ ok: false, text: String(e) }); }
    finally { setBusy(false); }
  }

  async function saveLog() {
    if (!log) return;
    setBusy(true);
    try { setLog({ days: (await api.setHelper(serverId, { MessageLog: { days: log.days } })).message_log?.days ?? 0, said: { ok: true, text: "Saved!" } }); }
    catch (e) { setLog({ ...log, said: { ok: false, text: String(e) } }); }
    finally { setBusy(false); }
  }

  if (error) return <div className="settings-tab-content"><div className="error-text">{error}</div></div>;
  if (!welcome || !ask || !log) return null;
  return (
    <div className="settings-tab-content">
      <p className="settings-help">Things the server does by itself. No bot is needed, and nobody else reads along.</p>

      <details className="helper"><summary className="helper-title">When somebody joins or leaves</summary>
      <div className="connect-section">
        <label className="connect-label" htmlFor="welcome-channel">Channel for these messages</label>
        <ServerChannelSelect id="welcome-channel" serverId={serverId} value={welcome.channel} onChange={(channel) => change({ channel })} none="None" />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="welcome-text">Message when somebody joins</label>
        <textarea id="welcome-text" className="connect-input" rows={2} maxLength={1000} value={welcome.text} placeholder="Welcome {name}! You are number {count}." onChange={(e) => change({ text: e.target.value })} />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="welcome-goodbye">Message when somebody leaves</label>
        <textarea id="welcome-goodbye" className="connect-input" rows={2} maxLength={1000} value={welcome.goodbye} placeholder="{name} has left." onChange={(e) => change({ goodbye: e.target.value })} />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="welcome-private">Private message to the new member</label>
        <textarea id="welcome-private" className="connect-input" rows={3} maxLength={1000} value={welcome.private_text} placeholder="Hi {name}, good to have you at {server}. Please read the rules first." onChange={(e) => change({ private_text: e.target.value })} />
        <p className="settings-help">{"{name}"} becomes the person&apos;s name, {"{server}"} the name of this server, and {"{count}"} the number of members. A message you leave empty is not sent.</p>
      </div>
      <div className="connect-section">
        <label className="connect-label">Roles everybody gets when they join</label>
        <RoleChecks roles={roles} chosen={welcome.roles} onChange={(ids) => change({ roles: ids })} />
      </div>
      <div className="connect-actions"><button className="xp-button" disabled={busy} onClick={() => void save()}>{busy ? "Saving..." : "Save"}</button></div>
      {saveError && <div className="error-text">{saveError}</div>}
      {saved && <div className="success-text">Saved!</div>}

      </details>

      <details className="helper"><summary className="helper-title">Questions before somebody is let in</summary>
      <p className="settings-help">Asked of people who come with an invite that needs approval (choose that when you make the invite). Who may remove members sees the answers above the member list, next to the buttons for letting somebody in or not.</p>
      <div className="connect-section">
        <label className="connect-label" htmlFor="ask-text">Text above the questions</label>
        <textarea id="ask-text" className="connect-input" rows={2} maxLength={1000} value={ask.text} placeholder="Tell us a little about yourself." onChange={(e) => changeAsk({ text: e.target.value })} />
      </div>
      {ask.questions.map((q, i) => (
        <div className="connect-section" key={i}>
          <label className="connect-label" htmlFor={`ask-${i}`}>Question {i + 1}</label>
          <div className="helper-line">
            <input id={`ask-${i}`} className="connect-input" maxLength={200} value={q} onChange={(e) => changeAsk({ questions: ask.questions.map((x, n) => (n === i ? e.target.value : x)) })} />
            <button className="xp-button" aria-label={`Remove question ${i + 1}`} title="Remove" onClick={() => changeAsk({ questions: ask.questions.filter((_, n) => n !== i) })}><Icon name="remove" slot="question-remove" /></button>
          </div>
        </div>
      ))}
      <div className="connect-actions">
        {ask.questions.length < 5 && <button className="xp-button" onClick={() => changeAsk({ questions: [...ask.questions, ""] })}>Add a question</button>}
        <button className="xp-button" disabled={busy} onClick={() => void saveQuestions()}>Save questions</button>
      </div>
      {askSaid && <div className={askSaid.ok ? "success-text" : "error-text"}>{askSaid.text}</div>}

      </details>

      {check && <details className="helper"><summary className="helper-title">A check before somebody new can write</summary><CheckSettings serverId={serverId} start={check} /></details>}

      {crowd && <details className="helper"><summary className="helper-title">When too many people join at once</summary><Crowd serverId={serverId} start={crowd} /></details>}

      {misuse && <details className="helper"><summary className="helper-title">When somebody's messages keep being stopped</summary><Misuse serverId={serverId} start={misuse} /></details>}

      <details className="helper"><summary className="helper-title">Roles people pick themselves</summary>
      <p className="settings-help">Posts a message with a button for each role. People press a button to get the role, and again to give it back. To change the menu later, press the gear on it in the channel.</p>
      <CardForm kind="roles" serverId={serverId} onDone={() => setPosted("roles")} />
      {posted === "roles" && <div className="success-text">Posted!</div>}
      </details>

      <details className="helper"><summary className="helper-title">Suggestions with votes</summary>
      <p className="settings-help">Posts a message with a button. Members press it and write an idea, everybody votes for or against it, and you mark it as planned, done or declined.</p>
      <CardForm kind="suggestions" serverId={serverId} onDone={() => setPosted("suggestions")} />
      {posted === "suggestions" && <div className="success-text">Posted!</div>}
      </details>

      {levels && <details className="helper"><summary className="helper-title">Levels for writing</summary><LevelsSettings serverId={serverId} start={levels} /></details>}

      {games !== null && <details className="helper"><summary className="helper-title">Dice and games</summary><GameSwitch serverId={serverId} start={games} /></details>}
      {counting && <details className="helper"><summary className="helper-title">Counting together</summary><Counting serverId={serverId} start={counting} /></details>}

      <details className="helper"><summary className="helper-title">Tickets: private help</summary>
      <p className="settings-help">Posts a message with a button. Whoever presses it gets a private chat with everybody who has one of the roles you choose (at most 24 people). Nobody else can read it, not even the owner of the server without such a role. A closed ticket is deleted after a week.</p>
      <CardForm kind="tickets" serverId={serverId} onDone={() => setPosted("tickets")} />
      {posted === "tickets" && <div className="success-text">Posted!</div>}
      </details>

      <details className="helper"><summary className="helper-title">When this happens, do that</summary><Rules serverId={serverId} /></details>

      <details className="helper"><summary className="helper-title">Messages that repeat</summary><RepeatingPosts serverId={serverId} /></details>

      <details className="helper"><summary className="helper-title">New videos and live streams</summary><Follows serverId={serverId} /></details>

      <details className="helper"><summary className="helper-title">Keep edited and deleted messages</summary>
      <p className="settings-help">So moderators can see what somebody said before they changed or deleted it. They find it under Reports, only for channels they can read. It counts for what is written after you turn it on. Private messages, group chats and encrypted channels are never kept, and neither are files.</p>
      <p className="settings-help">Every member can see that this is on: when they delete a message, and in their settings under Privacy.</p>
      <div className="connect-section">
        <label className="connect-label" htmlFor="log-days">Keep them for</label>
        <select id="log-days" className="connect-input" value={log.days} onChange={(e) => setLog({ days: Number(e.target.value), said: null })}>
          {[...new Set([0, 1, 7, 30, log.days])].sort((a, b) => a - b).map((d) => <option key={d} value={d}>{d === 0 ? "Not at all" : d === 1 ? "1 day" : `${d} days`}</option>)}
        </select>
        {log.days === 0 && <p className="settings-help">Saving this also deletes what was kept so far.</p>}
      </div>
      <div className="connect-actions"><button className="xp-button" disabled={busy} onClick={() => void saveLog()}>{busy ? "Saving..." : "Save"}</button></div>
      {log.said && <div className={log.said.ok ? "success-text" : "error-text"}>{log.said.text}</div>}
      </details>
    </div>
  );
}
