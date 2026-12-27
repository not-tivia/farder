import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "./tauri-bridge";

/** How others see you while you are connected. */
export type Availability = "online" | "away" | "busy";
export const AVAILABILITY: { id: Availability; name: string; note?: string }[] = [
  { id: "online", name: "Online" },
  { id: "away", name: "Away" },
  { id: "busy", name: "Busy", note: "no pop-ups" },
];
/** What a server says about somebody; anything unknown (or nothing) is plainly online. */
export function availabilityOf(v: unknown): Availability { return v === "away" || v === "busy" ? v : "online"; }
export function availabilityName(a: Availability): string { return AVAILABILITY.find((x) => x.id === a)!.name; }

let shown: Availability = "online";
/** Busy: nothing pops up and nothing rings. */
export function amBusy(): boolean { return shown === "busy"; }

/** `my-status` comes from the app whenever it changes, to every window. */
export function useMyStatus(): Availability {
  const [now, setNow] = useState<Availability>(shown);
  useEffect(() => {
    let here = true;
    const take = (v: unknown) => { shown = availabilityOf(v); if (here) setNow(shown); };
    api.getMyStatus().then(take).catch(() => {});
    const off = listen<string>("my-status", (e) => take(e.payload));
    return () => { here = false; void off.then((f) => f()); };
  }, []);
  return now;
}
