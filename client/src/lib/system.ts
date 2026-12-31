// The name of the system this computer runs, for sentences that name it. What a system cannot do comes from the engine, not from here.
const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;
export const systemOf = (a: string): string => (/Windows/.test(a) ? "Windows" : /Android/.test(a) ? "Android" : /iPhone|iPad/.test(a) ? "iOS" : /Mac OS/.test(a) ? "macOS" : /Linux|X11/.test(a) ? "Linux" : "Windows");
export const SYSTEM = systemOf(agent);
