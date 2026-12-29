import type { Rule, RulePart } from "./tauri-bridge";

export const part = (kind: string, more: Partial<RulePart> = {}): RulePart => ({ kind, channels: [], role: null, words: [], text: "", minutes: 0, ...more });

export const WHEN: [string, string][] = [
  ["says", "somebody writes a word"], ["joins", "somebody joins"], ["leaves", "somebody leaves"], ["gets_role", "somebody gets a role"], ["loses_role", "somebody loses a role"],
];
const DO: [string, string][] = [
  ["say", "Write a message"], ["tell", "Send them a private message"], ["give_role", "Give them a role"], ["take_role", "Take a role away"],
  ["stop_message", "Do not let the message through"], ["timeout", "Do not let them write for a while"],
];

/** What can be done then. The server refuses the rest (`rules.rs` `tidy`). */
export const stepsFor = (when: string) => DO.filter(([k]) => when === "leaves" ? k === "say" : when === "says" || (k !== "stop_message" && k !== "timeout"));

export const TIMES: [number, string][] = [[5, "5 minutes"], [10, "10 minutes"], [60, "1 hour"], [1440, "1 day"], [10080, "1 week"]];
export const timeWords = (minutes: number) => TIMES.find(([m]) => m === minutes)?.[1] ?? (minutes % 60 ? `${minutes} minutes` : `${minutes / 60} hours`);

/** A start, so nobody has to begin with an empty form. */
export const EXAMPLES: [string, Rule][] = [
  ["Answer a question that comes up often", { name: "Opening hours", when: part("says", { words: ["opening hours"] }), steps: [part("say", { text: "We are open from nine to five, {name}." })] }],
  ["Stop messages with certain words, and give a break", { name: "No scams", when: part("says", { words: ["free nitro"] }), steps: [part("stop_message"), part("timeout", { minutes: 10 }), part("tell", { text: "Your message in {channel} was stopped, and you cannot write for 10 minutes. If it was a mistake, ask one of us." })] }],
  ["Say something nice when somebody gets a role", { name: "New supporter", when: part("gets_role"), steps: [part("say", { text: "Thank you, {name}!" })] }],
  ["Tell a channel when somebody leaves", { name: "Somebody left", when: part("leaves"), steps: [part("say", { text: "{name} has left. We are {count} now." })] }],
  ["Something else", { name: "", when: part("says"), steps: [part("say")] }],
];

/** Can this app show it in its form? A newer one may have made it. */
export const isKnown = (r: Rule) => WHEN.some(([k]) => k === r.when.kind) && r.steps.every((s) => DO.some(([k]) => k === s.kind));

/** With another beginning, what cannot be done then goes. */
export function withWhen(rule: Rule, kind: string): Rule {
  const steps = rule.steps.filter((s) => stepsFor(kind).some(([k]) => k === s.kind));
  return { ...rule, when: { ...rule.when, kind }, steps: steps.length ? steps : [part("say")] };
}

/** The words of a list with commas, as somebody types it. */
export const wordsOf = (typed: string) => typed.split(/[,\n]/).map((w) => w.trim()).filter(Boolean);

/** What is missing before it can be saved. */
export function missing(rule: Rule): string | null {
  if (!rule.name.trim()) return "Give the rule a name.";
  const { kind, words, role } = rule.when;
  if (kind === "says" && !words.length) return "Write at least one word to look for.";
  if ((kind === "gets_role" || kind === "loses_role") && role == null) return "Choose the role it waits for.";
  for (const s of rule.steps) {
    if ((s.kind === "say" || s.kind === "tell") && !s.text.trim()) return "Write the message.";
    if (s.kind === "say" && kind !== "says" && !s.channels.length) return "Choose the channel for the message.";
    if ((s.kind === "give_role" || s.kind === "take_role") && s.role == null) return "Choose the role to give or take.";
  }
  return null;
}

/** The whole rule as one sentence. */
export function ruleWords(rule: Rule, channel: (id: number) => string, role: (id: number | null) => string): string {
  const { when, steps } = rule, list = (all: string[]) => (all.length > 1 ? `${all.slice(0, -1).join(", ")} and ${all[all.length - 1]}` : all[0] ?? "");
  const some = when.words.slice(0, 3).map((w) => `"${w}"`).join(", ") + (when.words.length > 3 ? ` or ${when.words.length - 3} more` : "");
  const start = {
    says: `When somebody writes ${some}${when.channels.length ? ` in ${list(when.channels.map(channel))}` : ""}`, joins: "When somebody joins", leaves: "When somebody leaves",
    gets_role: `When somebody gets the role ${role(when.role)}`, loses_role: `When somebody loses the role ${role(when.role)}`,
  }[when.kind] ?? "When something happens that this app does not know";
  const does = steps.map((s) => ({
    say: s.channels.length ? `write in ${channel(s.channels[0])}` : "answer there", tell: "send them a private message", give_role: `give them the role ${role(s.role)}`,
    take_role: `take the role ${role(s.role)} away`, stop_message: "stop the message", timeout: `do not let them write for ${timeWords(s.minutes)}`,
  }[s.kind] ?? "do something this app does not know"));
  return `${start}: ${list(does)}.`;
}
