// client/src/components/TranslationSettingsTab.tsx

import { useEffect, useState } from "react";
import {
  getTranslationSettings,
  setTranslationSettings,
  listLocalModels,
  listAvailablePairs,
  deleteModel,
  downloadModel,
} from "../lib/translation/api";
import { displayName, ISO_1_TO_3 } from "../lib/translation/lang";
import type { LocalModel, AvailablePair, TranslationSettings } from "../lib/translation/types";
import { useServer } from "../context/ServerContext";
import { toast } from "../lib/toast";
import SettingsSection from "./settings/SettingsSection";

export function TranslationSettingsTab() {
  const [settings, setSettings] = useState<TranslationSettings | null>(null);
  const [installed, setInstalled] = useState<LocalModel[]>([]);
  const [available, setAvailable] = useState<AvailablePair[]>([]);
  const [showAdd, setShowAdd] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const servers = useServer().state.serverList;

  async function change(part: Partial<TranslationSettings>) {
    const next = { ...settings!, ...part };
    await setTranslationSettings(next);
    setSettings(next);
  }

  async function refresh() {
    setSettings(await getTranslationSettings());
    setInstalled(await listLocalModels());
    if (showAdd) setAvailable(await listAvailablePairs());
  }

  useEffect(() => { refresh(); }, [showAdd]);

  if (!settings)
    return (
      <div className="settings-panel">
        <h2 className="settings-panel-title">Translation</h2>
        <div>Loading...</div>
      </div>
    );

  return (
    <div className="settings-panel">
      <h2 className="settings-panel-title">Translation</h2>

      <SettingsSection>
        <label>
          <input
            type="checkbox"
            checked={settings.enabled}
            onChange={async (e) => {
              const next = { ...settings, enabled: e.target.checked };
              await setTranslationSettings(next);
              setSettings(next);
            }}
          />
          Enable translation
        </label>
        <label className="settings-row">
          Translate into
          <select
            value={settings.default_target}
            onChange={async (e) => {
              const next = { ...settings, default_target: e.target.value };
              await setTranslationSettings(next);
              setSettings(next);
            }}
          >
            {Object.keys(ISO_1_TO_3).map((iso) => (
              <option key={iso} value={iso}>{displayName(iso)}</option>
            ))}
          </select>
        </label>
      </SettingsSection>

      <SettingsSection label="Names and descriptions">
        <label className="settings-check">
          <input type="checkbox" checked={settings.names} disabled={!settings.enabled} onChange={(e) => void change({ names: e.target.checked })} />
          <span>
            Translate channel names, categories, topics and events
            <span className="settings-option-desc">Uses the languages you downloaded and nothing else. Point at a name to see the original.</span>
          </span>
        </label>
        {settings.enabled && settings.names && installed.length > 0 && servers.map((s) => (
          <label className="settings-row" key={s.id}>
            {s.name}
            <select value={settings.server_languages[s.id] ?? ""} onChange={(e) => {
              const { [s.id]: _, ...rest } = settings.server_languages;
              void change({ server_languages: e.target.value ? { ...rest, [s.id]: e.target.value } : rest });
            }}>
              <option value="">Find out by itself</option>
              {installed.filter((m) => m.pair.trg === settings.default_target).map((m) => (
                <option key={m.pair.src} value={m.pair.src}>From {displayName(m.pair.src)}</option>
              ))}
              <option value="none">Do not translate</option>
            </select>
          </label>
        ))}
        {settings.enabled && settings.names && installed.length > 0 && <p className="settings-help">Farder is careful with names in Latin letters. If it leaves a server alone, choose its language here.</p>}
      </SettingsSection>

      <SettingsSection label="Installed Languages">
        {installed.length === 0 && <p className="settings-help">No models installed yet.</p>}
        <ul style={{ margin: 0, paddingLeft: 18 }}>
          {installed.map((m) => (
            <li key={`${m.pair.src}-${m.pair.trg}`} style={{ margin: "6px 0" }}>
              {displayName(m.pair.src)} -&gt; {displayName(m.pair.trg)}
              {" "}({(m.disk_size_bytes / 1_000_000).toFixed(1)} MB)
              {" "}
              <button
                className="settings-btn"
                disabled={busy !== null}
                onClick={async () => {
                  if (!confirm(`Delete ${displayName(m.pair.src)}->${displayName(m.pair.trg)} model?`)) return;
                  setBusy("deleting");
                  try { await deleteModel(m.pair); await refresh(); }
                  finally { setBusy(null); }
                }}
              >Delete</button>
            </li>
          ))}
        </ul>

        <button className="settings-btn" style={{ marginTop: 8 }} onClick={() => setShowAdd(!showAdd)}>
          {showAdd ? "Hide available languages" : "+ Add language"}
        </button>

        {showAdd && (
          <ul style={{ maxHeight: 240, overflowY: "auto", border: "1px solid var(--xp-border, #ccc)", padding: 8, marginTop: 8, listStyle: "none" }}>
            {available
              .filter((p) => !installed.some((m) => m.pair.src === p.src && m.pair.trg === p.trg))
              .map((p) => (
                <li key={`${p.src}-${p.trg}`} style={{ margin: "4px 0" }}>
                  {displayName(p.src)} -&gt; {displayName(p.trg)}
                  {" "}({(p.size_bytes / 1_000_000).toFixed(1)} MB)
                  {" "}
                  <button
                    className="settings-btn"
                    disabled={busy !== null}
                    onClick={async () => {
                      setBusy(`downloading-${p.src}-${p.trg}`);
                      try { await downloadModel({ src: p.src, trg: p.trg }); await refresh(); }
                      catch (e) { toast.error(`Download failed: ${e}`); }
                      finally { setBusy(null); }
                    }}
                  >
                    {busy === `downloading-${p.src}-${p.trg}` ? "Downloading..." : "Download"}
                  </button>
                </li>
              ))}
          </ul>
        )}
      </SettingsSection>
    </div>
  );
}
