import { useEffect, useState } from "react";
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
import AlertSubscriptions from "./AlertSubscriptions";
import MyReminders from "./MyReminders";
import HostedServers from "./HostedServers";

interface Props {
  onClose: () => void;
}

type SectionId = "appearance" | "layout" | "density" | "strip" | "buddy" | "gif" | "translation" | "voice" | "notifications" | "garble" | "autoplay" | "sound" | "startup" | "updates" | "recovery" | "privacy" | "hosted" | "alerts" | "reminders";

const SECTIONS: { id: SectionId; label: string }[] = [
  { id: "appearance", label: "Appearance" },
  { id: "layout", label: "Window layout" },
  { id: "density", label: "Message density" },
  { id: "strip", label: "Edge strip" },
  { id: "buddy", label: "Buddy list" },
  { id: "gif", label: "GIF Search" },
  { id: "translation", label: "Translation" },
  { id: "voice", label: "Voice" },
  { id: "sound", label: "Sound" },
  { id: "startup", label: "Startup & tray" },
  { id: "updates", label: "Updates" },
  { id: "recovery", label: "Account recovery" },
  { id: "notifications", label: "Notifications" },
  { id: "garble", label: "Speech Garbler" },
  { id: "autoplay", label: "Autoplay" },
  { id: "privacy", label: "Privacy & Data" },
  { id: "hosted", label: "Hosted Servers" },
  { id: "alerts", label: "Alerts" },
  { id: "reminders", label: "Reminders" },
];

export default function SettingsModal({ onClose }: Props) {
  const [active, setActive] = useState<SectionId>("appearance");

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
          <span>Your Settings &mdash; this device and identity</span>
          <button className="modal-close" onClick={onClose} title="Close">
            &#10005;
          </button>
        </div>
        <div className="settings-layout">
          <nav className="settings-sidebar">
            <div className="settings-nav-group-label">You</div>
            {SECTIONS.map((s) => (
              <button
                key={s.id}
                className={`settings-nav-item${active === s.id ? " active" : ""}`}
                onClick={() => setActive(s.id)}
              >
                {s.label}
              </button>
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
