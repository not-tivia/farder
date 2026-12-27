import { useEffect, useMemo, useSyncExternalStore } from "react";
import { useServer } from "../context/ServerContext";
import { displayName } from "../lib/translation/lang";
import { getVersion, planFor, subscribe, translated, want } from "../lib/translation/nameStore";

/** A name or description of a server in the reader's language, when that can be translated on this computer. */
export function useServerText(serverId: string | null | undefined, text: string): { text: string; title?: string } {
  const version = useSyncExternalStore(subscribe, getVersion);
  const server = useServer().state.servers[serverId ?? ""];
  const plan = useMemo(() => (serverId && text ? planFor(serverId, text, server) : null), [serverId, text, server?.channels, server?.categories, version]);
  useEffect(() => { if (plan) want(plan, text); }, [plan, text]);
  const shown = translated(plan, text);
  return plan && shown ? { text: shown, title: `${text} (translated from ${displayName(plan.src)})` } : { text };
}

/** The same as an element; pointing at it shows the original. */
export default function ServerText({ serverId, text, className }: { serverId: string | null | undefined; text: string; className?: string }) {
  const t = useServerText(serverId, text);
  return <span className={className} title={t.title}>{t.text}</span>;
}
