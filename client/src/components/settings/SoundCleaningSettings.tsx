import type { SoundCleaning } from "../../lib/tauri-bridge";
import SettingsSection from "./SettingsSection";
import RadioOption from "./RadioOption";
import More from "./More";

type Switch = "noise" | "echo" | "auto_volume" | "incoming";

interface Props {
  value: SoundCleaning;
  onChange: (next: SoundCleaning) => void;
  pushToTalk: boolean;
  /** The sensitivity slider and the live meter. */
  children: React.ReactNode;
}

function Check({ value, onChange, name, label, help }: Pick<Props, "value" | "onChange"> & { name: Switch; label: string; help: string }) {
  return (
    <label className="settings-check">
      <input type="checkbox" checked={value[name]} onChange={(e) => onChange({ ...value, [name]: e.target.checked })} />
      <span>
        {label}
        <span className="settings-option-desc">{help}</span>
      </span>
    </label>
  );
}

/** Noise, echo and loudness of the own microphone, when its sound is sent, and the same clean-up for what others send. */
export default function SoundCleaningSettings({ value, onChange, pushToTalk, children }: Props) {
  const c = { value, onChange };
  const pick = (send_when: SoundCleaning["send_when"]) => () => onChange({ ...value, send_when });
  return (
    <>
      <SettingsSection label="Clean up my microphone">
        <Check {...c} name="noise" label="Remove background noise" help="Fans, typing, traffic. Turn it off to play music or an instrument into your microphone." />
        <Check {...c} name="echo" label="Remove echo" help="Stops friends from hearing themselves back when you use speakers." />
        <Check {...c} name="auto_volume" label="Even out my volume" help="Turns a quiet microphone up and a loud one down." />
        <More>Echo removal only knows what Farder itself plays. Game sound or music from your speakers that reaches your microphone counts as background noise, and voices in it can still get through. Headphones solve both.</More>
      </SettingsSection>

      <div className="settings-divider" />
      <SettingsSection label="When friends hear me">
        {pushToTalk ? (
          <p className="settings-help">You use Push to Talk, so your key decides. In Open Mic you can choose here.</p>
        ) : (
          <>
            <RadioOption selected={value.send_when === "auto"} label="When I talk" description="Farder recognises your voice. Everything else stays with you." onSelect={pick("auto")} />
            <RadioOption selected={value.send_when === "level"} label="When it is loud enough" description="You set the level yourself with the slider." onSelect={pick("level")} />
            <RadioOption selected={value.send_when === "always"} label="Always" description="Everything is sent, also when you are quiet." onSelect={pick("always")} />
          </>
        )}
        {children}
      </SettingsSection>

      <div className="settings-divider" />
      <SettingsSection label="Clean up other people">
        <Check {...c} name="incoming" label="Remove noise from what others send" help="For friends with a noisy microphone or an older Farder. Their music gets removed too. Shared screens are left alone." />
      </SettingsSection>
    </>
  );
}
