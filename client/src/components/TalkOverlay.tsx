import { useEffect, useReducer, useRef, useState } from "react";
import { emitTo } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as api from "../lib/tauri-bridge";
import { publicKeyToString } from "../lib/types";
import { ME, MOST_ROWS, TALK_PEOPLE_EVENT, TALK_READY_EVENT, Talkers, type TalkPeople } from "../lib/talk";
import MemberAvatar from "./MemberAvatar";

const warn = (e: unknown) => console.warn("[talk]", e);

/** The window on top of a game that says who is talking (src-tauri/src/talk_overlay.rs, docs/modules/talk-overlay.md). */
export default function TalkOverlay() {
  const talkers = useRef(new Talkers());
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const [people, setPeople] = useState<TalkPeople>({});
  const [set, setSet] = useState<api.TalkOverlaySettings | null>(null);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const t = talkers.current;
    const roster = (s: api.VoiceState) => {
      t.roster(s.peers.map((p) => ({ pubkey: publicKeyToString(p.pubkey), speaking: p.speaking })), s.channel_id !== null, s.muted, Date.now());
      redraw();
    };
    const talks = (id: string, on: boolean) => { t.set(id, on, Date.now()); redraw(); };
    const read = () => { api.getTalkOverlay().then(setSet).catch(warn); };
    const offs = [
      listen<api.VoiceState>("voice://state-changed", (e) => roster(e.payload)),
      listen<api.VoicePeerSpeakingPayload>("voice://peer-speaking", (e) => talks(e.payload.pubkey, e.payload.active)),
      listen<api.VoiceLocalSpeakingPayload>("voice://local-speaking", (e) => talks(ME, e.payload.speaking)),
      listen<TalkPeople>(TALK_PEOPLE_EVENT, (e) => setPeople(e.payload)),
      listen("talk:changed", read),
    ];
    // Only now, so nothing falls between asking and listening.
    void Promise.all(offs).then(() => {
      read();
      api.voiceGetState().then(roster).catch(warn);
      emitTo("main", TALK_READY_EVENT, {}).catch(warn);
    });
    return () => offs.forEach((o) => void o.then((off) => off()));
  }, []);

  const now = Date.now(), all = talkers.current.shown(now), next = talkers.current.next(now);
  useEffect(() => {
    if (next === null) return;
    const id = window.setTimeout(redraw, next + 20);
    return () => window.clearTimeout(id);
  });

  const choosing = !!set?.choosing, rows = all.slice(0, MOST_ROWS), more = all.length - rows.length;
  useEffect(() => { if (choosing) api.talkPlace(true, false).catch(warn); }, [choosing]);
  const count = !set ? 0 : choosing ? 1 : all.length;
  const lines = rows.length + (more > 0 ? 1 : 0);
  useEffect(() => {
    api.talkLayout(count, count && box.current ? Math.ceil(box.current.getBoundingClientRect().height) : 0).catch(warn);
  }, [count, lines, choosing, people]);

  const done = (keep: boolean) => { api.talkPlace(false, keep).catch(warn); };
  return (
    <div ref={box} className={`talk-stack at-${set?.side ?? "left"}`}>
      {choosing ? (
        <div className="notify-popup-card notify-popup-sample" onMouseDown={(e) => {
          if (e.button === 0 && !(e.target as HTMLElement).closest("button")) void getCurrentWindow().startDragging();
        }}>
          <div className="notify-popup-text">
            <div className="notify-popup-title">Drag me into place</div>
            <div className="notify-popup-body">Here you see who is talking.</div>
          </div>
          <div className="notify-popup-sample-row">
            <button className="notify-popup-reply-btn" onClick={() => done(true)}>Put it here</button>
            <button className="notify-popup-reply-btn" onClick={() => done(false)}>Cancel</button>
          </div>
        </div>
      ) : rows.map(({ id, talking }) => {
        const p = people[id], name = p?.name ?? (id === ME ? "You" : "Somebody");
        return (
          <div key={id} className={`notify-popup-card is-small talk-row${talking ? " on" : ""}`}>
            <MemberAvatar serverId={p?.server_id ?? ""} publicKey={p?.key} profileHash={p?.profile} name={name} className="talk-face" />
            <span className="talk-name">{name}</span>
          </div>
        );
      })}
      {!choosing && more > 0 && <div className="notify-popup-card is-small talk-row"><span className="talk-name">and {more} more</span></div>}
    </div>
  );
}
