// Translated channel names, categories, topics and events, in memory only. See docs/modules/translation-names.md.

import { getTranslationSettings, listLocalModels, onTranslationChange } from "./api";
import { translate } from "./engine";
import { fit, pickSource, serverLanguage, words } from "./names";
import type { TranslationSettings } from "./types";

let settings: TranslationSettings | null = null;
let installed: string[] = [];
let version = 0;
const listeners = new Set<() => void>();
/** By language pair and text. null: being translated, or nothing to show for it. */
const done = new Map<string, string | null>();

function changed() {
  version++;
  for (const l of listeners) l();
}

let round = 0;
async function load() {
  const mine = ++round;
  try {
    const s = await getTranslationSettings();
    const models = s.enabled && s.names ? await listLocalModels() : [];
    if (mine !== round) return;
    settings = s;
    installed = models.filter((m) => m.pair.trg === s.default_target).map((m) => m.pair.src);
    // What failed may work with the new languages.
    for (const [k, v] of done) if (v === null) done.delete(k);
    changed();
  } catch (e) {
    console.error("[names] translation settings:", e);
  }
}

let started = false;
export function subscribe(l: () => void): () => void {
  if (!started) {
    started = true;
    onTranslationChange(() => void load());
    void load();
  }
  listeners.add(l);
  return () => { listeners.delete(l); };
}

/** Forget them, with the translated messages (`clearAll` in store.ts); what is on screen is translated again. */
export function clearNames(): void {
  done.clear();
  changed();
}

export const getVersion = () => version;

const keyOf = (src: string, trg: string, text: string) => `${src}>${trg}>${text}`;

/** Everything with a name on a server. */
export interface Server { channels: { name: string; topic: string | null; channel_type: string }[]; categories: { name: string }[] }

/** Found once for each state of a server's channels, not for every name in it. */
const found = new WeakMap<object, { categories: object; trg: string; lang: string | null }>();
function languageOf(s: Server, trg: string): string | null {
  const had = found.get(s.channels);
  if (had && had.categories === s.categories && had.trg === trg) return had.lang;
  const open = s.channels.filter((c) => c.channel_type !== "Dm" && c.channel_type !== "Thread");
  const lang = serverLanguage([...open, ...s.categories].map((c) => c.name), open.flatMap((c) => c.topic ?? []), trg);
  found.set(s.channels, { categories: s.categories, trg, lang });
  return lang;
}

/** What to translate for this text on this server, or null. */
export function planFor(serverId: string, text: string, server: Server | undefined): { src: string; trg: string } | null {
  if (!settings?.enabled || !settings.names || !installed.length) return null;
  const trg = settings.default_target;
  const src = pickSource(text, { target: trg, installed, chosen: settings.server_languages[serverId] ?? null, found: server ? languageOf(server, trg) : null });
  return src ? { src, trg } : null;
}

export function translated(plan: { src: string; trg: string } | null, text: string): string | null {
  return plan ? done.get(keyOf(plan.src, plan.trg, text)) ?? null : null;
}

export function want(plan: { src: string; trg: string }, text: string): void {
  const key = keyOf(plan.src, plan.trg, text);
  if (done.has(key)) return;
  done.set(key, null);
  translate(words(text).core, plan, "name")
    .then((t) => {
      const shown = fit(text, t);
      if (shown && done.has(key)) { done.set(key, shown); changed(); }
    })
    .catch((e) => console.error("[names] not translated:", e));
}
