// The names of the people of a server, on this computer only, so that what somebody wrote still has a name after they left.
export type Names = Record<string, string>;
const MOST = 2000;
const key = (serverId: string) => `farder:names:${serverId}`;

/** `now` wins over `kept`. Null: nothing to write down. The ones known longest go first when there are too many. */
export function withNames(kept: Names, now: Names): Names | null {
  if (Object.entries(now).every(([pk, name]) => !name || kept[pk] === name)) return null;
  const rest = Object.entries(kept).filter(([pk]) => !now[pk]), fresh = Object.entries(now).filter(([, name]) => name);
  return Object.fromEntries([...rest, ...fresh].slice(-MOST));
}

const read = new Map<string, Names>();
export function knownNames(serverId: string): Names {
  let names = read.get(serverId);
  if (!names) {
    try { names = JSON.parse(localStorage.getItem(key(serverId)) ?? "{}") as Names; } catch { names = {}; }
    if (!names || typeof names !== "object") names = {};
    read.set(serverId, names);
  }
  return names;
}

export function keepNames(serverId: string, now: Names): void {
  const next = withNames(knownNames(serverId), now);
  if (!next) return;
  read.set(serverId, next);
  try { localStorage.setItem(key(serverId), JSON.stringify(next)); } catch { /* until Farder closes, then */ }
}

export function forgetNames(serverId: string): void {
  read.delete(serverId);
  try { localStorage.removeItem(key(serverId)); } catch { /* nothing was kept */ }
}
