import { useEffect, useRef, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { isE2eeChannel, type RoleInfo } from "../lib/types";
import { isFreeRole } from "../lib/permissions";
import { EXAMPLES, isKnown, missing, part, ruleWords, stepsFor, timeWords, TIMES, WHEN, withWhen, wordsOf } from "../lib/rules";
import Icon from "./Icon";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** "When this happens, do that" (docs/modules/rules.md). For who manages the server. */
export default function Rules({ serverId }: { serverId: string }) {
  const server = useApp().state.servers[serverId], channels = server?.channels ?? [], roles = server?.roles ?? [];
  const [rules, setRules] = useState<api.RuleInfo[] | null>(null);
  const [form, setForm] = useState<{ id: number | null; rule: api.Rule } | null>(null);
  const [deleting, setDeleting] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { api.listRules(serverId).then(setRules).catch((e) => setError(String(e))); }, [serverId]);

  async function run(what: () => Promise<api.RuleInfo[]>, after?: () => void) {
    setBusy(true); setError(null); setDeleting(null);
    try { setRules(await what()); after?.(); } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }
  const sentence = (rule: api.Rule) => ruleWords(rule, (id) => `#${channels.find((c) => c.id === id)?.name ?? "a deleted channel"}`, (id) => { const r = roles.find((r) => r.id === id); return r ? `"${r.name}"` : "that is deleted"; });

  return (
    <>
      <p className="settings-help">Rules you put together yourself: something happens, and the server does something. A rule can do no more than you may do yourself, and it never listens in private or encrypted chats.</p>
      {rules?.map((r) => (
        <div key={r.id} className="organizer-row plan-row">
          <span className="plan-what">
            <span className="plan-text">{r.rule.name}{!r.on && " (off)"}</span>
            <span className="settings-help">{sentence(r.rule)}</span>
            {r.on && r.trouble && <span className="error-text">Not working: {r.trouble}.</span>}
          </span>
          <button className="organizer-btn" disabled={busy} onClick={() => void run(() => api.switchRule(serverId, r.id, !r.on))}>{r.on ? "Turn off" : "Turn on"}</button>
          <button className="organizer-btn" disabled={busy || !isKnown(r.rule)} title={isKnown(r.rule) ? undefined : "Made with a newer version of the app"} onClick={() => { setError(null); setForm({ id: r.id, rule: r.rule }); }}>Change</button>
          <button className="organizer-btn organizer-delete" disabled={busy} onClick={() => { if (deleting === r.id) void run(() => api.removeRule(serverId, r.id), () => setForm((f) => (f?.id === r.id ? null : f))); else setDeleting(r.id); }}>{deleting === r.id ? "Really delete" : "Delete"}</button>
        </div>
      ))}
      {form ? <RuleForm key={form.id ?? "new"} serverId={serverId} roles={roles} start={form.rule} isNew={form.id == null} busy={busy} onCancel={() => { setForm(null); setError(null); }} onSave={(rule) => void run(() => api.saveRule(serverId, form.id, rule), () => setForm(null))} /> : rules && (
        <div className="connect-section">
          <label className="connect-label" htmlFor="rule-start">Make a new rule</label>
          <select id="rule-start" className="connect-input" value="" onChange={(e) => setForm({ id: null, rule: EXAMPLES[Number(e.target.value)][1] })}>
            <option value="" disabled>Choose what comes closest</option>
            {EXAMPLES.map(([what], i) => <option key={what} value={i}>{what}</option>)}
          </select>
        </div>
      )}
      {error && <div className="error-text">{error}</div>}
    </>
  );
}

function RuleForm({ serverId, roles, start, isNew, busy, onSave, onCancel }: { serverId: string; roles: RoleInfo[]; start: api.Rule; isNew: boolean; busy: boolean; onSave: (rule: api.Rule) => void; onCancel: () => void }) {
  const channels = (useApp().state.servers[serverId]?.channels ?? []).filter((c) => (c.channel_type === "Text" || c.channel_type === "Announcement") && !isE2eeChannel(c));
  const [rule, setRule] = useState(start);
  // It opens below the list, which can be long.
  const top = useRef<HTMLDivElement>(null);
  useEffect(() => { top.current?.scrollIntoView({ block: "start" }); }, []);
  // As typed: a comma at the end would vanish while writing.
  const [typed, setTyped] = useState(start.when.words.join(", "));
  const { when, steps } = rule, lacks = missing(rule), possible = stepsFor(when.kind);
  const change = (more: Partial<api.RulePart>) => setRule((r) => ({ ...r, when: { ...r.when, ...more } }));
  const step = (i: number, more: Partial<api.RulePart>) => setRule((r) => ({ ...r, steps: r.steps.map((s, n) => (n === i ? { ...s, ...more } : s)) }));
  // One that a rule names already stays listed, also when a rule may not give it any more: the server then says why.
  const pick = (id: string, value: number | null, onChange: (role: number) => void, given: boolean) => (
    <select id={id} className="connect-input" value={value ?? ""} onChange={(e) => onChange(Number(e.target.value))}>
      <option value="" disabled>Choose a role</option>
      {value != null && !roles.some((r) => r.id === value) && <option value={value}>A deleted role</option>}
      {roles.filter((r) => r.name !== "@everyone" && (!given || isFreeRole(r) || r.id === value)).map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
    </select>
  );

  return (
    <div ref={top} className="rule-form" role="group" aria-label={isNew ? "New rule" : "Change the rule"}>
      <div className="connect-section"><label className="connect-label" htmlFor="rule-name">Name of the rule</label><input id="rule-name" className="connect-input" maxLength={60} value={rule.name} onChange={(e) => setRule({ ...rule, name: e.target.value })} /></div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="rule-when">When</label>
        <select id="rule-when" className="connect-input" value={when.kind} onChange={(e) => setRule(withWhen(rule, e.target.value))}>{WHEN.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
      </div>
      {when.kind === "says" && (
        <>
          <div className="connect-section">
            <label className="connect-label" htmlFor="rule-words">Words to look for, with commas between them</label>
            <input id="rule-words" className="connect-input" value={typed} placeholder="opening hours, when are you open" onChange={(e) => { setTyped(e.target.value); change({ words: wordsOf(e.target.value) }); }} />
            <p className="settings-help">Whole words, in small or capital letters. A star at the end stands for anything: play* also finds playing.</p>
          </div>
          <div className="connect-section">
            <label className="connect-label">Only in these channels (none chosen: in all of them)</label>
            <div className="role-checks">
              {channels.map((c) => <label key={c.id} className="settings-check"><input type="checkbox" checked={when.channels.includes(c.id)} onChange={(e) => change({ channels: e.target.checked ? [...when.channels, c.id] : when.channels.filter((x) => x !== c.id) })} /><span>#{c.name}</span></label>)}
              {when.channels.filter((id) => !channels.some((c) => c.id === id)).map((id) => <label key={id} className="settings-check"><input type="checkbox" checked onChange={() => change({ channels: when.channels.filter((x) => x !== id) })} /><span>A channel that is gone or encrypted</span></label>)}
            </div>
          </div>
        </>
      )}
      {(when.kind === "gets_role" || when.kind === "loses_role") && <div className="connect-section"><label className="connect-label" htmlFor="rule-role">Which role</label>{pick("rule-role", when.role, (role) => change({ role }), false)}</div>}

      {steps.map((s, i) => (
        <div key={i} className="rule-step">
          <div className="connect-section">
            <label className="connect-label" htmlFor={`rule-do-${i}`}>{i ? "And then" : "Then"}</label>
            <div className="helper-line">
              <select id={`rule-do-${i}`} className="connect-input" value={s.kind} onChange={(e) => step(i, { kind: e.target.value, role: null, minutes: e.target.value === "timeout" ? 10 : 0 })}>{possible.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
              {steps.length > 1 && <button className="xp-button" aria-label={`Take out step ${i + 1}`} title="Take out" onClick={() => setRule({ ...rule, steps: steps.filter((_, n) => n !== i) })}><Icon name="remove" slot="rule-step-remove" /></button>}
            </div>
          </div>
          {s.kind === "say" && <div className="connect-section"><label className="connect-label" htmlFor={`rule-in-${i}`}>In</label><ServerChannelSelect id={`rule-in-${i}`} serverId={serverId} value={s.channels[0] ?? null} onChange={(c) => step(i, { channels: c == null ? [] : [c] })} none={when.kind === "says" ? "The channel it was written in" : "Choose a channel"} /></div>}
          {(s.kind === "say" || s.kind === "tell") && <div className="connect-section"><label className="connect-label" htmlFor={`rule-text-${i}`}>Message</label><textarea id={`rule-text-${i}`} className="connect-input" rows={2} maxLength={1000} value={s.text} onChange={(e) => step(i, { text: e.target.value })} /></div>}
          {(s.kind === "give_role" || s.kind === "take_role") && <div className="connect-section"><label className="connect-label" htmlFor={`rule-role-${i}`}>Which role</label>{pick(`rule-role-${i}`, s.role, (role) => step(i, { role }), true)}<p className="settings-help">Roles with power over other people are not in this list: a rule never gives them out.</p></div>}
          {s.kind === "timeout" && <div className="connect-section"><label className="connect-label" htmlFor={`rule-time-${i}`}>For how long</label><select id={`rule-time-${i}`} className="connect-input" value={s.minutes} onChange={(e) => step(i, { minutes: Number(e.target.value) })}>{[...new Set([...TIMES.map(([m]) => m), s.minutes])].sort((a, b) => a - b).map((m) => <option key={m} value={m}>{timeWords(m)}</option>)}</select></div>}
        </div>
      ))}
      {steps.length < 6 && <div className="connect-actions"><button className="xp-button quiet" onClick={() => setRule({ ...rule, steps: [...steps, part(possible[0][0])] })}>Do something more</button></div>}
      {steps.some((s) => s.kind === "say" || s.kind === "tell") && <p className="settings-help">{"{name}"} becomes the person&apos;s name, {"{server}"} the name of this server, {"{count}"} the number of members{when.kind === "says" && <>, and {"{channel}"} where it was written</>}.</p>}
      {steps.some((s) => s.kind === "stop_message" || s.kind === "timeout") && <p className="settings-help">This leaves the owner alone, you, and everybody whose role is not below yours.</p>}
      <div className="connect-actions">
        <button className="xp-button" disabled={busy || !!lacks} onClick={() => onSave(rule)}>{busy ? "Saving..." : "Save the rule"}</button>
        <button className="xp-button quiet" disabled={busy} onClick={onCancel}>Cancel</button>
      </div>
      {lacks && <p className="settings-help">{lacks}</p>}
    </div>
  );
}
