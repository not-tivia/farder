import { useEffect, useState } from "react";
import { askForNotes, installedApps, lastPhoneNote, passOn, phoneApps, setPhoneApps, type PhoneApp, type PhoneApps as Choice } from "../lib/phoneApps";
import { staysConnected } from "../lib/phoneNotes";

/** Phones only: which apps' notifications one's own computer shows too (docs/modules/phone-notes.md). */
export default function PhoneApps() {
  const [now, setNow] = useState<Choice>(phoneApps);
  const [may, setMay] = useState<"on" | "off" | "ask">("off");
  const [apps, setApps] = useState<PhoneApp[]>([]);
  const [find, setFind] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [said, setSaid] = useState("");

  async function change(next: Choice) {
    setNow(next); setError(null);
    try { setMay(await setPhoneApps(next)); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  }
  // Also after coming back from the phone's settings.
  useEffect(() => {
    if (!now.on) return;
    void change(now);
    installedApps().then(setApps, (e) => setError(String(e)));
    const back = () => { if (!document.hidden) void change(phoneApps()); };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, [now.on]); // eslint-disable-line react-hooks/exhaustive-deps

  // The page is not always told that it is being looked at again, so while the phone has not allowed it, ask now and then.
  useEffect(() => {
    if (!now.on || may !== "ask") return;
    const t = window.setInterval(() => void setPhoneApps(phoneApps()).then(setMay, () => {}), 2000);
    return () => window.clearInterval(t);
  }, [now.on, may]);

  const shown = apps.filter((a) => a.name.toLowerCase().includes(find.trim().toLowerCase()))
    .sort((a, b) => Number(now.apps.includes(b.id)) - Number(now.apps.includes(a.id)) || a.name.localeCompare(b.name));

  return (
    <div className="connect-section">
      <div className="connect-section-title">Other apps&rsquo; notifications on your computer</div>
      <label className="tick-row"><input type="checkbox" checked={now.on} onChange={(e) => void change({ ...now, on: e.target.checked })} /><span>Show notifications of this phone on my computer</span></label>
      <div className="settings-help">
        For example a text message, or a delivery. Only the apps you choose below. Your phone locks each one before it leaves; the Farder server in between passes it on, cannot read it, and keeps nothing.
        Your computer needs the same Farder account, a server you are both connected to, and the switch in its settings under Notifications.
      </div>
      {now.on && <>
        {may === "ask" && <>
          <div className="settings-help"><strong>Your phone has to allow it first.</strong> Press the button and switch Farder on. If the phone says that the setting is restricted: open the phone&rsquo;s settings, Apps, Farder, the three dots at the top, &ldquo;Allow restricted settings&rdquo;, and try again.</div>
          <button className="xp-button" onClick={() => void askForNotes().catch((e) => setError(String(e)))}>Open the phone&rsquo;s settings</button>
        </>}
        {may === "on" && !staysConnected() && <div className="settings-help"><strong>Switch on &ldquo;Stay connected&rdquo; above as well.</strong> Otherwise this works only while you look at Farder.</div>}
        <label className="tick-row"><input type="checkbox" checked={now.answers} onChange={(e) => void change({ ...now, answers: e.target.checked })} /><span>Let me answer from my computer</span></label>
        <div className="settings-help">Where the app&rsquo;s own notification has a Reply, the pop-up on your computer gets one too. Your phone sends the answer in that app, as you. Whoever sits at your unlocked computer can do that as well.</div>
        <div style={{ marginTop: 10, fontWeight: "bold" }}>Which apps</div>
        <input className="connect-input" placeholder="Find an app" aria-label="Find an app" value={find} onChange={(e) => setFind(e.target.value)} />
        <div className="phone-apps">
          {shown.map((a) => <label key={a.id} className="tick-row"><input type="checkbox" checked={now.apps.includes(a.id)}
            onChange={(e) => void change({ ...now, apps: e.target.checked ? [...now.apps, a.id] : now.apps.filter((x) => x !== a.id) })} /><span>{a.name}</span></label>)}
        </div>
        <div className="settings-help">
          Leave out what your computer shows by itself already, such as Discord, or you see it twice. Newer phones hide one-time codes, so those may arrive without the code.
        </div>
        <button className="xp-button" onClick={() => void passOn({ app: "Farder", title: "A test", text: "Notifications of your phone arrive here." }).then(() => setSaid(lastPhoneNote()))}>Send a test</button>
        {said && <div className="settings-help" role="status">{said}</div>}
      </>}
      {error && <div className="error-text">{error}</div>}
    </div>
  );
}
