import { listen as tauriListen, type EventCallback, type EventName, type Options, type UnlistenFn } from "@tauri-apps/api/event";

/** `listen` of Tauri, but one that can be ended right away. Tauri says that it listens before the page has written the listener down; ending it
 *  in between throws ("reading 'handlerId'"), and the listener then stays for good. Use this one everywhere. */
export async function listen<T>(event: EventName, handler: EventCallback<T>, options?: Options): Promise<UnlistenFn> {
  let over = false;
  const end = await tauriListen<T>(event, (e) => { if (!over) handler(e); }, options);
  return () => {
    if (over) return;
    over = true;
    void ended(end);
  };
}

/** Tries until it is written down. True: it has ended. */
export async function ended(end: () => unknown, tries = 40, pause = 50): Promise<boolean> {
  for (let i = 0; i < tries; i++) {
    try { await end(); return true; } catch { await new Promise((r) => setTimeout(r, pause)); }
  }
  return false;
}
