import { useIconPicture } from "../lib/iconPictures";

// Farder's icons: one set of lines, drawn in the colour of the text around them. Anybody can put a picture of their own in place of
// one (IconEditor.tsx). A new icon needs a name here and nothing else.
const LINES = {
  attach: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18M12 8v8M8 12h8",
  gif: "M6 5h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3M10 10a2 2 0 1 0 0 4v-2H9M13 9.500v5M16 14.500v-5h2.500M16 12h2",
  sticker: "M20 13V7a3 3 0 0 0-3-3H7a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h6zM20 13h-4a3 3 0 0 0-3 3v4M9 9v.010M15 9v.010M9 12.500a3 3 0 0 0 3 1.500",
  book: "M12 6.500C10 5 7 4.500 4 5v13c3-.500 6 0 8 1.500 2-1.500 5-2 8-1.500V5c-3-.500-6 0-8 1.500zv13",
  mic: "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3M5.500 11a6.500 6.500 0 0 0 13 0M12 17.500V21",
  "mic-off": "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3M5.500 11a6.500 6.500 0 0 0 13 0M12 17.500V21M4 3l16 18",
  send: "M4 12L20 4l-6 16-3-7z",
  search: "M11 17a6 6 0 1 0 0-12 6 6 0 0 0 0 12M20 20l-4.700-4.700",
  settings: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6M12 3v3M12 18v3M3 12h3M18 12h3M5.600 5.600l2.100 2.100M16.300 16.300l2.100 2.100M18.400 5.600l-2.100 2.100M7.700 16.300l-2.100 2.100",
  plus: "M12 5v14M5 12h14",
  channel: "M9.500 4L7.500 20M16.500 4l-2 16M4.500 9h15.500M4 15h15.500",
  "voice-channel": "M4 10v4h4l5 4V6L8 10zM16.500 9a4 4 0 0 1 0 6M19 6.500a7.500 7.500 0 0 1 0 11",
  news: "M4 10v4h3l9 4V6l-9 4zM8 14l1 5h2.500l-1-4.500M19 10a3 3 0 0 1 0 4",
  lock: "M6 11h12v9H6zM8.500 11V8a3.500 3.500 0 0 1 7 0v3",
  headphones: "M4 15v-2a8 8 0 0 1 16 0v2M4 14h3v6H5.500A1.500 1.500 0 0 1 4 18.500zM20 14h-3v6h1.500a1.500 1.500 0 0 0 1.500-1.500z",
  screen: "M4 5h16v11H4zM9 20h6M12 16v4",
  people: "M9 11a3.500 3.500 0 1 0 0-7 3.500 3.500 0 0 0 0 7M2.500 20v-1.500A4.500 4.500 0 0 1 7 14h4a4.500 4.500 0 0 1 4.500 4.500V20M16 4.300a3.500 3.500 0 0 1 0 6.500M18 14.300a4.500 4.500 0 0 1 3.500 4.300V20",
  camera: "M4 7h9a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2M15 11l6-3.500v9L15 13",
  window: "M4 5h16v14H4zM4 9h16",
  phone: "M6.500 3.500h3l1.500 4.500-2 1.500a11 11 0 0 0 5.500 5.500l1.500-2 4.500 1.500v3a2 2 0 0 1-2 2A16 16 0 0 1 4.500 5.500a2 2 0 0 1 2-2",
  message: "M5 5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-7l-5 4v-4H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2",
  block: "M12 20.500a8.500 8.500 0 1 0 0-17 8.500 8.500 0 0 0 0 17M6 6l12 12",
  leave: "M6 6l12 12M18 6L6 18",
  pin: "M9 4h6l-1 6 3.500 3.500h-11L10 10zM12 13.500V20",
  bell: "M6 17V11a6 6 0 0 1 12 0v6zM10.500 20h3",
  "bell-off": "M6 17V11a6 6 0 0 1 9.500-4.900M18 10.500V17H8M10.500 20h3M4 4l16 16",
  copy: "M9 9h11v11H9zM5 15H4V4h11v1",
  eye: "M3 12c2.500-4 5.500-6 9-6s6.500 2 9 6c-2.500 4-5.500 6-9 6s-6.500-2-9-6M12 14.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5",
  music: "M9 18V6l10-2v12M9 18a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0M19 16a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0",
  game: "M8 8h8a5 5 0 0 1 5 5v1.500a2.500 2.500 0 0 1-4.500 1.500L15 14.500H9L7.500 16A2.500 2.500 0 0 1 3 14.500V13a5 5 0 0 1 5-5M8 10v3M6.500 11.500h3M16 11.500v.010",
  key: "M8 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8M12 12h9M18 12v3.500M15 12v2.500",
  poll: "M5 20V11h3.500v9zM10.300 20V4h3.500v16zM15.500 20v-6.500H19V20z",
  trophy: "M7 4h10v5.5a5 5 0 0 1-10 0zM7 5.500H3.500v1.500A3.500 3.500 0 0 0 7 10.500M17 5.500h3.500v1.500A3.500 3.500 0 0 1 17 10.500M12 14.500v3M8 20h8M9.500 17.500h5V20h-5z",
  gift: "M4 9h16v4H4zM5.500 13v7.500h13V13M12 9v11.500M12 9C9 9 7 8 7 6s3.500-2.500 5 3c1.500-5.500 5-5 5-3s-2 3-5 3",
  calendar: "M4 6h16v14H4zM4 10.500h16M8 3.500V8M16 3.500V8",
  place: "M12 21c4-5 6.500-8 6.500-11a6.500 6.500 0 0 0-13 0c0 3 2.500 6 6.500 11M12 12.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5",
  link: "M10 14a4 4 0 0 0 5.700 0l3-3a4 4 0 0 0-5.700-5.700l-1 1M14 10a4 4 0 0 0-5.700 0l-3 3a4 4 0 0 0 5.700 5.700l1-1",
  check: "M5 12.500l4.500 4.500L19 7.500",
  up: "M6 14.500l6-6 6 6",
  down: "M6 9.500l6 6 6-6",
  back: "M14.500 6l-6 6 6 6",
  right: "M9.500 6l6 6-6 6",
  remove: "M5 7h14M10 7V4.500h4V7M7 7l1 13h8l1-13M10.500 11v5.500M13.500 11v5.500",
  refresh: "M19 12a7 7 0 1 1-2.050-4.950M19 4v4h-4",
  "pop-out": "M11 6H5v13h13v-6M14 4h6v6M20 4l-9 9",
  dock: "M11 6H5v13h13v-6M20 4l-8 8M12 7v5h5",
  expand: "M4 9V4h5M20 15v5h-5M4 4l6 6M20 20l-6-6",
  shrink: "M10 5v5H5M14 19v-5h5M10 10L4 4M14 14l6 6",
  clock: "M12 20.500a8.500 8.500 0 1 0 0-17 8.500 8.500 0 0 0 0 17M12 7.500V12l3 2",
  download: "M12 4v10M7.500 10l4.500 4.500 4.500-4.500M5 19.500h14",
  sparkle: "M11 4l1.700 5.300L18 11l-5.300 1.700L11 18l-1.700-5.300L4 11l5.300-1.700zM18.500 15.500v5M16 18h5",
  play: "M8 5.500l11 6.500-11 6.500z",
  reply: "M10 6l-5 5 5 5M5 11h9a5 5 0 0 1 5 5v2",
  pencil: "M5 19l1-4L16 5l3 3L9 18zM14 7l3 3",
} as const;
export type IconName = keyof typeof LINES;

/** `slot` is the place, when the same drawing stands in several: a picture put on one of them must not change the others. It is what
 *  people's pictures are saved under, so do not rename one. */
export default function Icon({ name, slot = name }: { name: IconName; slot?: string }) {
  const own = useIconPicture(slot);
  return (
    <span className="ico" data-icon={slot} aria-hidden="true">
      {own ? <img src={own} alt="" draggable={false} /> : <svg viewBox="0 0 24 24"><path d={LINES[name]} /></svg>}
    </span>
  );
}
