import { useState, useEffect } from "react";
import * as api from "../lib/tauri-bridge";
import type { ChannelInfo, WebhookInfo, WebhookTokenResult } from "../lib/types";
import { useActiveServer, useActiveServerId } from "../context/ServerContext";
import { isE2eeChannel } from "../lib/types";
import { E2eeConfirmDialog } from "./ConfirmDialog";
import { ForumSettings } from "./PostLabels";
import Icon from "./Icon";
import { SLOW_STEPS, waitWords } from "../lib/slowMode";
import ChannelPermissions from "./settings/ChannelPermissions";

interface Props {
  channel: ChannelInfo;
  onClose: () => void;
}

export default function ChannelSettingsDialog({ channel, onClose }: Props) {
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const [name, setName] = useState(channel.name);
  const [topic, setTopic] = useState(channel.topic ?? "");
  const [slow, setSlow] = useState(channel.slow_mode_secs ?? 0);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState(false);
  const [activeTab, setActiveTab] = useState<"general" | "permissions" | "webhooks">("general");
  // -- Encryption actions (sub-5b G4) -------------------------------------
  const isE2ee = isE2eeChannel(channel);
  const logServerId = activeServer?.logServerId ?? null;
  const [e2eeAction, setE2eeAction] = useState<null | "rekey" | "reset">(null);
  const [e2eeBusy, setE2eeBusy] = useState(false);
  const [e2eeError, setE2eeError] = useState<string | null>(null);
  const [e2eeNote, setE2eeNote] = useState<string | null>(null);

  async function runE2eeAction() {
    if (!serverId || !logServerId || !e2eeAction) return;
    setE2eeBusy(true);
    setE2eeError(null);
    try {
      if (e2eeAction === "rekey") {
        await api.rekeyE2eeChannel(serverId, logServerId, channel.id);
        setE2eeNote("Keys refreshed.");
      } else {
        const r = await api.resetE2eeChannel(serverId, logServerId, channel.id);
        setE2eeNote(`Channel rebuilt — ${r.welcomed} member device(s) re-invited.`);
      }
      setE2eeAction(null);
    } catch (e) {
      setE2eeError(String(e));
    } finally {
      setE2eeBusy(false);
    }
  }

  // ── Webhooks tab state ────────────────────────────────────────────────────
  const [webhooks, setWebhooks] = useState<WebhookInfo[]>([]);
  const [webhooksLoaded, setWebhooksLoaded] = useState(false);
  const [webhookLoading, setWebhookLoading] = useState(false);
  const [webhookError, setWebhookError] = useState<string | null>(null);
  // The ingest base comes from the build's default relay (one source of truth in
  // default_relay.rs) -- null if this build has no default relay.
  const [webhookBase, setWebhookBase] = useState<string | null>(null);
  const [newWebhookName, setNewWebhookName] = useState("");
  const [creating, setCreating] = useState(false);
  /** Token result shown once after create or regenerate; null otherwise. */
  const [shownToken, setShownToken] = useState<WebhookTokenResult | null>(null);

  const roles = activeServer?.roles ?? [];

  async function handleSave() {
    if (!serverId) return;
    setSaving(true);
    setError(null);
    try {
      await api.updateChannel(serverId, channel.id, {
        name: name !== channel.name ? name : undefined,
        topic: topic !== (channel.topic ?? "") ? topic : undefined,
        slowModeSecs: slow !== (channel.slow_mode_secs ?? 0) ? slow : undefined,
      });
      setSuccess(true);
      setTimeout(() => setSuccess(false), 2000);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  // ── Webhook handlers ──────────────────────────────────────────────────────
  useEffect(() => {
    api.relayWebhookBase().then(setWebhookBase).catch(() => setWebhookBase(null));
  }, []);

  useEffect(() => {
    if (activeTab !== "webhooks" || webhooksLoaded || !serverId) return;
    setWebhookLoading(true);
    setWebhookError(null);
    api.listWebhooks(serverId, channel.id)
      .then((list) => { setWebhooks(list); setWebhooksLoaded(true); })
      .catch((e) => setWebhookError(String(e)))
      .finally(() => setWebhookLoading(false));
  }, [activeTab, webhooksLoaded, serverId, channel.id]);

  async function handleCreateWebhook() {
    if (!serverId || !newWebhookName.trim()) return;
    setCreating(true);
    setWebhookError(null);
    setShownToken(null);
    try {
      const result = await api.createWebhook(serverId, channel.id, newWebhookName.trim());
      setWebhooks((prev) => [...prev, { id: result.id, channel_id: channel.id, name: newWebhookName.trim() }]);
      setShownToken(result);
      setNewWebhookName("");
    } catch (e) {
      setWebhookError(String(e));
    } finally {
      setCreating(false);
    }
  }

  async function handleDeleteWebhook(id: number) {
    if (!serverId) return;
    setWebhookError(null);
    try {
      await api.deleteWebhook(serverId, id);
      setWebhooks((prev) => prev.filter((w) => w.id !== id));
      if (shownToken?.id === id) setShownToken(null);
    } catch (e) {
      setWebhookError(String(e));
    }
  }

  async function handleRegenerateToken(id: number) {
    if (!serverId) return;
    setWebhookError(null);
    setShownToken(null);
    try {
      const result = await api.regenerateWebhookToken(serverId, id);
      setShownToken(result);
    } catch (e) {
      setWebhookError(String(e));
    }
  }

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div className="modal-dialog settings-modal small" onClick={(e) => e.stopPropagation()}>
        <div className="modal-titlebar">
          <span>#{channel.name}: settings</span>
          <button className="modal-close" onClick={onClose} aria-label="Close"><Icon name="leave" slot="close" /></button>
        </div>
        <div className="settings-layout">
          <nav className="settings-sidebar">
            <button className={`settings-tab settings-nav-item${activeTab === "general" ? " active" : ""}`} onClick={() => setActiveTab("general")}>General</button>
            <button className={`settings-tab settings-nav-item${activeTab === "permissions" ? " active" : ""}`} onClick={() => setActiveTab("permissions")}>Permissions</button>
            <button className={`settings-tab settings-nav-item${activeTab === "webhooks" ? " active" : ""}`} onClick={() => setActiveTab("webhooks")}>Webhooks</button>
          </nav>
        <div className="modal-body settings-content server-settings">

          {activeTab === "general" && (
            <div className="settings-tab-content">
              <div className="connect-section">
                <label className="connect-label">Channel Name</label>
                <input className="connect-input" value={name} onChange={(e) => setName(e.target.value)} />
              </div>
              <div className="connect-section">
                <label className="connect-label">Topic</label>
                <input className="connect-input" value={topic} onChange={(e) => setTopic(e.target.value)} placeholder="Channel topic" />
              </div>
              {channel.channel_type !== "Voice" && (
                <div className="connect-section">
                  <label className="connect-label" htmlFor="slow-mode">Slow mode</label>
                  <select id="slow-mode" className="connect-input" value={slow} onChange={(e) => setSlow(Number(e.target.value))}>
                    {[...new Set([...SLOW_STEPS, slow])].sort((a, b) => a - b).map((s) => <option key={s} value={s}>{s ? `One message every ${waitWords(s)}` : "Off"}</option>)}
                  </select>
                  <p className="settings-help">How long each person waits before they can write here again, threads included. You and moderators can always write.</p>
                </div>
              )}
              {channel.channel_type === "Text" && !isE2ee && (
                <div className="connect-section">
                  <label className="connect-label"><input type="checkbox" checked={!!activeServer?.forums.includes(channel.id)} onChange={(e) => {
                    setError(null);
                    if (serverId) void api.setForum(serverId, channel.id, e.target.checked).catch((err) => setError(String(err)));
                  }} /> Show as a forum</label>
                  <p className="settings-help">Every message becomes a post with a title, and the answers stay together under it. Counts at once; you can switch back and nothing is lost.</p>
                </div>
              )}
              {serverId && activeServer?.forums.includes(channel.id) && <ForumSettings serverId={serverId} channelId={channel.id} />}
              {error && <div className="error-text">{error}</div>}
              {success && <div className="success-text">Saved!</div>}
              <div className="connect-actions">
                <button className="xp-button" onClick={handleSave} disabled={saving}>
                  {saving ? "Saving..." : "Save Changes"}
                </button>
              </div>

              {isE2ee && (
                <div className="connect-section">
                  <div className="connect-section-title">Encryption</div>
                  <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginBottom: 8, lineHeight: 1.5 }}>
                    This channel is end-to-end encrypted: the server stores only ciphertext and
                    the host cannot read it. Keys refresh automatically as people talk — these are
                    manual controls for when something is wrong.
                  </div>
                  {e2eeNote && <div className="success-text" style={{ marginBottom: 8 }}>{e2eeNote}</div>}
                  <div style={{ display: "flex", gap: 6 }}>
                    <button className="xp-button" onClick={() => { setE2eeNote(null); setE2eeAction("rekey"); }}>
                      Refresh keys
                    </button>
                    <button className="xp-button" onClick={() => { setE2eeNote(null); setE2eeAction("reset"); }}>
                      Rebuild channel…
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {activeTab === "permissions" && serverId && (
            <ChannelPermissions serverId={serverId} channel={channel} roles={roles} />
          )}

          {activeTab === "webhooks" && (
            <div className="settings-tab-content">
              <div className="connect-section-title" style={{ marginBottom: 8 }}>Incoming Webhooks</div>
              <p style={{ fontSize: 11, color: "var(--xp-text-muted)", marginBottom: 10 }}>
                Webhooks let external services post messages to this channel. Copy the URL after creating one — the token is shown only once.
              </p>

              {webhookError && <div className="error-text" style={{ marginBottom: 8 }}>{webhookError}</div>}

              {/* Token shown once after create or regenerate */}
              {shownToken && (
                <div className="connect-section" style={{ marginBottom: 12 }}>
                  <label className="connect-label">
                    {shownToken.server_id_hex && webhookBase
                      ? "Webhook URL (copy now — token shown once)"
                      : "Token (copy now — shown once)"}
                  </label>
                  {shownToken.server_id_hex && webhookBase ? (
                    <input
                      className="connect-input"
                      readOnly
                      value={`${webhookBase}/webhook/${shownToken.server_id_hex}/${shownToken.token}`}
                      onFocus={(e) => e.currentTarget.select()}
                    />
                  ) : shownToken.server_id_hex && !webhookBase ? (
                    <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 4 }}>
                      This build has no default relay configured, so there is no address for
                      services to post to. Token: <code>{shownToken.token}</code>
                    </div>
                  ) : (
                    <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 4 }}>
                      This server is not relay-connected — webhooks require the relay to receive inbound HTTP posts.
                    </div>
                  )}
                </div>
              )}

              {/* Existing webhooks list */}
              {webhookLoading && (
                <div style={{ color: "var(--xp-text-muted)", fontSize: 12, marginBottom: 8 }}>Loading...</div>
              )}
              {!webhookLoading && webhooks.length === 0 && webhooksLoaded && (
                <div style={{ color: "var(--xp-text-muted)", fontSize: 13, marginBottom: 8 }}>
                  No webhooks yet.
                </div>
              )}
              {webhooks.map((wh) => (
                <div key={wh.id} className="organizer-row">
                  <span className="organizer-name">{wh.name}</span>
                  <div className="organizer-actions">
                    <button
                      className="organizer-btn"
                      title="Regenerate token"
                      onClick={() => void handleRegenerateToken(wh.id)}
                    >
                      Regenerate
                    </button>
                    <button
                      className="organizer-btn organizer-delete"
                      title="Delete webhook"
                      onClick={() => void handleDeleteWebhook(wh.id)}
                    >
                      <Icon name="remove" />
                    </button>
                  </div>
                </div>
              ))}

              {/* Create new webhook */}
              <div style={{ marginTop: 12, borderTop: "1px solid var(--xp-border)", paddingTop: 10 }}>
                <div className="connect-section-title" style={{ marginBottom: 6, fontSize: 12 }}>Create Webhook</div>
                <div style={{ display: "flex", gap: 6, alignItems: "flex-end" }}>
                  <div style={{ flex: 1 }}>
                    <label className="connect-label">Name</label>
                    <input
                      className="connect-input"
                      placeholder="e.g. CI alerts"
                      value={newWebhookName}
                      onChange={(e) => setNewWebhookName(e.target.value)}
                      onKeyDown={(e) => { if (e.key === "Enter") void handleCreateWebhook(); }}
                    />
                  </div>
                  <button
                    className="xp-button"
                    onClick={() => void handleCreateWebhook()}
                    disabled={creating || !newWebhookName.trim()}
                  >
                    {creating ? "Creating..." : "Create"}
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>
        </div>
      </div>

      {e2eeAction === "rekey" && (
        <E2eeConfirmDialog
          title="Refresh this channel's keys?"
          consequence={
            <>
              This rotates the channel&apos;s encryption keys so anyone removed can no longer
              read new messages. Everyone currently in the channel keeps their access, and
              nothing already sent is affected.
              <br /><br />
              Normally this happens by itself. Use it if the channel has stopped accepting
              messages and is asking for a key refresh.
            </>
          }
          confirmLabel="Refresh keys"
          busy={e2eeBusy}
          error={e2eeError}
          onCancel={() => setE2eeAction(null)}
          onConfirm={runE2eeAction}
        />
      )}

      {e2eeAction === "reset" && (
        <E2eeConfirmDialog
          title="Rebuild this channel from scratch?"
          consequence={
            <>
              <strong>This cannot be undone.</strong> The channel&apos;s encryption is torn down
              and rebuilt, and every member has to be re-invited into it by their client.
              <br /><br />
              Messages already sent stay readable <em>only</em> on devices that already
              decrypted them. Anyone who had not read them — and any device that reinstalls —
              loses them for good.
              <br /><br />
              This is a last resort for a channel that is broken and cannot be repaired any
              other way. Try <strong>Refresh keys</strong> first.
            </>
          }
          confirmLabel="Rebuild channel"
          busy={e2eeBusy}
          error={e2eeError}
          onCancel={() => setE2eeAction(null)}
          onConfirm={runE2eeAction}
        />
      )}
    </div>
  );
}
