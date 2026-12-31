import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import AppearanceSettings from "../AppearanceSettings";
import DensitySettings from "./DensitySettings";
import LayoutSettings from "./LayoutSettings";
import EdgeStripSettings from "./EdgeStripSettings";
import BuddySettings from "./BuddySettings";
import GifSearchSettings from "../GifSearchSettings";
import { TranslationSettingsTab } from "../TranslationSettingsTab";
import VoiceSettings from "../VoiceSettings";
import PrivacyDataSettings from "../PrivacyDataSettings";
import NotificationSettings from "../NotificationSettings";
import GarbleSettings from "./GarbleSettings";
import AutoplaySettings from "./AutoplaySettings";
import SoundSettings from "./SoundSettings";
import StartupSettings from "./StartupSettings";
import AccountRecoverySettings from "./AccountRecoverySettings";
import UpdateSettings from "./UpdateSettings";
import AboutSettings from "./AboutSettings";
import AlertSubscriptions from "./AlertSubscriptions";
import MyReminders from "./MyReminders";
import HostedServers from "./HostedServers";
import Icon from "../Icon";
import { CLOSE_SETTINGS } from "../../lib/layoutWindow";
import { PHONE } from "../../lib/phone";

interface Props {
  onClose: () => void;
  /** The section to open at. */
  start?: SectionId;
}

type SectionId = "appearance" | "layout" | "density" | "strip" | "buddy" | "gif" | "translation" | "voice" | "notifications" | "garble" | "autoplay" | "sound" | "startup" | "updates" | "about" | "recovery" | "privacy" | "hosted" | "alerts" | "reminders";

const GROUPS: { name: string; sections: { id: SectionId; label: string }[] }[] = [
  { name: "Look", sections: [{ id: "appearance", label: "Appearance" }, { id: "layout", label: "Window layout" }, { id: "density", label: "Message density" }] },
  { name: "People and messages", sections: [{ id: "buddy", label: "Buddy list" }, { id: "notifications", label: "Notifications" }, { id: "strip", label: "Edge strip" }, { id: "alerts", label: "Alerts" }, { id: "reminders", label: "Reminders" }] },
  { name: "Sound and media", sections: [{ id: "voice", label: "Voice" }, { id: "sound", label: "Sound" }, { id: "autoplay", label: "Autoplay" }, { id: "gif", label: "GIF Search" }] },
  { name: "Language", sections: [{ id: "translation", label: "Translation" }, { id: "garble", label: "Speech Garbler" }] },
  { name: "Account and computer", sections: [{ id: "privacy", label: "Privacy & Data" }, { id: "recovery", label: "Account recovery" }, { id: "startup", label: "Startup & tray" }, { id: "hosted", label: "Hosted Servers" }, { id: "updates", label: "Updates" }, { id: "about", label: "About Farder" }] },
];

/** Needs more than one window, a tray, a program next to Farder, or calls: not on a phone. */
const NOT_ON_A_PHONE: SectionId[] = ["layout", "strip", "buddy", "voice", "startup", "hosted", "updates"];
const SHOWN = PHONE ? GROUPS.map((g) => ({ name: g.name.replace("computer", "phone"), sections: g.sections.filter((s) => !NOT_ON_A_PHONE.includes(s.id)) })) : GROUPS;

export default function SettingsModal({ onClose, start = "appearance" }: Props) {
  // A phone shows the list of pages or one of them (`data-page`); Back goes from the page to the list.
  const both = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState<SectionId>(start);

  useEffect(() => { window.addEventListener(CLOSE_SETTINGS, onClose); return () => window.removeEventListener(CLOSE_SETTINGS, onClose); }, [onClose]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Don't close if another handler already consumed the key (e.g. the
      // Voice panel capturing a push-to-talk rebind).
      if (e.defaultPrevented) return;
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  // Rendered at the top of the page, not inside whoever opened it: the full layout's
  // sidebar opens this, and choosing "Small window" HIDES that sidebar, which used to
  // hide the open dialog with it (still open, invisible, back again in the full window).
  return createPortal(
    <div className="modal-overlay" onClick={onClose}>
      <div className="modal-dialog settings-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-titlebar">
          <span>Your settings</span>
          <button className="modal-close" onClick={onClose} title="Close" aria-label="Close"><Icon name="leave" slot="close" /></button>
        </div>
        <div className="settings-layout" ref={both}>
          <nav className="settings-sidebar">
            {SHOWN.map((g) => (
              <div key={g.name} role="group" aria-label={g.name}>
                <div className="settings-nav-group-label">{g.name}</div>
                {g.sections.map((s) => (
                  <button key={s.id} className={`settings-nav-item${active === s.id ? " active" : ""}`} onClick={() => { setActive(s.id); if (PHONE && both.current) both.current.dataset.page = s.id; }}>{s.label}</button>
                ))}
              </div>
            ))}
          </nav>
          <section className="settings-content">
            {active === "appearance" && <AppearanceSettings onClose={onClose} />}
            {active === "layout" && <LayoutSettings />}
            {active === "density" && <DensitySettings />}
            {active === "strip" && <EdgeStripSettings />}
            {active === "buddy" && <BuddySettings />}
            {active === "gif" && <GifSearchSettings />}
            {active === "translation" && <TranslationSettingsTab />}
            {active === "voice" && <VoiceSettings />}
            {active === "sound" && <SoundSettings />}
            {active === "startup" && <StartupSettings />}
            {active === "updates" && <UpdateSettings />}
            {active === "about" && <AboutSettings />}
            {active === "recovery" && <AccountRecoverySettings />}
            {active === "notifications" && <NotificationSettings />}
            {active === "garble" && <GarbleSettings />}
            {active === "autoplay" && <AutoplaySettings />}
            {active === "privacy" && <PrivacyDataSettings />}
            {active === "hosted" && <HostedServers />}
            {active === "alerts" && <AlertSubscriptions />}
            {active === "reminders" && <MyReminders />}
          </section>
        </div>
      </div>
    </div>,
    document.body,
  );
}
