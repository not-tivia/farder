// Window layout: the full app, or the small single-window layout (a conversation
// list and one chat, nothing else). Stored on this device only. The look is one
// stylesheet keyed on `<html data-layout="...">` that hides the wide-layout parts
// and uses only existing classes and theme variables, so it works in every theme.
// Resizing the window itself is Rust's job (`set_window_layout`).

export const LAYOUTS = ["full", "small", "messenger"] as const;
export type Layout = (typeof LAYOUTS)[number];

export const DEFAULT_LAYOUT: Layout = "full";

/** Below this width (CSS pixels) the window cannot hold even the small layout's list
 *  and chat side by side, so the phone layout takes over: ONE of them at a time. */
export const PHONE_MAX_WIDTH = 520;
/** Below this width the small layout is used whatever was chosen (a full layout does not fit). */
export const NARROW_MAX_WIDTH = 640;

/** The layout actually drawn: a narrow screen (a phone, or a very thin window) always
 *  gets the small layout, because the full one pushes the chat off the screen. */
export function effectiveLayout(stored: Layout, width: number, everything = false): Layout {
  if (stored === "messenger" && !everything) return "messenger"; // a helper window for the buddy list, at any width
  return width < NARROW_MAX_WIDTH ? "small" : stored === "messenger" ? "full" : stored;
}

/** Messenger mode: "Show everything" was asked for, so the main window is the full window until it is closed. */
let everything = false;
export const showsEverything = () => everything;
export function setEverything(on: boolean): void {
  if (everything === on) return;
  everything = on;
  window.dispatchEvent(new CustomEvent(LAYOUT_CHANGED));
}

/** On a phone-width screen, which pane is showing: the list of conversations or one chat. */
/** `members`: who is on the server, in the app on a phone only. */
export type PhoneView = "list" | "chat" | "members";
export function setPhoneView(v: PhoneView, root: { dataset: Record<string, string | undefined> } = document.documentElement): void {
  root.dataset.phoneView = v;
}
export const LAYOUT_CHANGED = "farder:layout-changed";
const KEY = "farder.layout";

export function isLayout(v: unknown): v is Layout {
  return LAYOUTS.includes(v as Layout);
}

export function getLayout(): Layout {
  try {
    const raw = localStorage.getItem(KEY);
    return isLayout(raw) ? raw : DEFAULT_LAYOUT;
  } catch {
    return DEFAULT_LAYOUT; // storage blocked: behave as the full app
  }
}

export function applyLayout(l: Layout, root: { dataset: Record<string, string | undefined> } = document.documentElement): void {
  root.dataset.layout = l;
}

/** Save and apply (no window resizing here: see `lib/layoutWindow.ts`). */
export function setLayout(l: Layout): void {
  try { localStorage.setItem(KEY, l); } catch { /* does not persist */ }
  applyLayout(l);
  window.dispatchEvent(new CustomEvent(LAYOUT_CHANGED));
}

export const LAYOUT_INFO: Record<Layout, { label: string; description: string }> = {
  full: { label: "Full window", description: "Servers, channels, chat and member list side by side. How Farder has always looked." },
  messenger: {
    label: "Messenger",
    description: "Only your people, like MSN: a buddy list with who is online, and a small window for every chat. Servers and channels stay out of sight.",
  },
  small: {
    label: "Small window",
    description: "One narrow list of conversations and one chat, like an old messenger. Shrinks the window; voice channels and the member list are in the full window.",
  },
};

/**
 * The stylesheet. The list itself (`.compact-list`) reuses the channel list's
 * classes, so it takes each theme's own look; only layout lives here.
 */
export const LAYOUT_CSS = `
html[data-layout="messenger"] .main-layout { display: none; }
html[data-layout="small"] .server-strip,
html[data-layout="small"] .channel-sidebar:not(.compact-list),
html[data-layout="small"] .member-sidebar,
html[data-layout="small"] .dm-panel { display: none; }
html[data-layout="small"] .compact-list { width: 168px; min-width: 168px; }
html[data-layout="small"] .chat-panel { min-width: 0; }
html[data-layout="small"] .channel-header-topic { display: none; }
html[data-layout="small"] .message-input-textwrap { min-width: 0; }
/* A narrow chat cannot hold six buttons AND a box to type in on one line: the box
   was squeezed to a sliver and Send fell off the edge. So the box takes its own full
   line and the buttons and Send wrap underneath (the box's flex is inline: hence !important). */
html[data-layout="small"] .message-input-row { flex-wrap: wrap; row-gap: 4px; }
html[data-layout="small"] .message-input-textwrap { order: -1; flex: 1 0 100% !important; }
/* The Back button (only rendered in the small layout) shows on a phone-width screen only. */
html[data-layout="small"] .phone-back { display: none; }
@media (max-width: ${PHONE_MAX_WIDTH}px) {
  /* One pane at a time: the list (default) or the chat. */
  html[data-layout="small"] .compact-list { width: 100%; min-width: 0; flex: 1 1 auto; }
  html[data-layout="small"]:not([data-phone-view="chat"]) .chat-panel { display: none; }
  html[data-layout="small"][data-phone-view="members"] .compact-list { display: none; }
  html[data-layout="small"][data-phone-view="members"] .member-sidebar { display: flex; width: 100%; flex: 1 1 auto; }
  html[data-layout="small"][data-phone-view="chat"] .compact-list { display: none; }
  html[data-layout="small"][data-phone-view="chat"] .chat-panel { width: 100%; flex: 1 1 auto; }
  html[data-layout="small"] .phone-back { display: inline-block; margin-right: 6px; }
  /* The typing box gets a whole row to itself above the buttons: squeezed between six
     buttons it was 28px wide. */
  html[data-layout="small"] .message-input-row { flex-wrap: wrap; }
  /* !important: the element carries an inline flex: 1 that would otherwise win. */
  html[data-layout="small"] .message-input-textwrap { flex: 1 1 100% !important; order: -1; }
}
`;
