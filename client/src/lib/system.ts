// The name of the system this computer runs, for sentences that name it. What a system cannot do comes from the engine, not from here.
const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;
export const systemOf = (a: string): string => (/Windows/.test(a) ? "Windows" : /Android/.test(a) ? "Android" : /iPhone|iPad/.test(a) ? "iOS" : /Mac OS/.test(a) ? "macOS" : /Linux|X11/.test(a) ? "Linux" : "Windows");
export const SYSTEM = systemOf(agent);
export const PHONE = SYSTEM === "Android" || SYSTEM === "iOS";
let away = false;
/** On a phone: another app is in front. The page cannot tell by itself: while Farder stays connected it is told that it is seen, so that its clocks go on. */
export const phoneAway = (): boolean => PHONE && (away || document.hidden);
export function setPhoneAway(yes: boolean): void {
  if (away === yes) return;
  away = yes;
  if (!yes) document.dispatchEvent(new Event("visibilitychange")); // what waits for being looked at again (`useReconnect`)
}
/** What Farder runs on, for sentences about it: "on this computer". */
export const DEVICE = PHONE ? "phone" : "computer";
/** How the menu of a thing is opened. */
export const HOLD = PHONE ? "press and hold" : "right-click";
