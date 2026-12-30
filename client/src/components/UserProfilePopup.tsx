import { setPhoneView } from "../lib/layout";
import { useState, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import type { MemberInfo, RoleInfo } from "../lib/types";
import { publicKeyToString, memberDisplayName } from "../lib/types";
import * as api from "../lib/tauri-bridge";
import { loadHistory } from "../lib/history";
import { useApp, useActiveServer } from "../context/ServerContext";
import { useMemberProfile } from "../hooks/useMemberProfile";
import ProfileEffect, { PROFILE_EFFECTS } from "./ProfileEffect";
import { useDataSaver } from "../context/DataSaverContext";
import { toast } from "../lib/toast";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import PresenceLine from "./PresenceLine";
import BigPicture from "./BigPicture";
import Formatted from "./Formatted";
import { useClickAnchoredPosition } from "../lib/useClickAnchoredPosition";

interface Props {
  member: MemberInfo;
  roles: RoleInfo[];
  position: { x: number; y: number };
  onClose: () => void;
  isSelf?: boolean;
  serverId: string;
}

export default function UserProfilePopup({ member: initialMember, roles: initialRoles, position, onClose, isSelf, serverId }: Props) {
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const pkStr = publicKeyToString(initialMember.public_key);

  // Read live member and roles from context so they update in real-time
  const member = activeServer?.members.find(m => publicKeyToString(m.public_key) === pkStr) ?? initialMember;
  const roles = activeServer?.roles ?? initialRoles;
  const memberRoles = roles.filter(r => member.role_ids.includes(r.id) && r.name !== "@everyone");
  // The server decides; this only leaves out buttons that would do nothing.
  const [ownPk, setOwnPk] = useState<string | null>(null);
  useEffect(() => { api.getPublicKey().then(setOwnPk).catch(() => {}); }, []);
  const mayGiveRoles = ownPk != null && activeServer != null && hasPermission(getActorPermissions(activeServer.members, activeServer.roles, ownPk, activeServer.ownerPublicKey).bits, PERMISSIONS.MANAGE_ROLES);
  const joinDate = new Date(member.joined_at * 1000).toLocaleDateString([], {
    year: "numeric", month: "short", day: "numeric"
  });
  const initial = memberDisplayName(member.display_name).charAt(0).toUpperCase();

  const defaultHue = Math.abs(pkStr.split("").reduce((a, c) => a + c.charCodeAt(0), 0)) % 360;
  const defaultBannerColor = `hsl(${defaultHue}, 50%, 40%)`;

  const { avatarUrl: remoteAvatarUrl, status: remoteStatus, effect: remoteEffect } =
    useMemberProfile(serverId, pkStr, member.profile_hash);

  const [bio, setBio] = useState<string | null>(null);
  /** The first private message between us here. */
  const [since, setSince] = useState<number | null>(null);
  const [level, setLevel] = useState<api.LevelRow | null>(null);
  useEffect(() => { let gone = false; api.getLevels(serverId, pkStr).then((l) => { if (!gone) setLevel(l.about); }).catch(() => {}); return () => { gone = true; }; }, [serverId, pkStr]);
  const [big, setBig] = useState(false);
  /** My own chosen effect. Other people's arrive on their signed profile. */
  const [myEffect, setMyEffect] = useState<string | null>(null);
  const [pickingEffect, setPickingEffect] = useState(false);
  const { settings: ds } = useDataSaver();
  // Someone else's decoration should never override this viewer's wishes, so
  // both the app's own switch and the OS setting can turn it off.
  const effectsAllowed =
    ds.profileEffects !== false &&
    !(typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);

  // Mine comes from disk; everyone else's rides on their signed profile.
  const shownEffect = isSelf ? myEffect : remoteEffect;

  async function chooseEffect(id: string | null) {
    setMyEffect(id);
    setPickingEffect(false);
    try {
      await api.setProfileEffect(id);
    } catch (err) {
      toast.error(`Couldn't save your profile effect: ${err}`);
    }
  }
  const [banner, setBanner] = useState<string | null>(null);
  const [pronouns, setPronouns] = useState("");
  /** Mine while I write them; null: not writing. */
  const [writing, setWriting] = useState<string | null>(null);
  const [bannerColor, setBannerColor] = useState(defaultBannerColor);
  const [editingBio, setEditingBio] = useState(false);
  const [bioInput, setBioInput] = useState("");
  const [avatarUrl, setAvatarUrl] = useState<string | null>(null);
  const [overrideUrl, setOverrideUrl] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [editingStatus, setEditingStatus] = useState(false);
  const [statusInput, setStatusInput] = useState("");
  const [editingName, setEditingName] = useState(false);
  const [nameInput, setNameInput] = useState("");

  useEffect(() => {
    if (isSelf) {
      api.getBio().then(b => { if (b) setBio(b); });
      api.getProfileColor().then(c => { if (c) setBannerColor(c); });
      api.getBanner().then(setBanner).catch(() => {});
      api.getPronouns().then((p) => setPronouns(p ?? "")).catch(() => {});
      api.getProfileEffect().then(setMyEffect).catch(() => {});
      api.getAvatar().then(url => { if (url) setAvatarUrl(url); });
      api.getServerAvatarOverride(serverId).then(url => { if (url) setOverrideUrl(url); });
      api.getProfileStatus().then(s => { if (s) setStatus(s); });
      return;
    }
    let current = true;
    api.getAbout(serverId, pkStr).then((a) => {
      if (!current) return;
      setBio(a.text || null); setSince(a.writing_since); setPronouns(a.pronouns); setBanner(a.banner);
      if (a.colour) setBannerColor(a.colour);
    }).catch(() => {});
    return () => { current = false; };
  }, [isSelf, serverId, pkStr]);

  const shownAvatar = isSelf ? (overrideUrl ?? avatarUrl) : remoteAvatarUrl;

  // `<input type="color">` only speaks hex, and the default banner is an hsl()
  // string derived from the key, so the picker needs the same colour in the form
  // it understands -- otherwise opening it shows black and "cancel" silently
  // becomes "set it to black".
  function hslToHex(h: number, s: number, l: number): string {
    const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
    const channel = (n: number) => {
      const k = (n + h / 30) % 12;
      const v = l / 100 - a * Math.max(-1, Math.min(k - 3, Math.min(9 - k, 1)));
      return Math.round(255 * v).toString(16).padStart(2, "0");
    };
    return `#${channel(0)}${channel(8)}${channel(4)}`;
  }

  const pickerValue = /^#[0-9a-fA-F]{6}$/.test(bannerColor)
    ? bannerColor
    : hslToHex(defaultHue, 50, 40);

  async function chooseBannerColor(color: string) {
    // Optimistic: the write is a local file, and reverting a banner colour on a
    // failed write would be more confusing than leaving it.
    setBannerColor(color);
    try {
      await api.setProfileColor(color);
    } catch (err) {
      toast.error(`Couldn't save your profile colour: ${err}`);
    }
  }

  async function chooseBanner(path: string | null) {
    try { setBanner(await api.setBanner(path)); } catch (err) { toast.error(`Couldn't set the picture: ${err}`); }
  }

  async function savePronouns() {
    const p = (writing ?? "").trim();
    try { await api.setPronouns(p); setPronouns(p); setWriting(null); } catch (err) { toast.error(`Couldn't save them: ${err}`); }
  }

  async function saveBio() {
    const trimmed = bioInput.trim();
    try { await api.setBio(trimmed); } catch (err) { toast.error(`Couldn't save it: ${err}`); return; }
    setBio(trimmed || null);
    setEditingBio(false);
  }

  // Position the card toward the chat area (away from the member list on the right),
  // capped to the viewport, using scale-aware positioning via the shared helper.
  const cardRef = useRef<HTMLDivElement>(null);
  const posStyle = useClickAnchoredPosition(cardRef, position, {
    anchor: "toward-center",
    capHeight: true,
    elementW: 300, // .profile-card CSS width
  });
  const style: React.CSSProperties = {
    ...posStyle,
    zIndex: 1000,
  };

  return createPortal(
    <>
      <div style={{ position: "fixed", inset: 0, zIndex: 999 }} onClick={onClose} />
      {big && shownAvatar && <BigPicture src={shownAvatar} name={memberDisplayName(member.display_name)} onClose={() => setBig(false)} />}
      <div ref={cardRef} className="profile-card" style={style}>
        {/* Your own is editable. Its buttons stay at the top: the row with the picture lies over the lower part and takes the clicks. */}
        <div className={`profile-card-banner${banner ? " with-picture" : ""}`} style={{ background: bannerColor, position: "relative", overflow: "hidden" }}>
          {banner && <img className="profile-banner-picture" src={banner} alt="" />}
          <ProfileEffect effectId={shownEffect} enabled={effectsAllowed} />
          {isSelf && <div className="banner-buttons">
            <button className="avatar-change-btn" title="A picture up here instead of the colour. Everybody on your servers can see it" onClick={async () => { const p = await api.pickFile(); if (p) await chooseBanner(p); }}>Picture</button>
            {banner && <button className="avatar-change-btn" title="Take the picture away" onClick={() => { void chooseBanner(null); }}>Remove</button>}
          </div>}
          {isSelf && (
            <button
              className="avatar-change-btn"
              title="Change your profile effect"
              aria-expanded={pickingEffect}
              onClick={() => setPickingEffect((v) => !v)}
              style={{ position: "absolute", right: 38, top: 6, marginTop: 0 }}
            >
              Effect
            </button>
          )}
          {isSelf && (
            <label
              title="Change your profile colour"
              style={{
                position: "absolute",
                right: 6,
                top: 6,
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                cursor: "pointer",
              }}
            >
              <input
                type="color"
                value={pickerValue}
                onChange={(e) => { void chooseBannerColor(e.target.value); }}
                style={{ width: 22, height: 18, padding: 0, border: "1px solid currentColor", borderRadius: 2, background: "none", cursor: "pointer" }}
              />
            </label>
          )}
        </div>

        {/* Avatar */}
        <div className="profile-card-avatar-row">
          <div className="profile-card-avatar" style={{ background: shownAvatar ? "none" : bannerColor }}>
            {shownAvatar ? (
              <button className="profile-face-big" title="See it big" aria-label="See the picture big" onClick={() => setBig(true)}><img src={shownAvatar} alt="" style={{ width: "100%", height: "100%", borderRadius: "50%", objectFit: "cover" }} /></button>
            ) : (
              initial
            )}
          </div>
          {isSelf && (
            <div className="avatar-change-group">
              <button className="avatar-change-btn" onClick={async () => {
                const path = await api.pickFile();
                if (path) {
                  try {
                    const url = await api.setAvatar(path);
                    setAvatarUrl(url);
                  } catch (err) {
                    toast.error(`Couldn't set avatar: ${err}`);
                  }
                }
              }}>Change</button>
              <button className="avatar-change-btn" onClick={async () => {
                const path = await api.pickFile();
                if (path) {
                  try {
                    const url = await api.setServerAvatarOverride(serverId, path);
                    setOverrideUrl(url);
                  } catch (err) {
                    toast.error(`Couldn't set server avatar: ${err}`);
                  }
                }
              }}>This server</button>
              {overrideUrl && (
                <button className="avatar-change-btn" onClick={async () => {
                  await api.clearServerAvatarOverride(serverId);
                  setOverrideUrl(null);
                }}>Reset</button>
              )}
            </div>
          )}
        </div>

        {/* Info */}
        <div className="profile-card-body">
          {isSelf && pickingEffect && <div className="effect-choice" role="group" aria-label="Profile effect">
            {[{ id: null, name: "None", blurb: "" }, ...PROFILE_EFFECTS].map((e) =>
              <button key={e.id ?? ""} className="xp-button quiet" aria-pressed={myEffect === e.id} title={e.blurb} onClick={() => { void chooseEffect(e.id); }}>{e.name}</button>)}
          </div>}
          {isSelf && editingName ? (
            <input
              className="profile-card-status-input"
              value={nameInput}
              maxLength={128}
              autoFocus
              onChange={(e) => setNameInput(e.target.value)}
              onKeyDown={async (e) => {
                if (e.key === "Enter") {
                  const v = nameInput.trim();
                  if (!v) { toast.error("Display name cannot be empty"); return; }
                  try {
                    await api.setDisplayName(v);
                    setEditingName(false); // member list refreshes via member_profile_updated
                  } catch (err) { toast.error(`Couldn't save name: ${err}`); }
                }
                if (e.key === "Escape") setEditingName(false);
              }}
              onBlur={() => setEditingName(false)}
              placeholder="Set a display name..."
            />
          ) : (
            <div
              className="profile-card-name"
              onClick={isSelf ? () => {
                const cur = member.display_name;
                const isPlaceholder = !cur || /^vk_[0-9a-f]{8}$/.test(cur);
                setNameInput(isPlaceholder ? "" : cur);
                setEditingName(true);
              } : undefined}
              style={isSelf ? { cursor: "text", display: "inline-flex", alignItems: "center", gap: 6 } : undefined}
              title={isSelf ? "Click to edit your display name" : undefined}
            >
              <span>{memberDisplayName(member.display_name)}</span>
              {isSelf && (
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                  strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"
                  style={{ opacity: 0.55, flexShrink: 0 }} aria-hidden="true">
                  <path d="M12 20h9" />
                  <path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4 12.5-12.5Z" />
                </svg>
              )}
            </div>
          )}
          {writing !== null
            ? <input className="profile-card-status-input" value={writing} maxLength={api.MOST_PRONOUNS} autoFocus aria-label="Pronouns" placeholder="Such as they/them"
                onChange={(e) => setWriting(e.target.value)} onBlur={() => setWriting(null)} onKeyDown={(e) => { if (e.key === "Enter") void savePronouns(); if (e.key === "Escape") { e.stopPropagation(); setWriting(null); } }} />
            : isSelf ? <button className="profile-pronouns" title="Click to change them. Everybody on your servers can read this" onClick={() => setWriting(pronouns)}>{pronouns || "Add your pronouns"}</button>
            : pronouns && <div className="profile-pronouns">{pronouns}</div>}
          <div className="profile-card-id">{pkStr.slice(0, 18)}...</div>

          {member.presence && <div className="profile-presence"><PresenceLine presence={member.presence} /></div>}

          {(isSelf || remoteStatus) && (
            <div className="profile-card-status">
              {isSelf ? (
                editingStatus ? (
                  <input
                    className="profile-card-status-input"
                    value={statusInput}
                    maxLength={128}
                    autoFocus
                    onChange={(e) => setStatusInput(e.target.value)}
                    onKeyDown={async (e) => {
                      if (e.key === "Enter") {
                        const v = statusInput.trim() || null;
                        try {
                          await api.setProfileStatus(v);
                          setStatus(v);
                          setEditingStatus(false);
                        } catch (err) { toast.error(`Couldn't save status: ${err}`); }
                      }
                      if (e.key === "Escape") setEditingStatus(false);
                    }}
                    placeholder="Set a status..."
                  />
                ) : (
                  <span onClick={() => { setEditingStatus(true); setStatusInput(status || ""); }} style={{ cursor: "text" }}>
                    {status || "Set a status..."}
                  </span>
                )
              ) : (
                <span>{remoteStatus}</span>
              )}
            </div>
          )}

          <div className="profile-card-divider" />

          {/* Bio */}
          {(bio || isSelf) && (
            <div className="profile-card-section">
              <div className="profile-card-label">ABOUT ME</div>
              {editingBio ? (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <textarea
                    className="profile-card-bio-input"
                    value={bioInput}
                    onChange={(e) => setBioInput(e.target.value)}
                    maxLength={api.MOST_ABOUT}
                    rows={6}
                    aria-label="About me"
                    autoFocus
                    placeholder="Tell people about yourself..."
                  />
                  <div style={{ display: "flex", gap: 4, justifyContent: "flex-end", alignItems: "center" }}>
                    <span className="bio-note">Everybody on your servers can read this. {api.MOST_ABOUT - [...bioInput].length} left</span>
                    <button className="xp-button quiet" onClick={() => setEditingBio(false)} style={{ fontSize: 10, padding: "2px 8px" }}>Cancel</button>
                    <button className="xp-button" onClick={saveBio} style={{ fontSize: 10, padding: "2px 8px" }}>Save</button>
                  </div>
                </div>
              ) : (
                <div className="profile-card-bio" onClick={() => {
                  if (isSelf) { setEditingBio(true); setBioInput(bio || ""); }
                }} style={isSelf ? { cursor: "text" } : undefined}>
                  {bio ? <Formatted text={bio} /> : isSelf ? "Click to add a bio..." : ""}
                </div>
              )}
            </div>
          )}

          {/* Member Since */}
          <div className="profile-card-section">
            <div className="profile-card-label">MEMBER SINCE</div>
            <div className="profile-card-value">{joinDate}</div>
          </div>
          {since != null && <div className="profile-card-section">
            <div className="profile-card-label">WRITING WITH YOU SINCE</div>
            <div className="profile-card-value">{new Date(since * 1000).toLocaleDateString([], { year: "numeric", month: "short", day: "numeric" })}</div>
          </div>}

          {level && <div className="profile-card-section">
            <div className="profile-card-label">LEVEL</div>
            <div className="profile-card-value">{level.level}, place {level.place}</div>
          </div>}

          {/* Roles */}
          {memberRoles.length > 0 && (
            <div className="profile-card-section">
              <div className="profile-card-label">ROLES</div>
              <div className="profile-card-roles">
                {memberRoles.map(r => {
                  return (
                    <span key={r.id} className="profile-card-role" style={{
                      borderLeftColor: r.color || "var(--xp-border)",
                    }}>
                      {r.color && <span className="role-dot" style={{ background: r.color }} />}
                      {r.name}
                    </span>
                  );
                })}
              </div>
            </div>
          )}
          {!isSelf && mayGiveRoles && (
            <div className="profile-card-section">
              <div className="profile-card-label">MANAGE ROLES</div>
              <div className="profile-card-roles">
                {roles.filter(r => r.name !== "@everyone").map(r => {
                  const hasRole = member.role_ids.includes(r.id);
                  return (
                    <span
                      key={r.id}
                      className={`profile-card-role ${hasRole ? "active" : ""}`}
                      style={{ cursor: "pointer" }}
                      onClick={async () => {
                        try {
                          if (hasRole) await api.removeRole(serverId, pkStr, r.id);
                          else await api.assignRole(serverId, pkStr, r.id);
                          // Refresh members to get updated role_ids
                          const members = await api.getMembers(serverId);
                          dispatch({ type: "SET_MEMBERS", serverId, payload: members });
                        } catch (e) {
                          console.error("role toggle failed:", e);
                        }
                      }}
                    >
                      {hasRole ? "- " : "+ "}{r.name}
                    </span>
                  );
                })}
              </div>
            </div>
          )}
          {!isSelf && (
            <div className="profile-card-actions">
              <button className="xp-button profile-action-btn" onClick={async () => {
                try {
                  const result = await api.openDm(serverId, pkStr);
                  const dms = await api.listDms(serverId);
                  dispatch({ type: "SET_DMS", serverId, payload: dms });
                  dispatch({ type: "SELECT_CHANNEL", serverId, payload: result.channel.id });
                  setPhoneView("chat");
                  await loadHistory(dispatch, serverId, result.channel, pkStr);
                  onClose();
                } catch (e) {
                  console.error("open dm failed:", e);
                }
              }}>Message</button>
              <button className="xp-button quiet profile-action-btn profile-block-btn" onClick={async () => {
                try { await api.blockUser(serverId, pkStr); } catch {}
                onClose();
              }}>Block</button>
            </div>
          )}
        </div>
      </div>
    </>,
    document.body,
  );
}
