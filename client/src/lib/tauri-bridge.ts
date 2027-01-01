import { loadFresh, membersKey } from "./freshInfo";
import { pickOnPhone, toDownloads } from "./phoneFiles";
import { PHONE } from "./system";
import { noteOnPhone } from "./phoneNotes";
import { beginPhoneCall, endPhoneCall } from "./phoneCall";
import { amBusy } from "./myStatus";
import { invoke } from "@tauri-apps/api/core";
import type { ForumInfo, PollMore, ConnectResult, SendMessageResult, MessageInfo, MessageInfoV2, ServerInfoV2, MemberInfo, ChannelInfo, CategoryInfo, RoleInfo, DmEntry, BannedMember, BotAlertInfo, WebhookInfo, WebhookTokenResult, CommandInfo, PollInfo, CardInfo, GiveawayInfo, EventInfo, EventState, ReminderInfo, PostInfo } from "./types";
import type { EmbedOutcome } from "./linkEmbed";

export interface UploadOutcome {
  fileId: number;
  contentHash: string;
  declaredType: string;
  size: number;
}

export interface AttachmentCapInput {
  contentHash: string;
  declaredType: string;
  size: number;
}

// ── Server management (no serverId needed) ───────────────────────────────────

/** Fires with the server's id after every new connection to it. The server knows nothing yet of what this app wants to hear. */
export const CONNECTED_EVENT = "farder:connected";

export async function connectServer(address: string, inviteCode?: string, setupToken?: string): Promise<ConnectResult> {
  const result = await invoke<ConnectResult>("connect_server", {
    address,
    inviteCode: inviteCode ?? null,
    setupToken: setupToken ?? null,
  });
  window.dispatchEvent(new CustomEvent<string>(CONNECTED_EVENT, { detail: address }));
  return result;
}

/** Owner only: allow or stop a member keeping a full copy of the server. A replica sees EVERYTHING the
 *  host sees. Returns the replicas (as `vk_...` keys) afterwards. */
export async function setReplica(serverId: string, member: string, enabled: boolean): Promise<string[]> {
  return invoke<string[]>("set_replica", { serverId, member, enabled });
}

/** Owner only: who may keep a full copy (`vk_...` keys), and who asks to. */
export async function listReplicas(serverId: string): Promise<Replicas> {
  return invoke<Replicas>("list_replicas", { serverId });
}

export interface Replicas { members: string[]; asking: string[] }

/** The copy of a server on this computer. `copy.taken_at` in seconds, `progress` 0 to 1 while it is being fetched. */
export interface ServerCopy {
  on: boolean;
  hosted_here: boolean;
  supported: boolean;
  allowed: boolean;
  asked: boolean;
  /** Who the owner lets keep a copy (`vk_...`). */
  holders: string[];
  copy: { name: string; taken_at: number; size: number; events: number; files: number; files_here: number } | null;
  progress: number | null;
  error: string | null;
  /** "Let the others use it while the host is off", and whether the server can pass that on. */
  open: boolean;
  can_open: boolean;
  /** Whose copies the members can use then (`vk_...`). */
  doors: string[];
}

/** "Let the others use it while the host is off". On needs the host, which tells the others. */
export async function setCopyOpen(serverId: string, on: boolean): Promise<void> {
  return invoke<void>("set_copy_open", { serverId, on });
}

/** Messages written while the host was off that it did not take, until they are dismissed. */
export interface RefusedMessage { channel_id: number; content: string; reason: string }
export async function getRefusedMessages(logServerId: string): Promise<RefusedMessage[]> {
  return invoke<RefusedMessage[]>("get_refused_messages", { logServerId });
}
export async function forgetRefusedMessages(logServerId: string): Promise<void> {
  return invoke<void>("forget_refused_messages", { logServerId });
}

export async function getServerCopy(serverId: string): Promise<ServerCopy> {
  return invoke<ServerCopy>("get_server_copy", { serverId });
}

/** "Keep a copy of this server on my computer". On asks the owner; nothing is copied before their yes. */
export async function setKeepCopy(serverId: string, on: boolean): Promise<void> {
  return invoke<void>("set_keep_copy", { serverId, on });
}

export async function saveServerCopyNow(serverId: string): Promise<void> {
  return invoke<void>("save_server_copy_now", { serverId });
}

export async function deleteServerCopy(serverId: string): Promise<void> {
  return invoke<void>("delete_server_copy", { serverId });
}

/** Every copy of a server on this computer, also of servers no longer in the list. */
export interface SavedCopy { id: string; in_list: boolean; copy: NonNullable<ServerCopy["copy"]> }
export async function listSavedCopies(): Promise<SavedCopy[]> {
  return invoke<SavedCopy[]>("list_saved_copies");
}

export async function deleteSavedCopy(id: string): Promise<void> {
  return invoke<void>("delete_saved_copy", { id });
}

/** Owner, while the host is off and the copy on this computer is open: this computer becomes the host. */
export async function runServerHere(serverId: string): Promise<void> {
  return invoke<void>("run_server_here", { serverId });
}

/** Backup addresses (host:port) tried in order when the host does not answer: a replica serving a
 *  read-only saved copy. Kept on this device only. */
export async function getFallbackAddresses(address: string): Promise<string[]> {
  return invoke<string[]>("get_fallback_addresses", { address });
}

export async function setFallbackAddresses(address: string, addresses: string[]): Promise<void> {
  await invoke("set_fallback_addresses", { address, addresses });
}

/** The backup address this server is currently reached through (a read-only saved copy), or null when
 *  connected to the host (or not connected). */
export async function getConnectionRoute(serverId: string): Promise<string | null> {
  return invoke<string | null>("get_connection_route", { serverId });
}

/** `Some(where it moved)` when this app is connected to a host the owner has replaced (promotion):
 *  the app only reads from it. */
export async function getMovedHost(serverId: string): Promise<string | null> {
  return invoke<string | null>("get_moved_host", { serverId });
}

/** Owner only: make the read-only copy at `copyAddress` the host of this server. Returns a short
 *  confirmation; the app then reconnects, the new host first. */
export async function promoteCopy(serverId: string, copyAddress: string): Promise<string> {
  return invoke<string>("promote_copy", { serverId, copyAddress });
}

/** Stops being a member of a server. `LeaveServer.tsx` also takes it off the list. */
export const leaveServer = (serverId: string, logServerId: string | null) => invoke<void>("leave_server", { serverId, logServerId });

export async function disconnectServer(serverId: string): Promise<void> {
  return invoke<void>("disconnect_server", { serverId });
}

export async function listServers(): Promise<{ id: string; name: string }[]> {
  return invoke<{ id: string; name: string }[]>("list_servers");
}

export async function getSavedServers(): Promise<{ id: string; name: string; local?: unknown }[]> {
  return invoke<{ id: string; name: string; local?: unknown }[]>("get_saved_servers");
}

export async function restartLocalServers(): Promise<{ id: string; name: string }[]> {
  return invoke<{ id: string; name: string }[]>("restart_local_servers");
}

// ── Identity (no serverId) ────────────────────────────────────────────────────

export async function getPublicKey(): Promise<string | null> {
  return invoke<string | null>("get_public_key");
}

export type IdentityStatus = "none" | "plaintext" | "encrypted";

export interface CreateIdentityResult {
  public_key: string;
  recovery_phrase: string;
}

export async function identityStatus(): Promise<IdentityStatus> {
  return invoke<IdentityStatus>("identity_status");
}

export async function createIdentity(pin: string): Promise<CreateIdentityResult> {
  return invoke<CreateIdentityResult>("create_identity", { pin });
}

export async function unlockIdentity(pin: string): Promise<string> {
  return invoke<string>("unlock_identity", { pin });
}

export async function migratePlaintextIdentity(pin: string): Promise<CreateIdentityResult> {
  return invoke<CreateIdentityResult>("migrate_plaintext_identity", { pin });
}

export async function restoreIdentity(phrase: string, pin: string): Promise<string> {
  return invoke<string>("restore_identity", { phrase, pin });
}

// ---- getting the account back (docs/account-recovery-design.md) ----

export type AccountBackupWarning = "opened" | "missing" | "changed";
/** The locked copy a server keeps for the signed-in account; all null = none. */
export interface AccountBackupStatus {
  recovery_name: string | null;
  created_at: number | null;
  last_opened: number | null;
  warning: AccountBackupWarning | null;
}
export interface AccountBackupSetup { recovery_name: string; words: string; secret: string; qr: string[] }

/** The 24 words again; rejects on a wrong PIN. */
export async function showRecoveryPhrase(pin: string): Promise<string> {
  return invoke<string>("show_recovery_phrase", { pin });
}
/** Whether to look at this server's copy by itself after connecting (not at one too old to answer). */
export async function accountBackupMayAsk(serverId: string): Promise<boolean> {
  return invoke<boolean>("account_backup_may_ask", { serverId });
}
export async function accountBackupStatus(serverId: string): Promise<AccountBackupStatus> {
  return invoke<AccountBackupStatus>("account_backup_status", { serverId });
}
export async function accountBackupAcknowledge(serverId: string): Promise<AccountBackupStatus> {
  return invoke<AccountBackupStatus>("account_backup_acknowledge", { serverId });
}
/** Makes the words and the square code. Nothing is sent before `accountBackupSave`. */
export async function accountBackupPrepare(serverId: string, pin: string): Promise<AccountBackupSetup> {
  return invoke<AccountBackupSetup>("account_backup_prepare", { serverId, pin });
}
export async function accountBackupSave(serverId: string, code: string): Promise<AccountBackupStatus> {
  return invoke<AccountBackupStatus>("account_backup_save", { serverId, code });
}
export async function accountBackupRemove(serverId: string, pin: string): Promise<AccountBackupStatus> {
  return invoke<AccountBackupStatus>("account_backup_remove", { serverId, pin });
}
export interface AccountEntry { id: string; name: string | null; current: boolean }
/** `hosting`: the open account hosts servers on this computer, which stop while another account is open. */
export interface Accounts { accounts: AccountEntry[]; hosting: boolean }
export async function listAccounts(): Promise<Accounts> {
  return invoke<Accounts>("list_accounts");
}
/** Farder closes and opens at that account's PIN screen; null = a new account. The open account's own id = log out. */
export async function switchAccount(id: string | null): Promise<void> {
  return invoke("switch_account", { id });
}
/** Signed out: get the locked copy with a code. It stays in the app's memory for `accountBackupRestore`. */
export async function accountBackupFetch(link: string, recoveryName: string, code: string): Promise<void> {
  await invoke("account_backup_fetch", { link, recoveryName, code });
}
/** Opens it with the six words and signs in; resolves to the public key. */
export async function accountBackupRestore(words: string, pin: string): Promise<string> {
  return invoke<string>("account_backup_restore", { words, pin });
}

// Save the recovery phrase as a PNG (rendered on a canvas, passed as raw
// base64) via a native Save dialog. Resolves true if saved, false if cancelled.
export async function saveRecoveryImage(pngBase64: string): Promise<boolean> {
  return invoke<boolean>("save_recovery_image", { pngBase64 });
}

export async function setDisplayName(name: string): Promise<void> {
  return invoke<void>("set_display_name", { name });
}

export async function getDisplayName(): Promise<string | null> {
  return invoke<string | null>("get_display_name");
}

export async function setBio(bio: string): Promise<void> {
  return invoke<void>("set_bio", { bio });
}

export async function getBio(): Promise<string | null> {
  return invoke<string | null>("get_bio");
}

export async function setProfileColor(color: string): Promise<void> {
  return invoke<void>("set_profile_color", { color });
}

export async function getProfileColor(): Promise<string | null> {
  return invoke<string | null>("get_profile_color");
}

export async function getLastServer(): Promise<string | null> {
  return invoke<string | null>("get_last_server");
}

export async function setLastServer(address: string): Promise<void> {
  return invoke<void>("save_last_server", { address });
}

export async function pickFile(): Promise<string | null> {
  return PHONE ? pickOnPhone() : invoke<string | null>("pick_file");
}

export async function setAvatar(filePath: string): Promise<string> {
  return invoke<string>("set_avatar", { filePath });
}

export async function getAvatar(): Promise<string | null> {
  return invoke<string | null>("get_avatar");
}

export async function setServerAvatar(serverId: string, filePath: string): Promise<string> {
  return invoke<string>("set_server_avatar", { serverId, filePath });
}

export async function getServerAvatar(serverId: string): Promise<string | null> {
  return invoke<string | null>("get_server_avatar", { serverId });
}

export interface MemberProfileView {
  avatar_data_url: string | null;
  status: string | null;
  /** Bundled profile-effect id, carried on the signed profile. */
  effect: string | null;
}

export async function getMemberProfile(serverId: string, publicKey: string, profileHash: string): Promise<MemberProfileView | null> {
  return invoke<MemberProfileView | null>("get_member_profile", { serverId, publicKey, profileHash });
}

/** What a member says about themselves, as they signed it. All empty: nothing, or a server that is too old. */
export interface AboutView { text: string; colour: string; pronouns: string; banner: string | null; writing_since: number | null }
export const getAbout = (serverId: string, publicKey: string) => invoke<AboutView>("get_about", { serverId, publicKey });
export const setPronouns = (pronouns: string) => invoke<void>("set_pronouns", { pronouns });
export const getPronouns = () => invoke<string | null>("get_pronouns");
/** Makes the picture of my card from any picture file; null takes it away. Answers with it, as an address for an image. */
export const setBanner = (filePath: string | null) => invoke<string | null>("set_banner", { filePath });
export const getBanner = () => invoke<string | null>("get_banner");
/** Characters in `setPronouns`. */
export const MOST_PRONOUNS = 40;
/** Characters in `setBio`. */
export const MOST_ABOUT = 1000;

/** The bundled profile-effect id this identity has chosen, or null. An id the
 *  client renders from what it ships with — never an asset, so opening a profile
 *  fetches nothing. */
export async function getProfileEffect(): Promise<string | null> {
  return invoke<string | null>("get_profile_effect");
}

export async function setProfileEffect(effect: string | null): Promise<void> {
  return invoke("set_profile_effect", { effect });
}

export async function getProfileStatus(): Promise<string | null> {
  return invoke<string | null>("get_profile_status");
}

export async function setProfileStatus(status: string | null): Promise<void> {
  return invoke<void>("set_profile_status", { status });
}

export async function setServerAvatarOverride(serverId: string, filePath: string): Promise<string> {
  return invoke<string>("set_server_avatar_override", { serverId, filePath });
}

export async function clearServerAvatarOverride(serverId: string): Promise<void> {
  return invoke<void>("clear_server_avatar_override", { serverId });
}

export async function getServerAvatarOverride(serverId: string): Promise<string | null> {
  return invoke<string | null>("get_server_avatar_override", { serverId });
}

export async function listFavorites(): Promise<FavoriteEntry[]> {
  return invoke<FavoriteEntry[]>("list_favorites");
}

export async function removeFavorite(id: string): Promise<void> {
  return invoke<void>("remove_favorite", { id });
}

// ── Per-server commands (all gain serverId) ───────────────────────────────────

export async function sendMessage(serverId: string, channelId: number, content: string, replyTo?: number, attachmentIds?: number[]): Promise<SendMessageResult> {
  return invoke<SendMessageResult>("send_message", { serverId, channelId, content, replyTo: replyTo ?? null, attachmentIds: attachmentIds ?? [] });
}

export async function submitEvent(
  serverId: string,    // connection key (address) — routes the request
  logServerId: string, // genesis hash — stamps the event + keys the device chain
  channelId: number,
  content: string,
  replyTo?: string | null,
  attachments: AttachmentCapInput[] = [],
): Promise<{ event_hash: string; timestamp: number }> {
  return invoke("submit_event", { serverId, logServerId, channelId, content, replyTo: replyTo ?? null, attachments });
}

export async function redactAttachment(serverId: string, logServerId: string, contentHash: string): Promise<{ event_hash: string; timestamp: number }> {
  return invoke("redact_attachment", { serverId, logServerId, contentHash });
}

export async function fetchHistory(serverId: string, channelId: number, beforeId?: number, limit?: number): Promise<MessageInfo[]> {
  return invoke<MessageInfo[]>("fetch_history", { serverId, channelId, beforeId: beforeId ?? null, limit: limit ?? null });
}

export async function fetchHistoryV2(serverId: string, channelId: number, beforeId?: number, limit?: number): Promise<MessageInfoV2[]> {
  return invoke<MessageInfoV2[]>("fetch_history_v2", { serverId, channelId, beforeId: beforeId ?? null, limit: limit ?? null });
}

export async function subscribeChannels(serverId: string, channelIds: number[]): Promise<void> {
  return invoke<void>("subscribe_channels", { serverId, channelIds });
}

export async function getServerInfo(serverId: string): Promise<ConnectResult> {
  return invoke<ConnectResult>("get_server_info", { serverId });
}

export async function getServerInfoV2(serverId: string): Promise<ServerInfoV2> {
  return loadFresh(serverId, () => invoke<ServerInfoV2>("get_server_info_v2", { serverId }));
}

/** The answer replaces the list, so it is asked for again when somebody came, went or became busy while it was on its way. */
export async function getMembers(serverId: string): Promise<MemberInfo[]> {
  return loadFresh(membersKey(serverId), () => invoke<MemberInfo[]>("get_members", { serverId }));
}

export async function addReaction(serverId: string, messageId: number, emoji: string, fileId?: number): Promise<void> {
  return invoke<void>("add_reaction", { serverId, messageId, emoji, fileId: fileId ?? null });
}

export async function removeReaction(serverId: string, messageId: number, emoji: string, fileId?: number): Promise<void> {
  return invoke<void>("remove_reaction", { serverId, messageId, emoji, fileId: fileId ?? null });
}

export async function createThread(serverId: string, messageId: number, name?: string): Promise<void> {
  return invoke<void>("create_thread", { serverId, messageId, name: name ?? null });
}

/** `since` and `until` are seconds: from the first on, and before the second. */
export interface SearchFilter { author: string | null; since: number | null; until: number | null; files: boolean }

export async function searchMessages(serverId: string, query: string, channelId?: number, limit?: number, filter?: SearchFilter | null): Promise<MessageInfo[]> {
  return invoke<MessageInfo[]>("search_messages", { serverId, query, channelId: channelId ?? null, limit: limit ?? null, filter: filter ?? null });
}

export async function createChannel(serverId: string, name: string, channelType: string, categoryId?: number): Promise<void> {
  return invoke<void>("create_channel", { serverId, name, channelType, categoryId: categoryId ?? null });
}

export async function createE2eeChannel(serverId: string, logServerId: string, name: string): Promise<{ channel_id: number; class: string; event_hash: string }> {
  return invoke("create_e2ee_channel", { serverId, logServerId, name });
}

export async function addMembersToE2eeChannel(serverId: string, logServerId: string, channelId: number): Promise<{ added: Array<{ identity: string; device: string; epoch: number }>; skipped: Array<{ identity: string; device: string | null; reason: string }>; catch_up_needed: boolean }> {
  return invoke("add_members_to_e2ee_channel", { serverId, logServerId, channelId });
}

/** Add whoever is addable; if another commit won the epoch (the add was refused and
 *  nothing changed), apply the winner and try once more. Never loops. */
export async function addMembersWithCatchUp(serverId: string, logServerId: string, channelId: number) {
  const first = await addMembersToE2eeChannel(serverId, logServerId, channelId);
  if (!first.catch_up_needed) return first;
  await processMlsControlEvents(serverId, logServerId, channelId);
  return addMembersToE2eeChannel(serverId, logServerId, channelId);
}

export async function publishOwnKeyPackage(serverId: string, logServerId: string, channelId: number): Promise<{ channel_id: number; event_hash: string; skipped: boolean }> {
  return invoke("publish_own_key_package", { serverId, logServerId, channelId });
}

/** One `(identity, device)` whose read access to a channel changed. Derived from
 *  the group's ACTUAL leaf view, never from a commit's declared adds. */
export interface LeafChange {
  identity: string;
  device: string;
}

export async function processMlsControlEvents(serverId: string, logServerId: string, channelId: number): Promise<{ channel_id: number; outcome: string; reason: string | null; processed: number; epoch: number; generation: number; confirmed: boolean; cursor: number; leaves_gained: LeafChange[]; leaves_lost: LeafChange[] }> {
  return invoke("process_mls_control_events", { serverId, logServerId, channelId });
}

/** One sealed, uploaded attachment, exactly as `uploadSealedFile` returned it.
 *  The key, real name and real MIME travel INSIDE the message ciphertext; only
 *  the ciphertext's hash and size are visible to the server. */
export interface SealedAttachmentInput {
  content_hash: string;
  size: number;
  key_hex: string;
  file_name: string;
  mime_type: string;
}

/** Seal + submit one E2EE channel message (T10, attachments sub-6). Returns the
 *  accepted event hash and the epoch the ciphertext was sealed in. `replyTo` is an
 *  event-hash ref; pass null for a top-level post (legacy numeric replies are not
 *  mapped yet). `content` may be empty ONLY when there is an attachment (a voice
 *  message is exactly that case). */
export async function sendSealedMessage(serverId: string, logServerId: string, channelId: number, content: string, replyTo: string | null, attachments?: SealedAttachmentInput[]): Promise<{ event_hash: string; epoch: number }> {
  return invoke("send_sealed_message", { serverId, logServerId, channelId, content, replyTo: replyTo ?? null, attachments: attachments ?? [] });
}

/** The outcome of sealing + uploading one file for an E2EE channel (sub-6 W1).
 *  What reached the server is a uniform `attachment.bin` of
 *  `application/octet-stream`; everything identifying rides back here to be
 *  sealed into the message. */
export interface SealedUploadOutcome {
  file_id: number;
  content_hash: string;
  size: number;
  key_hex: string;
  file_name: string;
  mime_type: string;
}

/** Seal a local file and upload the ciphertext (sub-6 W1). Refuses before any
 *  upload if the file fails the client-side policy (bad name, or bytes that do
 *  not match the extension's type) — the point being that the user can still
 *  pick a different file. */
export async function uploadSealedFile(serverId: string, channelId: number, filePath: string): Promise<SealedUploadOutcome> {
  return invoke<SealedUploadOutcome>("upload_sealed_file", { serverId, channelId, filePath });
}

/** The picture behind a link, fetched by this computer and locked: for a private conversation, whose links the server must not see. */
export async function uploadSealedUrl(serverId: string, channelId: number, url: string): Promise<SealedUploadOutcome> {
  return invoke<SealedUploadOutcome>("upload_sealed_url", { serverId, channelId, url });
}

/** A file on its way from one conversation to another (`key_hex`: locked again, for a locked channel). */
export interface ForwardedFile { file_id: number; content_hash: string; size: number; key_hex: string | null; file_name: string; mime_type: string }
/** Takes an attachment (`key`: of a locked channel) and uploads it for another conversation, on any connected server. Nothing is saved on this computer. */
export async function forwardFile(fromServer: string, fileId: number, key: { keyHex: string; fileName: string; mimeType: string } | null, toServer: string, toChannel: number, seal: boolean): Promise<ForwardedFile> {
  return invoke<ForwardedFile>("forward_file", { fromServer, fileId, key, toServer, toChannel, seal });
}

/** The result of opening a sealed attachment: tag-discriminated so a refusal
 *  cannot be mistaken for a file. */
export type SealedDownloadResult =
  | { kind: "opened"; data_url: string | null; file_name: string; mime_type: string; saved_path: string | null }
  | { kind: "refused"; reason: string };

/** Fetch, open and policy-check one sealed attachment (sub-6 W3). `claimedName`
 *  and `claimedMime` come from inside the message ciphertext and are untrusted:
 *  the backend sanitizes the name and sniffs the bytes BEFORE anything is written
 *  or rendered, and returns `refused` rather than a file when either fails. */
export async function downloadSealedFile(serverId: string, fileId: number, keyHex: string, claimedName: string, claimedMime: string): Promise<SealedDownloadResult> {
  const r = await invoke<SealedDownloadResult>("download_sealed_file", { serverId, fileId, keyHex, claimedName, claimedMime });
  return r.kind === "opened" ? toDownloads(r) : r;
}

/** The wire shape of `decrypt_sealed_message`: a tag-discriminated result.
 *  `decrypted` carries the opened `MessageEnvelope`; `undecryptable` is the
 *  fail-closed marker (the ratchet is consumed on open — never retry);
 *  `not_ready` means this device has no group for the channel YET (nothing was
 *  opened): do not cache it, try again once the channel's state advances. */
export type SealedDecryptResult =
  | { kind: "decrypted"; envelope: { content: string; attachment_keys: number[][]; filenames: string[]; mimes: string[] } }
  | { kind: "undecryptable"; reason: string }
  | { kind: "not_ready"; reason: string };

/** Open ONE sealed ciphertext (T10). The frontend must call this exactly once
 *  per sealed message and cache the result — a second open is impossible (the
 *  ratchet is consumed) and destructive. See `useSealedDecrypt.ts`. */
export async function decryptSealedMessage(serverId: string, logServerId: string, channelId: number, ciphertext: number[]): Promise<SealedDecryptResult> {
  return invoke<SealedDecryptResult>("decrypt_sealed_message", { serverId, logServerId, channelId, ciphertext });
}

/** One device that can read an encrypted channel, from the group's ACTUAL leaf
 *  view — the claimed roster is not the same thing. */
export interface ChannelLeaf {
  identity: string;
  device: string;
  is_own: boolean;
}

/** Which devices can read this encrypted channel. Returns [] for a locked
 *  identity or a channel with no local group, so callers can decorate a member
 *  list without risking the whole sidebar. */
export async function e2eeChannelLeaves(logServerId: string, channelId: number): Promise<ChannelLeaf[]> {
  return invoke<ChannelLeaf[]>("e2ee_channel_leaves", { logServerId, channelId });
}

/** Manually refresh an encrypted channel's keys. The automatic paths (a send
 *  that hits the freshness ceiling, and the proactive cadence) normally handle
 *  this; the manual one exists for a channel already sealed. */
export async function rekeyE2eeChannel(serverId: string, logServerId: string, channelId: number): Promise<{ event_hash: string; epoch: number }> {
  return invoke("rekey_e2ee_channel", { serverId, logServerId, channelId });
}

/** Retire THIS device. Irreversible and server-wide: revocation is permanent in
 *  the log, so this device can never hold a leaf again anywhere on this server.
 *  Confirm before calling. */
export async function revokeOwnDevice(serverId: string, logServerId: string): Promise<string> {
  return invoke<string>("revoke_own_device", { serverId, logServerId });
}

/** Revoke another member's device (owner action). The server enforces the
 *  permission; the UI gate is a courtesy, not the boundary. */
export async function revokeMemberDevice(serverId: string, logServerId: string, device: string): Promise<string> {
  return invoke<string>("revoke_member_device", { serverId, logServerId, device });
}

/** Rebuild an encrypted channel's group at the next generation — the owner's
 *  recovery hammer. Everyone must rejoin, and it is irreversible. */
export async function resetE2eeChannel(serverId: string, logServerId: string, channelId: number): Promise<{ event_hash: string; new_generation: number; welcomed: number }> {
  return invoke("reset_e2ee_channel", { serverId, logServerId, channelId });
}

/** One row of locally stored (sealed-at-rest) E2EE history. `author` is raw
 *  public-key bytes — the same bytes as a message row's `author.bytes`. */
export interface HistoryRow {
  channel_id: number;
  message_id: number;
  event_hash: string;
  timestamp: number;
  author: number[];
  content: string;
  reply_to: string | null;
  /** Sealed attachment refs (sub-6): the per-file key plus the sender's claimed
   *  name and type. Stored because a sealed message opens only once — a key lost
   *  at restart is a file nobody can open again. Claims stay untrusted; the
   *  sanitizing happens in `downloadSealedFile`. */
  attachments: { key_hex: string; file_name: string; mime_type: string }[];
}

/** One in-channel transparency notice: a device gained or lost the ability to
 *  read this channel. `id` is deterministic, so recording the same change twice
 *  replaces rather than duplicates. */
export interface NoticeRow {
  channel_id: number;
  id: string;
  timestamp: number;
  kind: "gained" | "lost";
  identity: string;
  device: string;
}

export async function historyPutNotice(notice: NoticeRow): Promise<void> {
  return invoke<void>("history_put_notice", { notice });
}

export async function historyNotices(channelId: number, limit: number): Promise<NoticeRow[]> {
  return invoke<NoticeRow[]>("history_notices", { channelId, limit });
}

/** Persist ONE decrypted message. Called exactly once per successful decrypt —
 *  a failed decrypt writes nothing, because a failure must never be cached as
 *  history. */
export async function historyPut(row: HistoryRow): Promise<void> {
  return invoke<void>("history_put", { row });
}

/** A page of locally stored history for one channel, newest-first. Rows here are
 *  rendered INSTEAD of re-opening the ciphertext: a second open is impossible
 *  and would burn the ratchet key for nothing. */
export async function historyPage(channelId: number, beforeId: number | null, limit: number): Promise<HistoryRow[]> {
  return invoke<HistoryRow[]>("history_page", { channelId, beforeId, limit });
}

/** Search stored history in one channel. E2EE rows never enter the server's FTS
 *  index, so this is the only way to search them. */
export async function historySearch(channelId: number, query: string, limit: number): Promise<HistoryRow[]> {
  return invoke<HistoryRow[]>("history_search", { channelId, query, limit });
}

/** Fold a delete into the local archive (the compliant-client purge rule). */
export async function historyPurgeMessage(channelId: number, messageId: number): Promise<number> {
  return invoke<number>("history_purge_message", { channelId, messageId });
}

export async function historyPurgeBefore(channelId: number, beforeTs: number): Promise<number> {
  return invoke<number>("history_purge_before", { channelId, beforeTs });
}

export async function historyPurgeAuthor(author: number[]): Promise<number> {
  return invoke<number>("history_purge_author", { author });
}

export async function createCategory(serverId: string, name: string): Promise<void> {
  return invoke<void>("create_category", { serverId, name });
}

/** A channel somebody deleted; it can come back until `erase_at` (Unix seconds). */
export interface DeletedChannel { id: number; name: string; channel_type: string; deleted_at: number; erase_at: number }
export const getDeletedChannels = (serverId: string) => invoke<DeletedChannel[]>("get_deleted_channels", { serverId });
export const settleDeletedChannel = (serverId: string, channelId: number, erase: boolean) => invoke<void>("settle_deleted_channel", { serverId, channelId, erase });
/** The first server version with the parts of managing channels and messages. */
export const KNOWS_FINER_POWERS = 20;
/** The first server version that keeps deleted channels for a while. */
export const KEEPS_DELETED_CHANNELS = 20;
export async function deleteChannel(serverId: string, channelId: number): Promise<void> {
  return invoke<void>("delete_channel", { serverId, channelId });
}

export async function deleteCategory(serverId: string, categoryId: number): Promise<void> {
  return invoke<void>("delete_category", { serverId, categoryId });
}

export async function updateChannel(serverId: string, channelId: number, opts: {
  name?: string;
  topic?: string;
  nsfw?: boolean;
  slowModeSecs?: number;
  categoryId?: number | null;
  position?: number;
}): Promise<void> {
  const setCategory = opts.categoryId !== undefined;
  return invoke<void>("update_channel", {
    serverId,
    channelId,
    name: opts.name ?? null,
    topic: opts.topic ?? null,
    nsfw: opts.nsfw ?? null,
    slowModeSecs: opts.slowModeSecs ?? null,
    categoryId: opts.categoryId ?? null,
    setCategory,
    position: opts.position ?? null,
  });
}

export async function updateCategory(serverId: string, categoryId: number, opts: { name?: string; position?: number }): Promise<void> {
  return invoke<void>("update_category", { serverId, categoryId, ...opts });
}

/** Out of sight without deleting it, or back again. Its author may, and moderators. Not in encrypted channels. */
export const setMessageHidden = (serverId: string, messageId: number, hidden: boolean) => invoke<void>("set_message_hidden", { serverId, messageId, hidden });
export interface HiddenMessage { message: MessageInfo; hidden_by: { bytes: number[] }; hidden_at: number }
export const listHiddenMessages = (serverId: string) => invoke<HiddenMessage[]>("list_hidden_messages", { serverId });

/** Words (whole, any case; `word*` = starts with), links and invitations the server does not take in channels it can read. */
export interface WordFilter { words: string[]; links: boolean; invites: boolean }
export const getWordFilter = (serverId: string) => invoke<WordFilter>("get_word_filter", { serverId });
export const setWordFilter = (serverId: string, filter: WordFilter) => invoke<WordFilter>("set_word_filter", { serverId, filter });

/** What the server does by itself (docs/modules/helpers.md). In the texts `{name}`, `{server}` and `{count}` are filled in. */
export interface Welcome { channel: number | null; text: string; private_text: string; goodbye: string; roles: number[] }
/** Asked of people who come with an invite that needs approval. */
export interface JoinQuestions { text: string; questions: string[] }
export interface Helpers { welcome: Welcome; questions: JoinQuestions; /** Not from an older server. */ message_log?: { days: number; since: number }; crowd?: Crowd; misuse?: Misuse; counting?: Counting; /** Null from an older server. */ games?: boolean | null; check?: NewcomerCheck | null; levels?: LevelSettings }
/** Levels for writing. `roles`: from this level on, this role. `quiet`: channels that do not count. */
export interface LevelSettings { on: boolean; channel: number | null; text: string; roles: [number, number][]; quiet: number[] }
export interface LevelRow { who: { bytes: number[] }; points: number; level: number; place: number; /** Points for the next level. */ next: number }
/** `about`: the one who was asked about, or oneself. `hidden`: I do not want to be counted. */
export interface Levels { on: boolean; top: LevelRow[]; about: LevelRow | null; hidden: boolean }
export const getLevels = (serverId: string, about: string | null) => invoke<Levels>("get_levels", { serverId, about });
/** `days`: oldest first, the last one is today. `channels`: the ten busiest, with their messages. */
export interface Statistics { days: { messages: number; people: number; joined: number }[]; hours: number[]; channels: [number, number][]; messages: number; messages_before: number; people: number; members: number }
/** A day begins at midnight of this PC. */
export const getStatistics = (serverId: string, days: number) => invoke<Statistics>("get_statistics", { serverId, days, ahead: -new Date().getTimezoneOffset() });
export const hideMyLevel = (serverId: string, hidden: boolean) => invoke<void>("hide_my_level", { serverId, hidden });
/** A channel where people count together: `next` comes next, `best` is how far they ever got. */
export interface Counting { channel: number | null; start_again: boolean; next: number; best: number }
/** When too many people join at once, nobody new comes in for a while. `most` 0: never. Times are Unix seconds. */
export interface Crowd { most: number; minutes: number; close_minutes: number; closed_until: number; counted_from: number }
/** A timeout by itself after `most` stopped messages within `minutes`; 0: never. */
export interface Misuse { most: number; minutes: number; timeout_minutes: number }
/** One helper at a time. */
export type HelperChange = { Check: NewcomerCheck } | { Games: { on: boolean } } | { Welcome: Welcome } | { Questions: JoinQuestions } | { MessageLog: { days: number } } | { Crowd: { most: number; minutes: number; close_minutes: number } } | { Door: { closed_minutes: number } } | { Misuse: Misuse } | { Counting: { channel: number | null; start_again: boolean } } | { Levels: LevelSettings } | "LevelsStartOver";
export const getHelpers = (serverId: string) => invoke<Helpers>("get_helpers", { serverId });
/** For somebody who waits to be let in. `answered` is empty until they have sent their answers. */
/** What somebody new has to do before writing. `since`: whoever came before is not asked; the server sets it. */
export interface NewcomerCheck { text: string; question: string; answers: string[]; since: number }
export interface CheckInfo { needed: boolean; text: string; question: string }
export const getCheck = (serverId: string) => invoke<CheckInfo>("get_check", { serverId });
export const passCheck = (serverId: string, answer: string) => invoke<CheckInfo>("pass_check", { serverId, answer });
export const getJoinQuestions = (serverId: string) => invoke<JoinQuestions & { answered: string[] }>("get_join_questions", { serverId });
export const answerJoinQuestions = (serverId: string, answers: string[]) => invoke<void>("answer_join_questions", { serverId, answers });
/** For who decides about them. */
export interface JoinAnswer { public_key: { bytes: number[] }; answers: [string, string][]; at: number }
export const getJoinAnswers = (serverId: string) => invoke<JoinAnswer[]>("get_join_answers", { serverId });
export const setHelper = (serverId: string, change: HelperChange) => invoke<Helpers>("set_helper", { serverId, change });

/** A message of the server with buttons. `mine`: the buttons that are on for us. */
export interface CardAnswer { card: CardInfo; mine: number[]; said: string | null; go_to: number | null }
export interface RoleMenu { title: string; text: string; roles: number[]; one_only: boolean }
export const getCard = (serverId: string, cardId: number) => invoke<CardAnswer>("get_card", { serverId, cardId });
export const pressCard = (serverId: string, cardId: number, button: number, answers: string[] = []) => invoke<CardAnswer>("press_card", { serverId, cardId, button, answers });
export type NewCard = { Roles: RoleMenu } | { Suggestions: { title: string; text: string; to: number | null } } | { Tickets: { title: string; text: string; roles: number[] } };
/** Posts a card that members press buttons on, or (`cardId`) changes one: only a menu of roles can be changed. */
export const postCard = (serverId: string, channelId: number, card: NewCard, cardId: number | null = null) => invoke<CardAnswer>("post_card", { serverId, channelId, card, cardId });
export type Every = "Day" | "Weekday" | "Week" | "TwoWeeks" | "Month";
export type PlanWhat = { Reminder: { text: string } } | { Post: { text: string } } | { Event: { title: string; description: string | null; location: string | null; remind_lead: number | null } };
export interface PlanInfo { id: number; by: { bytes: number[] }; channel_id: number; what: PlanWhat; every: Every; next: number; last: number; event_id: number | null }
/** Something the server does at each of `times` (`lib/repeat.ts`). These three answer with what repeats now. */
export const makePlan = (serverId: string, channelId: number, what: PlanWhat, every: Every, times: number[]) => invoke<PlanInfo[]>("make_plan", { serverId, channelId, what, every, times });
export const listPlans = (serverId: string) => invoke<PlanInfo[]>("list_plans", { serverId });
export const stopPlan = (serverId: string, id: number) => invoke<PlanInfo[]>("stop_plan", { serverId, id });
export type FollowService = "YouTube" | "Twitch";
export interface FollowInfo { id: number; service: FollowService; account: string; name: string; channel_id: number; text: string; shorts: boolean; looked_at: number | null; trouble: string | null }
export interface Follows { follows: FollowInfo[]; twitch_ready: boolean }
/** Alerts for new videos and live streams. Each of these answers with how it is now. */
/** What a setup added to a server, or would add (`server.rs` `AddedSetup`). */
export interface AddedSetup { roles: string[]; powerful: string[]; categories: string[]; channels: string[]; kept: number; everybody: boolean; filter: boolean; encrypted: number }
export const getSetup = (serverId: string) => invoke<string>("get_setup", { serverId });
export const saveSetup = (serverId: string) => invoke<boolean>("save_setup", { serverId });
export const addSetup = (serverId: string, setup: string, everybody: boolean, look: boolean) => invoke<AddedSetup>("add_setup", { serverId, setup, everybody, look });

export const listForums = (serverId: string) => invoke<number[]>("list_forums", { serverId });
export const createForum = (serverId: string, name: string, categoryId?: number) => invoke<void>("create_forum", { serverId, name, categoryId: categoryId ?? null });
export const setForum = (serverId: string, channelId: number, on: boolean) => invoke<void>("set_forum", { serverId, channelId, on });
export const listPosts = (serverId: string, channelId: number, newest: boolean, skip: number, limit: number, label: number | null = null) => invoke<PostInfo[]>("list_posts", { serverId, channelId, newest, skip, limit, label });
export const getForum = (serverId: string, channelId: number) => invoke<ForumInfo>("get_forum", { serverId, channelId });
export const changeForum = (serverId: string, channelId: number, forum: ForumInfo) => invoke<ForumInfo>("change_forum", { serverId, channelId, forum });
export const getPost = (serverId: string, threadId: number) => invoke<PostInfo | null>("get_post", { serverId, threadId });
export const labelPost = (serverId: string, messageId: number, labels: number[]) => invoke<void>("label_post", { serverId, messageId, labels });
export const followPost = (serverId: string, threadId: number, on: boolean) => invoke<void>("follow_post", { serverId, threadId, on });
/** The first server version with labels on posts, and with following one. */
export const KNOWS_POST_LABELS = 20;
export const setPostClosed = (serverId: string, threadId: number, closed: boolean) => invoke<void>("set_post_closed", { serverId, threadId, closed });

/** What sets a rule off, or one thing it does (`server.rs` `RulePart` says which kinds there are and what each needs). */
export interface RulePart { kind: string; channels: number[]; role: number | null; words: string[]; text: string; minutes: number }
export interface Rule { name: string; when: RulePart; steps: RulePart[] }
export interface RuleInfo { id: number; rule: Rule; by: { bytes: number[] } | null; on: boolean; trouble: string | null }
/** The rules of a server. Each of these answers with how they are now. */
export const listRules = (serverId: string) => invoke<RuleInfo[]>("list_rules", { serverId });
export const saveRule = (serverId: string, id: number | null, rule: Rule) => invoke<RuleInfo[]>("save_rule", { serverId, id, rule });
export const switchRule = (serverId: string, id: number, on: boolean) => invoke<RuleInfo[]>("switch_rule", { serverId, id, on });
export const removeRule = (serverId: string, id: number) => invoke<RuleInfo[]>("remove_rule", { serverId, id });

export const listFollows = (serverId: string) => invoke<Follows>("list_follows", { serverId });
export const addFollow = (serverId: string, follow: { service: FollowService; account: string; channel_id: number; text: string; shorts: boolean }) => invoke<Follows>("add_follow", { serverId, follow });
export const removeFollow = (serverId: string, id: number) => invoke<Follows>("remove_follow", { serverId, id });
/** Two empty ones take the key away. */
export const setTwitchKey = (serverId: string, clientId: string, secret: string) => invoke<Follows>("set_twitch_key", { serverId, clientId, secret });
export interface LoggedMessage { id: number; message_id: number; channel_id: number; author: { bytes: number[] }; by: { bytes: number[] }; deleted: boolean; text: string; files: number; written: number; at: number }
/** Edited and deleted messages, newest first, for moderators. `before`: the id of the last one we have. */
export const getMessageLog = (serverId: string, before: number | null = null) => invoke<{ days: number; entries: LoggedMessage[] }>("get_message_log", { serverId, before });
/** For how many days this server keeps edited and deleted messages; 0 when it does not. */
export const getKeptDays = (serverId: string) => invoke<number>("get_kept_days", { serverId });
export interface TicketInfo { channel_id: number; number: number; by: { bytes: number[] }; closed_at: number | null }
/** The tickets we are in: group chats with those who help. */
export const listTickets = (serverId: string) => invoke<TicketInfo[]>("list_tickets", { serverId });
export const setTicket = (serverId: string, channelId: number, open: boolean) => invoke<void>("set_ticket", { serverId, channelId, open });

export interface ChannelOverride { role_id: number; allow: number; deny: number }
export async function getChannelOverrides(serverId: string, channelId: number): Promise<ChannelOverride[]> {
  return invoke<ChannelOverride[]>("get_channel_overrides", { serverId, channelId });
}

export async function setChannelOverride(serverId: string, channelId: number, roleId: number, allow: number, deny: number): Promise<void> {
  return invoke<void>("set_channel_override", { serverId, channelId, roleId, allow, deny });
}

export async function openDm(serverId: string, targetKey: string): Promise<{ channel: ChannelInfo; participant: MemberInfo }> {
  return invoke("open_dm", { serverId, targetKey });
}

/** The private conversations of a server: direct messages and group chats, the last written in first. */
export async function listDms(serverId: string): Promise<DmEntry[]> {
  const [dms, groups] = await Promise.all([invoke<DmEntry[]>("list_dms", { serverId }), invoke<DmEntry[]>("list_groups", { serverId })]);
  const last = (d: DmEntry) => d.last_message?.timestamp ?? 0;
  return groups.length ? [...dms, ...groups].sort((a, b) => last(b) - last(a)) : dms;
}

export const createGroup = (serverId: string, name: string, members: string[]): Promise<DmEntry> => invoke<DmEntry>("create_group", { serverId, name, members });
export const changeGroup = (serverId: string, channelId: number, change: { name: string } | { add: string } | { remove: string }): Promise<void> => invoke<void>("change_group", { serverId, channelId, change });
export const groupEncrypt = (channelId: number, members: string[], plaintext: string): Promise<string> => invoke<string>("group_encrypt", { channelId, members, plaintext });
export const groupDecrypt = (channelId: number, author: string, sealed: string): Promise<string> => invoke<string>("group_decrypt", { channelId, author, sealed });

export async function blockUser(serverId: string, targetKey: string): Promise<void> {
  await invoke("block_user", { serverId, targetKey });
  window.dispatchEvent(new CustomEvent("farder:blocks", { detail: serverId })); // the buddy list shows them
}

/** One entry of your own block list on a server. `display_name` is null when the
 *  blocked member has since left — a blocked key must stay listable (and
 *  unblockable) after they are gone. */
export interface BlockedUserInfo {
  public_key: string;
  display_name: string | null;
  blocked_at: number;
}

/** Who YOU have blocked on this server, newest first. Never who blocked you:
 *  a block the blocked party could enumerate would be a notification, not a
 *  block. */
export async function listBlocked(serverId: string): Promise<BlockedUserInfo[]> {
  return invoke<BlockedUserInfo[]>("list_blocked", { serverId });
}

export async function unblockUser(serverId: string, targetKey: string): Promise<void> {
  await invoke("unblock_user", { serverId, targetKey });
  window.dispatchEvent(new CustomEvent("farder:blocks", { detail: serverId })); // the buddy list shows them
}

export interface InviteResult {
  code: string;
  link: string;
  deep_link: string;
}

export async function createInvite(serverId: string, logServerId: string | null, maxUses?: number, requiresApproval?: boolean): Promise<InviteResult> {
  return invoke<InviteResult>("create_invite", { serverId, logServerId, maxUses: maxUses ?? null, requiresApproval: requiresApproval ?? false });
}

// ---------------------------------------------------------------------------
// Temporary sessions (docs/modules/sessions.md)
// ---------------------------------------------------------------------------

export type SessionEndMode = "Empty" | "Manual" | "Timed";

/** A temporary session: its voice channel and how it ends. `creator` is a public key as the server sends it. */
export interface SessionInfo {
  id: number;
  name: string;
  creator: { bytes: number[] };
  channel_id: number;
  end_mode: SessionEndMode;
  ends_at: number | null;
  allow_sharing: boolean;
  max_uses: number | null;
  created_at: number;
  /** The invite code, when the server gave it to this person (creator/owner; everyone when sharing is on). */
  invite_code?: string | null;
  /** The link built from `invite_code` (from `list_sessions`). */
  link?: string | null;
}

export interface SessionCreatedResult {
  session: SessionInfo;
  code: string;
  link: string;
  deep_link: string;
}

/** The name this server already has on the web gateway (it is on the default relay), or null: then its host must give it one. */
export async function getAutoWebName(serverId: string): Promise<string | null> {
  return invoke<string | null>("get_auto_web_name", { serverId });
}
/** Start a session. `endMode`: "empty" (when everyone has left voice), "manual" (when I end it), "timed". */
export async function createSession(
  serverId: string, logServerId: string | null, name: string, endMode: "empty" | "manual" | "timed",
  durationSecs: number | null, allowSharing: boolean, maxUses: number | null,
): Promise<SessionCreatedResult> {
  return invoke<SessionCreatedResult>("create_session", { serverId, logServerId, name, endMode, durationSecs, allowSharing, maxUses });
}

export async function listSessions(serverId: string): Promise<SessionInfo[]> {
  return invoke<SessionInfo[]>("list_sessions", { serverId });
}

/** Add 10 minutes to a timed session (anyone in it, its creator, or the owner). */
export async function extendSession(serverId: string, sessionId: number): Promise<void> {
  return invoke<void>("extend_session", { serverId, sessionId });
}

export async function endSession(serverId: string, sessionId: number): Promise<void> {
  return invoke<void>("end_session", { serverId, sessionId });
}

export async function keepSessionMember(serverId: string, memberKey: string): Promise<void> {
  return invoke<void>("keep_session_member", { serverId, memberKey });
}

/** Whether guest links (browser joins, no install) are turned on for this server. */
export async function getGuestLinks(serverId: string): Promise<boolean> {
  return invoke<boolean>("get_guest_links", { serverId });
}

/** Owner only: turn guest links on or off (off by default). */
export async function setGuestLinks(serverId: string, enabled: boolean): Promise<boolean> {
  return invoke<boolean>("set_guest_links", { serverId, enabled });
}

export interface GuestInviteResult {
  code: string;
  /** https://<site>/<web name>/t#<code> */
  link: string;
}

/** A temporary guest link. `routeName` is the name the host gave the gateway (`--route name=...`). */
export async function createGuestInvite(serverId: string, logServerId: string | null, routeName: string, expiresInSecs?: number, maxUses?: number): Promise<GuestInviteResult> {
  return invoke<GuestInviteResult>("create_guest_invite", { serverId, logServerId, routeName, expiresInSecs: expiresInSecs ?? null, maxUses: maxUses ?? null });
}

export async function fetchUrl(serverId: string, url: string, channelId: number): Promise<number> {
  return invoke<number>("fetch_url", { serverId, url, channelId });
}

export async function uploadFile(serverId: string, channelId: number, filePath: string): Promise<UploadOutcome> {
  return invoke<UploadOutcome>("upload_file", { serverId, channelId, filePath });
}

export interface DownloadResult {
  data_url: string | null;
  file_name: string;
  mime_type: string;
  saved_path: string | null;
}

export async function downloadFile(serverId: string, fileId: number): Promise<DownloadResult> {
  return toDownloads(await invoke<DownloadResult>("download_file", { serverId, fileId }));
}

/** The same for an attachment as the message has it: one of a private conversation is unlocked and checked here. */
export async function openAttachment(serverId: string, a: { file_id: number; key?: { keyHex: string; fileName: string; mimeType: string } }): Promise<DownloadResult> {
  if (!a.key) return downloadFile(serverId, a.file_id);
  const r = await downloadSealedFile(serverId, a.file_id, a.key.keyHex, a.key.fileName, a.key.mimeType);
  if (r.kind === "refused") throw new Error(r.reason);
  return r;
}

export interface FavoriteEntry {
  id: string;
  file_name: string;
  mime_type: string;
  data_url: string;
  source_server: string;
  original_url: string | null;
  favorited_at: number;
}

export async function addFavorite(serverId: string, fileId: number, originalUrl?: string): Promise<FavoriteEntry> {
  return invoke<FavoriteEntry>("add_favorite", { serverId, fileId, originalUrl: originalUrl ?? null });
}

export async function sendTyping(serverId: string, channelId: number): Promise<void> {
  return invoke<void>("send_typing", { serverId, channelId });
}

export async function editMessage(serverId: string, messageId: number, newContent: string): Promise<void> {
  return invoke<void>("edit_message", { serverId, messageId, newContent });
}

/** Pin a message. MANAGE_MESSAGES, enforced server-side — the UI hides the
 *  action without it, but the refusal is the server's. */
export async function pinMessage(serverId: string, messageId: number): Promise<void> {
  return invoke("pin_message", { serverId, messageId });
}

/** Unpin a message. Same gate. */
export async function unpinMessage(serverId: string, messageId: number): Promise<void> {
  return invoke("unpin_message", { serverId, messageId });
}

export async function deleteMessage(serverId: string, messageId: number): Promise<void> {
  return invoke<void>("delete_message", { serverId, messageId });
}

/** Delete a LOG-SOURCED message by writing a tombstone EVENT.
 *
 *  Required on a mesh server: the legacy `deleteMessage` above removes only the
 *  derived row, so the next server start re-derives the message from its still
 *  stored event and it comes back. Use this whenever the message has an
 *  `event_hash`; fall back to `deleteMessage` when it does not. */
export async function submitMessageDeleted(serverId: string, logServerId: string, channelId: number, target: string, ownMessage: boolean): Promise<{ event_hash: string; timestamp: number }> {
  return invoke("submit_message_deleted", { serverId, logServerId, channelId, target, ownMessage });
}

/** Delete a message the right way for whichever kind of server it lives on:
 *  a tombstone event when the message came from the log, the legacy request
 *  otherwise. Callers should prefer this over either one directly. */
export async function deleteMessageAnywhere(opts: {
  serverId: string;
  logServerId: string | null;
  channelId: number;
  messageId: number;
  eventHash: string | null;
  ownMessage: boolean;
}): Promise<void> {
  if (opts.logServerId && opts.eventHash) {
    await submitMessageDeleted(opts.serverId, opts.logServerId, opts.channelId, opts.eventHash, opts.ownMessage);
    return;
  }
  await deleteMessage(opts.serverId, opts.messageId);
}

export async function assignRole(serverId: string, memberKey: string, roleId: number): Promise<void> {
  return invoke<void>("assign_role", { serverId, memberKey, roleId });
}

export async function createRole(serverId: string, name: string, permissions: number, color?: string): Promise<void> {
  return invoke("create_role", { serverId, name, permissions, color: color ?? null });
}

/** A second role like this one, with what is set for it in single channels. */
export async function copyRole(serverId: string, roleId: number): Promise<void> {
  return invoke("copy_role", { serverId, roleId });
}

export async function deleteRole(serverId: string, roleId: number): Promise<void> {
  return invoke("delete_role", { serverId, roleId });
}

export async function addBot(serverId: string, coinId: string, label: string): Promise<void> {
  return invoke("add_bot", { serverId, coinId, label });
}

export async function addCustomBot(serverId: string, name: string, sourceUrl: string, valuePath: string, unit: string | null): Promise<void> {
  return invoke("add_custom_bot", { serverId, name, sourceUrl, valuePath, unit: unit ?? null });
}

export async function removeBot(serverId: string, botPublicKey: string): Promise<void> {
  return invoke("remove_bot", { serverId, botPublicKey });
}

export async function getBotPollInterval(serverId: string): Promise<number> {
  return invoke("get_bot_poll_interval", { serverId });
}
export async function setBotPollInterval(serverId: string, secs: number): Promise<void> {
  return invoke("set_bot_poll_interval", { serverId, secs });
}

export async function addBotAlert(serverId: string, botPublicKey: string, metric: string, comparator: string, threshold: number): Promise<void> {
  return invoke("add_bot_alert", { serverId, botPublicKey, metric, comparator, threshold });
}

export async function removeBotAlert(serverId: string, alertId: number): Promise<void> {
  return invoke("remove_bot_alert", { serverId, alertId });
}

export async function listBotAlerts(serverId: string, botPublicKey: string): Promise<BotAlertInfo[]> {
  return invoke<BotAlertInfo[]>("list_bot_alerts", { serverId, botPublicKey });
}

export async function subscribeBot(serverId: string, botPublicKey: string): Promise<void> {
  return invoke("subscribe_bot", { serverId, botPublicKey });
}

export async function unsubscribeBot(serverId: string, botPublicKey: string): Promise<void> {
  return invoke("unsubscribe_bot", { serverId, botPublicKey });
}

export async function listMySubscriptions(serverId: string): Promise<string[]> {
  return invoke<string[]>("list_my_subscriptions", { serverId });
}

export async function updateRole(serverId: string, roleId: number, patch: { name?: string; permissions?: number; color?: string; position?: number; hoist?: boolean }): Promise<void> {
  return invoke<void>("update_role", { serverId, roleId, name: patch.name ?? null, permissions: patch.permissions ?? null, color: patch.color ?? null, position: patch.position ?? null, hoist: patch.hoist ?? null });
}

export async function removeRole(serverId: string, memberKey: string, roleId: number): Promise<void> {
  return invoke<void>("remove_role", { serverId, memberKey, roleId });
}

export async function requestDeletion(serverId: string): Promise<void> {
  return invoke<void>("request_deletion", { serverId });
}

export async function cancelDeletion(serverId: string): Promise<void> {
  return invoke<void>("cancel_deletion", { serverId });
}

/** Whether this identity has a pending "delete my data" request on a server.
 *  `expires_at` is when the server will actually execute it — until then the
 *  request can be cancelled. Unix seconds. */
export interface DeletionStatus {
  pending: boolean;
  requested_at: number | null;
  expires_at: number | null;
}

export async function getDeletionStatus(serverId: string): Promise<DeletionStatus> {
  return invoke<DeletionStatus>("get_deletion_status", { serverId });
}

export async function saveTempAudio(data: string): Promise<string> {
  return invoke<string>("save_temp_audio", { data });
}

/** Starts a recording and returns its session id (pass it to stopRecording). */
export async function startRecording(): Promise<number> {
  return invoke<number>("start_recording");
}

/**
 * Stops a recording and returns the WAV path. With a session id, only that
 * recording is stopped (a stale id is rejected without touching a newer
 * recording). Without one, stops whatever is recording (wedge recovery).
 */
export async function stopRecording(session?: number, asHeard = false): Promise<string> {
  return invoke<string>("stop_recording", { session: session ?? null, asHeard });
}

export async function playAudioFile(path: string): Promise<void> {
  return invoke<void>("play_audio_file", { path });
}

export async function showNotification(
  title: string, body: string, mediaUrl?: string | null, reply?: { server_id: string; channel_id: number } | null,
): Promise<void> {
  if (PHONE) return noteOnPhone(title, body, reply ?? null, amBusy());
  return invoke<void>("show_notification", { title, body, mediaUrl: mediaUrl ?? null, reply: reply ?? null });
}

/**
 * The skinned notification window reports how many cards it is showing and how
 * tall they are (logical px) so the native window can be sized, positioned and
 * shown (or hidden at 0). Only that window calls this.
 */
export async function notifyLayout(count: number, height: number): Promise<void> {
  return invoke<void>("notify_layout", { count, height });
}

/**
 * The pop-up never takes focus, except while you are typing a reply in it. The
 * pop-up page asks for focus when a reply box opens and gives it up when it
 * closes. Only that window calls this.
 */
export async function notifyFocus(focusable: boolean): Promise<void> {
  return invoke<void>("notify_focus", { focusable });
}

/** A notification card was clicked: bring the main Farder window forward. */
export async function notifyActivate(chat?: { server_id: string; channel_id: number } | null, title?: string): Promise<void> {
  return invoke<void>("notify_activate", { serverId: chat?.server_id ?? null, channelId: chat?.channel_id ?? null, title: title ?? null });
}

/** Size the main window for the full layout, the small single-window layout, or messenger mode's settings ("panel") (changes its minimum size and, if needed, its size). */
export async function setWindowLayout(kind: "full" | "small" | "panel"): Promise<void> {
  return invoke<void>("set_window_layout", { kind });
}

/** Messenger mode on or off: which window is Farder, the buddy list or the main window. */
export async function setMessenger(on: boolean): Promise<void> {
  return invoke<void>("set_messenger", { on });
}

/** The PIN was right. True in messenger mode: the buddy list is open and this window is put away. */
export async function messengerReady(): Promise<boolean> {
  return invoke<boolean>("messenger_ready");
}

/** Show the main window, or (messenger mode only) put it away. */
export async function showMainWindow(show: boolean): Promise<void> {
  return invoke<void>("show_main_window", { show });
}

/** The edge strip's saved settings (see `edge_strip.rs`). */
export interface EdgeStripSettings {
  enabled: boolean;
  dock: "top" | "bottom";
  align: "left" | "center" | "right";
  width: number;
  always_visible: boolean;
}

export async function getEdgeStrip(): Promise<EdgeStripSettings> {
  return invoke<EdgeStripSettings>("get_edge_strip");
}

/** Save the settings; the strip window is created or destroyed to match. Returns what was saved (clamped). */
export async function setEdgeStrip(settings: EdgeStripSettings): Promise<EdgeStripSettings> {
  return invoke<EdgeStripSettings>("set_edge_strip", { settings });
}

/** Strip window only: tell Rust whether there is anything to show so it can place and show or hide the window. */
export async function stripLayout(hasContent: boolean): Promise<void> {
  return invoke<void>("strip_layout", { hasContent });
}

/** Strip window only: take keyboard focus while a reply box is open, give it back after. */
export async function stripFocus(focusable: boolean): Promise<void> {
  return invoke<void>("strip_focus", { focusable });
}

/** Strip window only: bring Farder forward, showing this conversation if one is given. */
export async function stripOpen(serverId: string | null, channelId: number | null): Promise<void> {
  return invoke<void>("strip_open", { serverId, channelId });
}

/** The buddy list's saved settings (see `buddy.rs`). */
export interface BuddySettings {
  open_at_start: boolean;
  messenger: boolean;
}

export async function getBuddySettings(): Promise<BuddySettings> {
  return invoke<BuddySettings>("get_buddy_settings");
}

export async function setBuddySettings(settings: BuddySettings): Promise<BuddySettings> {
  return invoke<BuddySettings>("set_buddy_settings", { settings });
}

/** Open the buddy list window, or bring it forward if it is already open. */
export async function openBuddyList(): Promise<void> {
  return invoke<void>("open_buddy_list");
}

/** Open (or bring forward) the small chat window for one conversation. `title` only names the window. */
export async function chatOpen(serverId: string, channelId: number, title: string): Promise<void> {
  return invoke<void>("chat_open", { serverId, channelId, title });
}

/** A person from a chat service (Discord, ...) in the buddy list: the number of their conversation and a name. */
export interface WebPerson { id: string; name: string; always: boolean; picture: string }
export interface WebChats { service: string; service_name: string; can_read: boolean; can_small: boolean; scrolls: boolean; enabled: boolean; read: boolean; show_all: boolean; recent: number; small: boolean; people: WebPerson[]; unread: number; news: string[]; waiting: ({ id: string; name: string } & { news: boolean })[] }

/** Signal, as a linked device of the person's phone (signal.rs). */
export interface SignalState { enabled: boolean; phase: "off" | "getting" | "starting" | "unlinked" | "linking" | "ready" | "trouble"; percent: number; qr: string[] | null; number: string | null; error: string | null }
export interface SignalChat { id: string; title: string; messages: { id: number; author: string; mine: boolean; time: number; text: string }[]; last: number; read: number; quiet: boolean }
export async function signalState(): Promise<SignalState> { return invoke("signal_state"); }
export async function signalChats(): Promise<SignalChat[]> { return invoke("signal_chats"); }
export async function signalSetEnabled(enabled: boolean): Promise<void> { return invoke("signal_set_enabled", { enabled }); }
export async function signalLink(): Promise<void> { return invoke("signal_link"); }
export async function signalSend(chat: string, message: string): Promise<void> { return invoke("signal_send", { chat, message }); }
export async function signalRead(chat: string, line: number): Promise<void> { return invoke("signal_read", { chat, line }); }
export async function signalUnlink(): Promise<void> { return invoke("signal_unlink"); }

/** The websites of chat services in Farder windows, one entry each (see web_chats/mod.rs). `service` below is the entry's. */
export async function getWebChats(): Promise<WebChats[]> {
  return invoke<WebChats[]>("get_web_chats");
}

export async function setWebChatsEnabled(service: string, enabled: boolean): Promise<WebChats> {
  return invoke<WebChats>("set_web_chats_enabled", { service, enabled });
}

/** Also look at the service's page for who wrote (off by default; against the services' rules). */
export async function setWebChatsRead(service: string, on: boolean): Promise<WebChats> {
  return invoke<WebChats>("set_web_chats_read", { service, on });
}

/** Everybody from the service in the buddy list, or only who wrote something new and the newest. */
export async function setWebChatsShowAll(service: string, on: boolean): Promise<WebChats> {
  return invoke<WebChats>("set_web_chats_show_all", { service, on });
}

/** How many of the newest conversations are listed also with nothing new. */
export async function setWebChatsRecent(service: string, count: number): Promise<WebChats> {
  return invoke<WebChats>("set_web_chats_recent", { service, count });
}

/** A person opens as a small chat window (off by default; it restyles the service's page, against the services' rules). */
export async function setWebChatsSmall(service: string, on: boolean): Promise<WebChats> {
  return invoke<WebChats>("set_web_chats_small", { service, on });
}

/** This person stays in the buddy list also with nothing new. */
export async function setWebPersonAlways(service: string, id: string, on: boolean): Promise<WebChats> {
  return invoke<WebChats>("set_web_person_always", { service, id, on });
}

export async function renameWebPerson(service: string, id: string, name: string): Promise<WebChats> {
  return invoke<WebChats>("rename_web_person", { service, id, name });
}

export async function removeWebPerson(service: string, id: string): Promise<WebChats> {
  return invoke<WebChats>("remove_web_person", { service, id });
}

/** Their picture there as a `data:` address, or null. */
export async function webPicture(service: string, id: string): Promise<string | null> {
  return invoke<string | null>("web_picture", { service, id });
}

/** A picture file for an icon, as a `data:` address. */
export async function readIconPicture(path: string): Promise<string> {
  return invoke<string>("read_icon_picture", { path });
}

/** Open the service, or with `id` the window of one saved person. */
export async function openWebChat(service: string, id: string | null): Promise<void> {
  return invoke<void>("open_web_chat", { service, id });
}

export interface NotificationPrefs {
  dmNotifications: "all" | "specific" | "none";
  dmAllowedUsers: string[];
  servers: Record<string, { mode: "all" | "mentions" | "none" }>;
  mentionNotifications: boolean;
  keywords: string[];
  mutedUsers: string[];
  /** "<server>/<channel>" (`notifyRules.ts`), private chats too: no pop-up, no sound, no unread mark that draws the eye. */
  mutedChannels?: string[];
  /** The same for the ones on top of the list, in the order they were pinned. */
  pinnedChannels?: string[];
  /** "none" (default), one of `NOTES` in notifySound.ts, or "board:<id>" for a sound of the soundboard. */
  soundPrivate?: string;
  soundChannel?: string;
  /** 0 to 1 (default 0.6). */
  soundVolume?: number;
  // Event triggers
  notifyOnMemberJoin?: boolean;
  notifyOnMemberLeave?: boolean;
  notifyOnReaction?: boolean;
  notifyOnThreadReply?: boolean;
  /** "skinned" (default): Farder's own themed pop-up. "system": the OS toast.
   *  "off": no pop-ups at all (and the pop-up window is never created). */
  popupStyle?: "skinned" | "system" | "off";
  /** What a pop-up may say: "full" (default), "sender" (only who), "hidden"
   *  (just "New message"). Applies to both pop-up styles. */
  popupContent?: "full" | "sender" | "hidden";
  /** Allow replying by typing into the pop-up (default on). Only offered when the
   *  pop-up shows who it is from. */
  popupReply?: boolean;
  /** Show here what the chosen apps on one's own phone tell (default off). */
  phoneNotes?: boolean;
  /** Most pop-ups at once, 1 to 4 (default 2). */
  popupMost?: number;
  /** While a game or video fills the screen: "small" (default: one line that clicks go through), "nothing", or "normal". */
  popupInGame?: "small" | "nothing" | "normal";
}

/** Where pop-ups appear: "top-left" to "bottom-right", or "dragged" when they were put somewhere by hand. */
export const getPopupPlace = () => invoke<string>("get_popup_place");
export const setPopupPlace = (spot: string) => invoke<void>("set_popup_place", { spot });
/** Shows a sample pop-up to drag. `popup-place-changed` says when the person is done. */
export const startPopupPlace = () => invoke<void>("notify_place_start");
/** Only for the pop-up window: the sample is up (`begin`), or done with, keeping its place (`save`) or not. */
export const notifyPlace = (begin: boolean, save: boolean) => invoke<void>("notify_place", { begin, save });

/** Who compresses what you share: the graphics card or the processor. */
export type VideoEncoderChoice = "gpu" | "cpu";
/** What a sharing really uses; `instead`: why it is the processor although the card was chosen. Also the payload of `voice://share-encoder`. */
export interface VideoEncoderRunning { by: VideoEncoderChoice; name: string; instead: string | null }
export const getVideoEncoder = () => invoke<[VideoEncoderChoice, VideoEncoderRunning | null]>("get_video_encoder");
export const setVideoEncoder = (by: VideoEncoderChoice) => invoke<void>("set_video_encoder", { by });

/** Who is talking, on top of a game. `spot`: like the pop-ups' place; `side`: where the names keep to; `choosing`: the sample is up. */
export interface TalkOverlaySettings { when: "off" | "game" | "always"; spot: string; side: "left" | "middle" | "right"; choosing: boolean }
export const getTalkOverlay = () => invoke<TalkOverlaySettings>("get_talk_overlay");
/** `talk:changed` tells every window. */
export const setTalkOverlay = (change: { when?: TalkOverlaySettings["when"]; spot?: string }) => invoke<void>("set_talk_overlay", change);
export const startTalkPlace = () => invoke<void>("talk_place_start");
/** Only for the window itself: how much it shows, and the sample being up (`begin`) or done with. */
export const talkLayout = (count: number, height: number) => invoke<void>("talk_layout", { count, height });
export const talkPlace = (begin: boolean, keep: boolean) => invoke<void>("talk_place", { begin, keep });

export async function getNotificationPrefs(): Promise<NotificationPrefs> {
  return invoke<NotificationPrefs>("get_notification_prefs");
}

export async function saveNotificationPrefs(prefs: NotificationPrefs): Promise<void> {
  return invoke<void>("save_notification_prefs", { prefs });
}

// ── DM E2EE ───────────────────────────────────────────────────────────────────

/**
 * Encrypt a plaintext message for a DM peer.
 * Returns a hex-encoded AES-256-GCM ciphertext (nonce prepended).
 */
export async function dmEncrypt(theirPublicKey: string, plaintext: string): Promise<string> {
  return invoke<string>("dm_encrypt", { theirPublicKey, plaintext });
}

/**
 * Decrypt a hex-encoded ciphertext received in a DM channel.
 * Throws if decryption fails (wrong key, tampered data, or plaintext message).
 */
export async function dmDecrypt(theirPublicKey: string, ciphertextHex: string): Promise<string> {
  return invoke<string>("dm_decrypt", { theirPublicKey, ciphertextHex });
}

// ── Voice channel commands ────────────────────────────────────────────────────

export interface VoiceMember {
  public_key: { bytes: number[] };
  display_name: string;
  joined_at: number;
}

export async function joinVoice(serverId: string, channelId: number): Promise<void> {
  return invoke("join_voice", { serverId, channelId });
}

export async function leaveVoice(serverId: string, channelId: number): Promise<void> {
  return invoke("leave_voice", { serverId, channelId });
}

export async function getVoiceState(serverId: string, channelId: number): Promise<VoiceMember[]> {
  return invoke("get_voice_state", { serverId, channelId });
}

// ── Voice pipeline (sub-project #3.3) ────────────────────────────────────────
//
// Distinct from the older `joinVoice` / `getVoiceState` helpers above, which
// only manipulate channel-membership state on the server. The `voice*`
// commands below drive the local audio pipeline (`VoiceController`): they
// open the QUIC stream session, derive + wrap the per-call stream key,
// spawn the send / mixer / recv tasks, and toggle mute/deafen on the
// local audio path.

export interface VoicePeer {
  pubkey: { bytes: number[] };
  speaking: boolean;
  muted: boolean;
  deafened: boolean;
}

export interface VoiceState {
  /// Present iff a call is active. 16-byte channel identifier serialized as
  /// a Vec<u8> (raw bytes), matching the controller's `ChannelId` type.
  channel_id: number[] | null;
  muted: boolean;
  deafened: boolean;
  transmitting: boolean;
  push_to_talk: boolean;
  /** A program that hides the voice keys from Farder ("" without a name). */
  keys_blocked: string | null;
  /** A microphone or loudspeaker that is missing or stopped: the sentence to show. */
  sound_problem: string | null;
  may_not_speak: boolean;
  camera: boolean;
  /** You share your screen, from whichever window it was started. */
  sharing: boolean;
  /** And it is only sound, no picture. */
  sound_only: boolean;
  peers: VoicePeer[];
}

export interface VoiceLocalSpeakingPayload {
  speaking: boolean;
}

export interface VoicePeerSpeakingPayload {
  session_id: number[];
  pubkey: string;
  active: boolean;
}

export async function voiceJoin(serverId: string, channelId: number): Promise<void> {
  await beginPhoneCall();
  try { await invoke("voice_join", { serverId, channelId }); } catch (e) { endPhoneCall(); throw e; }
}

export async function voiceLeave(): Promise<void> {
  try { await invoke("voice_leave"); } finally { endPhoneCall(); }
}

export type DisplaySourceKind = "Screen" | "Window";
export interface DisplaySource { id: string; kind: DisplaySourceKind; label: string; width: number; height: number; }
export async function listDisplaySources(): Promise<DisplaySource[]> {
  return invoke<DisplaySource[]>("list_display_sources");
}

/** `sound`: null (a window's own sound; with a screen all but Farder), "others", "none", the id of a window (only that program), or the id
 *  of an output. `picture` false: only the sound is shared. The answer: null, or why it is shared without sound. */
export async function voiceStartScreenShare(fps: number, maxWidth: number, maxHeight: number, sourceId: string | null, sound: string | null, picture = true): Promise<string | null> {
  return invoke<string | null>("voice_start_screen_share", { fps, maxWidth, maxHeight, sourceId, sound, picture });
}

/** Takes the picture away from what is shared; the sound goes on. */
export async function voiceShareSoundOnly(): Promise<void> {
  return invoke<void>("voice_share_sound_only");
}

export async function voiceStopScreenShare(): Promise<void> {
  return invoke<void>("voice_stop_screen_share");
}

/** Lets this app's own page use the camera without a second question. */
export const allowOwnCamera = (): Promise<void> => invoke("allow_own_camera");
export const voiceStartCamera = (): Promise<void> => invoke("voice_start_camera");
/** One compressed picture, base64. */
export const voiceSendCamera = (data: string, key: boolean): Promise<void> => invoke("voice_send_camera", { data, key });
export const voiceStopCamera = (): Promise<void> => invoke("voice_stop_camera");

export async function voiceRequestKeyframe(): Promise<void> {
  return invoke<void>("voice_request_keyframe");
}

export async function voiceSetMute(muted: boolean): Promise<void> {
  return invoke("voice_set_mute", { muted });
}

export async function voiceSetDeafen(deafened: boolean): Promise<void> {
  return invoke("voice_set_deafen", { deafened });
}

export async function voiceGetState(): Promise<VoiceState> {
  return invoke("voice_get_state");
}

export interface ConnectionQualityPayload {
  rtt_ms: number;
  loss_pct: number;
}

/** The talk button in Farder is held down or let go. */
export async function voiceHoldTalk(on: boolean): Promise<void> {
  return invoke("voice_hold_talk", { on });
}

export async function voiceSetPeerVolume(pubkeyHex: string, volume: number): Promise<void> {
  return invoke<void>("voice_set_peer_volume", { pubkeyHex, volume });
}

export async function voiceSetScreenAudioGain(pubkeyHex: string, gain: number): Promise<void> {
  return invoke<void>("voice_set_screen_audio_gain", { pubkeyHex, gain });
}

export async function getVoiceMode(): Promise<string> {
  return invoke<string>("get_voice_mode");
}

export async function setVoiceMode(mode: string): Promise<void> {
  return invoke<void>("set_voice_mode", { mode });
}

/** `everywhere`: the keys also work while another program (a game) is in front. */
export interface VoiceKeys { talk: string | null; mute: string | null; deafen: string | null; everywhere: boolean }
export type VoiceKeyName = "talk" | "mute" | "deafen";

export async function getVoiceKeys(): Promise<VoiceKeys> {
  return invoke<VoiceKeys>("get_voice_keys");
}

/** `null` takes the key away. */
export async function setVoiceKey(which: VoiceKeyName, key: string | null): Promise<void> {
  return invoke("set_voice_key", { which, key });
}

export async function getPeerVolumes(): Promise<Record<string, number>> {
  return invoke<Record<string, number>>("get_peer_volumes");
}

export async function getVoiceSensitivity(): Promise<number> {
  return invoke<number>("get_voice_sensitivity");
}

export async function setVoiceSensitivity(value: number): Promise<void> {
  return invoke<void>("set_voice_sensitivity", { value });
}

/** How sound is cleaned (voice/apm.rs). `send_when` counts in Open Mic only. */
export interface SoundCleaning {
  noise: boolean;
  echo: boolean;
  auto_volume: boolean;
  send_when: "auto" | "level" | "always";
  incoming: boolean;
}

/** Direct calls (off by default): both people then see each other's internet address. */
export async function getDirectCalls(): Promise<boolean> {
  return invoke<boolean>("get_direct_calls");
}

/** Off also ends the direct line of a call that is on; the call goes on through the server. */
export async function setDirectCalls(on: boolean): Promise<void> {
  return invoke<void>("set_direct_calls", { on });
}

/** A call between two is on: try to reach the other one (`vk_...`) directly. Nothing happens when it is switched off here. */
export async function startDirectCall(serverId: string, channelId: number, peer: string): Promise<void> {
  return invoke<void>("start_direct_call", { serverId, channelId, peer });
}

export async function getSoundCleaning(): Promise<SoundCleaning> {
  return invoke<SoundCleaning>("get_sound_cleaning");
}

export async function setSoundCleaning(cleaning: SoundCleaning): Promise<void> {
  return invoke<void>("set_sound_cleaning", { cleaning });
}

// ── Audio device selection ─────────────────────────────────────────────────

export interface AudioDeviceInfo {
  name: string;
  is_default: boolean;
}

export async function listInputDevices(): Promise<AudioDeviceInfo[]> {
  return invoke<AudioDeviceInfo[]>("list_input_devices");
}

export async function listOutputDevices(): Promise<AudioDeviceInfo[]> {
  return invoke<AudioDeviceInfo[]>("list_output_devices");
}

export async function getInputDevice(): Promise<string | null> {
  return invoke<string | null>("get_input_device");
}

export async function setInputDevice(name: string | null): Promise<void> {
  return invoke<void>("set_input_device", { name });
}

export async function getOutputDevice(): Promise<string | null> {
  return invoke<string | null>("get_output_device");
}

export async function setOutputDevice(name: string | null): Promise<void> {
  return invoke<void>("set_output_device", { name });
}

// Mic level (RMS, after noise removal) and whether it is being sent, ~10x/sec while a voice call is active.
export interface VoiceInputLevelPayload {
  level: number;
  sent: boolean;
}

// ---------------------------------------------------------------------------
// Local server management
// ---------------------------------------------------------------------------

export interface TemplateInfo {
  id: string;
  name: string;
  description: string;
}

export interface ManagedServer {
  name: string;
  port: number;
  data_dir: string;
  template: string;
  privacy: string;
  /** Relayed servers dial out and bind no local port, so `port` is a handle for
   *  stopping the process rather than an address anyone connects to. */
  relayed: boolean;
}

export async function createLocalServer(
  name: string,
  template: string,
  privacy: string,
  iconPath?: string,
  relayMode: "farder" | "selfhost" | "direct" = "farder",
  relayAddr?: string,
  relayFp?: string,
): Promise<{
  address: string;
  server_name: string;
  member_count: number;
  channels: ChannelInfo[];
  categories: CategoryInfo[];
  roles: RoleInfo[];
}> {
  return invoke("create_local_server", {
    name,
    template,
    privacy,
    iconPath: iconPath ?? null,
    relayMode,
    relayAddr: relayAddr ?? null,
    relayFp: relayFp ?? null,
  });
}

export async function stopLocalServer(port: number): Promise<void> {
  return invoke("stop_local_server", { port });
}

export async function getLocalServers(): Promise<ManagedServer[]> {
  return invoke("get_local_servers");
}

export async function listTemplates(): Promise<TemplateInfo[]> {
  return invoke("list_templates");
}

// ---------------------------------------------------------------------------
// Themes
// ---------------------------------------------------------------------------

export interface ThemeMeta {
  id: string;
  name: string;
  author: string;
  description: string;
  source: "builtin" | "user";
}

export interface ActiveTheme {
  id: string;
  css: string;
}

export async function listThemes(): Promise<ThemeMeta[]> {
  return invoke<ThemeMeta[]>("list_themes");
}

export async function loadThemeCss(id: string): Promise<string> {
  return invoke<string>("load_theme_css", { id });
}

export async function getActiveTheme(): Promise<ActiveTheme> {
  return invoke<ActiveTheme>("get_active_theme");
}

export async function setActiveTheme(id: string): Promise<void> {
  return invoke<void>("set_active_theme", { id });
}

export async function openThemesFolder(): Promise<void> {
  return invoke<void>("open_themes_folder");
}

export async function forkTheme(baseId: string, newId: string, name: string): Promise<string> {
  return invoke<string>("fork_theme", { baseId, newId, name });
}

export async function saveUserTheme(id: string, css: string): Promise<void> {
  return invoke<void>("save_user_theme", { id, css });
}

export async function addThemeAsset(themeId: string, sourcePath: string, targetFilename: string): Promise<string> {
  return invoke<string>("add_theme_asset", { themeId, sourcePath, targetFilename });
}

export async function deleteUserTheme(id: string): Promise<void> {
  return invoke<void>("delete_user_theme", { id });
}

export async function renameUserTheme(id: string, newName: string): Promise<void> {
  return invoke<void>("rename_user_theme", { id, newName });
}

export async function getThemeOrder(): Promise<string[]> {
  return invoke<string[]>("get_theme_order");
}

export async function setThemeOrder(ids: string[]): Promise<void> {
  return invoke<void>("set_theme_order", { ids });
}

export async function kickMember(serverId: string, memberKey: string, logServerId: string | null): Promise<void> {
  return invoke<void>("kick_member", { serverId, memberKey, logServerId });
}

/** One report in the moderator queue. `evidence` is present only when the
 *  reporter chose to attach their decrypted copy. */
export interface ReportInfo {
  id: number;
  reporter: string;
  reporter_name: string | null;
  channel_id: number;
  message_id: number;
  event_hash: string | null;
  author: string | null;
  author_name: string | null;
  reason: string;
  evidence: string | null;
  created_at: number;
  outcome: string | null;
  resolved_by: string | null;
}

/** Report a message. `evidence` is YOUR decrypted copy and is sent only if you
 *  pass it — in an encrypted channel that is the only way a moderator can read
 *  what you are reporting, so it is a choice the UI must ask about rather than
 *  make. */
export async function reportMessage(serverId: string, channelId: number, messageId: number, reason: string, opts?: { eventHash?: string | null; evidence?: string | null }): Promise<void> {
  return invoke("report_message", {
    serverId, channelId, messageId, reason,
    eventHash: opts?.eventHash ?? null,
    evidence: opts?.evidence ?? null,
  });
}

/** The moderator queue, newest first. MANAGE_MESSAGES, enforced server-side. */
export async function listReports(serverId: string, beforeId?: number, limit?: number): Promise<ReportInfo[]> {
  return invoke<ReportInfo[]>("list_reports", { serverId, beforeId: beforeId ?? null, limit: limit ?? null });
}

/** Record how a report was handled; the row is kept either way. */
export async function resolveReport(serverId: string, id: number, outcome: string): Promise<void> {
  return invoke("resolve_report", { serverId, id, outcome });
}

export async function banMember(serverId: string, memberKey: string, logServerId: string | null, reason?: string): Promise<void> {
  return invoke<void>("ban_member", { serverId, memberKey, logServerId, reason: reason ?? null });
}

export async function unbanMember(serverId: string, memberKey: string, logServerId: string | null): Promise<void> {
  return invoke<void>("unban_member", { serverId, memberKey, logServerId });
}

export async function listBanned(serverId: string): Promise<BannedMember[]> {
  return invoke<BannedMember[]>("list_banned", { serverId });
}

export interface AuditEvent {
  id: number;
  actor: { bytes: number[] };
  target: { bytes: number[] } | null;
  action: string;
  metadata: Record<string, unknown>;
  timestamp_ms: number;
}

export async function timeoutMember(
  serverId: string,
  memberKey: string,
  untilMs: number,
  reason: string | null,
): Promise<void> {
  return invoke<void>("timeout_member", { serverId, memberKey, untilMs, reason });
}

export async function removeTimeout(serverId: string, memberKey: string): Promise<void> {
  return invoke<void>("remove_timeout", { serverId, memberKey });
}

export async function listAuditEvents(
  serverId: string,
  beforeId: number | null,
  limit: number,
): Promise<AuditEvent[]> {
  return invoke<AuditEvent[]>("list_audit_events", { serverId, beforeId, limit });
}

/** Settings for the activity half of the audit log. */
export interface ActivityLogSettings {
  enabled: boolean;
  retention_days: number;
}

/**
 * Joins, leaves and voice, newest first. A separate call from
 * `listAuditEvents` because it is a separate list on the server: activity rows
 * arrive in volume and would bury the moderation log if they shared a page.
 */
export async function listActivityEvents(
  serverId: string,
  beforeId: number | null,
  limit: number,
): Promise<AuditEvent[]> {
  return invoke<AuditEvent[]>("list_activity_events", { serverId, beforeId, limit });
}

export async function getActivityLogging(serverId: string): Promise<ActivityLogSettings> {
  return invoke<ActivityLogSettings>("get_activity_logging", { serverId });
}

export async function setActivityLogging(
  serverId: string,
  enabled: boolean,
  retentionDays: number,
): Promise<void> {
  return invoke<void>("set_activity_logging", { serverId, enabled, retentionDays });
}

// ── Invite previews ───────────────────────────────────────────────────────────

export interface InvitePreviewResult {
  status: "ok" | "invalid" | "unavailable" | "none";
  server_name: string | null;
  member_count: number | null;
  online_count: number | null;
}

export async function getInvitePreview(link: string): Promise<InvitePreviewResult> {
  return invoke<InvitePreviewResult>("get_invite_preview", { link });
}

// ── Screenshare preview (Phase B loopback) ────────────────────────────────────

export async function startScreensharePreview(fps: number, maxWidth: number, maxHeight: number): Promise<void> {
  return invoke<void>("start_screenshare_preview", { fps, maxWidth, maxHeight });
}

export async function stopScreensharePreview(): Promise<void> {
  return invoke<void>("stop_screenshare_preview");
}

// ── Screen-audio output device enumeration (Phase D Task 7) ──────────────────

export interface AudioOutputDevice { id: string; name: string; is_default: boolean; }

export async function listAudioOutputDevices(): Promise<AudioOutputDevice[]> {
  return invoke<AudioOutputDevice[]>("list_audio_output_devices");
}

// ── Rich link embeds (Phase 6) ────────────────────────────────────────────────

export function getLinkEmbed(url: string): Promise<EmbedOutcome> {
  return invoke<EmbedOutcome>("get_link_embed", { url });
}

export function getProxiedMedia(url: string): Promise<{ content_type: string; data_base64: string }> {
  return invoke<{ content_type: string; data_base64: string }>("get_proxied_media", { url });
}

// ── Data-saver embed toggle ───────────────────────────────────────────────────

export function getDataSaverEmbeds(): Promise<boolean> {
  return invoke<boolean>("get_data_saver_embeds");
}

export function setDataSaverEmbeds(enabled: boolean): Promise<void> {
  return invoke<void>("set_data_saver_embeds", { enabled });
}

// ── Presence settings ─────────────────────────────────────────────────────────

export const getPresenceEnabled = () => invoke<boolean>("get_presence_enabled");
export const setPresenceEnabled = (enabled: boolean) => invoke<void>("set_presence_enabled", { enabled });
/** "online", "away" or "busy": how others see you now. Changes come as `my-status`. */
export const getMyStatus = () => invoke<string>("get_my_status");
export const setMyStatus = (status: "online" | "away" | "busy") => invoke<void>("set_my_status", { status });
export const getAutoAway = () => invoke<boolean>("get_auto_away");
/** Can this computer say how long nobody touched it? Some Linux desktops do not. */
export const autoAwayWorks = () => invoke<boolean>("auto_away_works");
export const setAutoAway = (enabled: boolean) => invoke<void>("set_auto_away", { enabled });
export const getPresenceMusic = () => invoke<boolean>("get_presence_music");
export const setPresenceMusic = (enabled: boolean) => invoke<void>("set_presence_music", { enabled });

/** `name` null: never shown. */
export interface GameSay { path: string; name: string | null }
/** `now`: what friends see; `says`: the person's own choices; `open`: other programs with a window, to choose from. */
export interface Games { on: boolean; now: GameSay | null; says: GameSay[]; open: GameSay[] }
export const getGames = () => invoke<Games>("get_games");
/** A program is a game with this name, or never shown (null); `forget`: Farder decides again. */
export const setGame = (path: string, name: string | null, forget: boolean) => invoke<void>("set_game", { path, name, forget });
export const setPresenceGame = (enabled: boolean) => invoke<void>("set_presence_game", { enabled });

// ── Mesh log membership ───────────────────────────────────────────────────────

export async function joinLogServer(serverId: string, logServerId: string, inviteCode: string): Promise<void> {
  return invoke("join_log_server", { serverId, logServerId, inviteCode });
}

/** Emit a signed `MemberApproved` event for the target member. Requires approver identity to be unlocked. */
export async function approveMember(serverId: string, logServerId: string, member: string): Promise<void> {
  return invoke("approve_member", { serverId, logServerId, member });
}

/** Emit a signed `MemberRemoved` event for the target member (deny approval or remove). Requires approver identity to be unlocked. */
export async function denyMember(serverId: string, logServerId: string, member: string): Promise<void> {
  return invoke("deny_member", { serverId, logServerId, member });
}

/** Return the caller's membership status on a server: `"member"` | `"pending"` | `"none"`. */
export async function getMembershipStatus(serverId: string): Promise<string> {
  return invoke("get_membership_status", { serverId });
}

/** Return the list of members currently awaiting approval on this server (approver-gated). */
export async function getPendingMembers(serverId: string): Promise<MemberInfo[]> {
  return invoke("get_pending_members", { serverId });
}

// ── Webhook management (MANAGE_SERVER gated) ──────────────────────────────────

/** The ingest base URL for incoming webhooks -- this build's default relay on its
 *  webhook port, e.g. "http://203.0.113.42:8080". `null` when the build carries no
 *  default relay. Full URL: `<base>/webhook/<server_id_hex>/<token>`. */
export async function relayWebhookBase(): Promise<string | null> {
  return invoke<string | null>("relay_webhook_base");
}

/** Create an incoming webhook for a channel. Returns id, token, and server_id_hex
 *  (relay server hex for URL building). Token is shown once; never retrievable. */
export async function createWebhook(serverId: string, channelId: number, name: string): Promise<WebhookTokenResult> {
  return invoke<WebhookTokenResult>("create_webhook", { serverId, channelId, name });
}

/** List all webhooks for a channel (no tokens returned). */
export async function listWebhooks(serverId: string, channelId: number): Promise<WebhookInfo[]> {
  return invoke<WebhookInfo[]>("list_webhooks", { serverId, channelId });
}

/** Delete a webhook by id. */
export async function deleteWebhook(serverId: string, id: number): Promise<void> {
  return invoke<void>("delete_webhook", { serverId, id });
}

/** Rotate the secret token for a webhook. Returns id, new token, and server_id_hex.
 *  Token is shown once; never retrievable. */
export async function regenerateWebhookToken(serverId: string, id: number): Promise<WebhookTokenResult> {
  return invoke<WebhookTokenResult>("regenerate_webhook_token", { serverId, id });
}

// ── Slash command management ──────────────────────────────────────────────────

/** List all slash commands registered on a server. Available to all members. */
export async function listCommands(serverId: string): Promise<CommandInfo[]> {
  return invoke<CommandInfo[]>("list_commands", { serverId });
}

/** Register a new slash command (MANAGE_SERVER gated). Kind is "text" or "api";
 *  the remaining fields are kind-specific and optional. */
export async function addCommand(
  serverId: string,
  name: string,
  trigger: string,
  description: string,
  kind: string,
  bodyText?: string | null,
  urlTemplate?: string | null,
  valuePath?: string | null,
  responseTemplate?: string | null,
  unit?: string | null,
): Promise<void> {
  return invoke<void>("add_command", {
    serverId,
    name,
    trigger,
    description,
    kind,
    bodyText: bodyText ?? null,
    urlTemplate: urlTemplate ?? null,
    valuePath: valuePath ?? null,
    responseTemplate: responseTemplate ?? null,
    unit: unit ?? null,
  });
}

/** Delete a slash command by id (MANAGE_SERVER gated). */
export async function deleteCommand(serverId: string, id: number): Promise<void> {
  return invoke<void>("delete_command", { serverId, id });
}

/** Invoke a slash command. Throws with the server's reason string if the
 *  command fails (unknown trigger, rate-limit, etc.) so the caller can show
 *  it locally without posting anything to the channel.
 *
 *  Resolves to a NOTICE string when the server answered with an invoker-only
 *  confirmation that posted nothing (the `/remind` kind), else `null`. Callers
 *  that post to the channel can ignore the value. */
export async function runCommand(serverId: string, trigger: string, channelId: number, args: string): Promise<string | null> {
  return invoke<string | null>("run_command", { serverId, trigger, channelId, args });
}

// ── Poll & giveaway widgets ───────────────────────────────────────────────────

/** Full poll state: shared PollInfo plus my own vote (self-only). */
export interface PollState {
  poll: PollInfo;
  my_vote: number | null;
  /** null: the server is too old for it. */
  more: PollMore | null;
  mine: number[];
}

/** Fetch a poll's current state plus my own vote — the widget's state-recovery
 *  path on mount/reconnect/server switch. */
export async function getPoll(serverId: string, pollId: number): Promise<PollState> {
  return invoke<PollState>("get_poll", { serverId, pollId });
}

/** Cast (or change) my vote on a poll option. Counts arrive via server:poll_updated. */
export async function votePoll(serverId: string, pollId: number, optionIndex: number): Promise<void> {
  return invoke<void>("vote_poll", { serverId, pollId, optionIndex });
}

/** All answers I pick, in place of the ones before; none takes my vote back. */
export const votePollFor = (serverId: string, pollId: number, options: number[]) => invoke<void>("vote_poll_for", { serverId, pollId, options });

/** The protocol version the server speaks, to leave out what it cannot do. */
export const serverVersion = (serverId: string) => invoke<number>("server_version", { serverId });
/** Polls with several answers or with names (MIN_VERSION_FOR_POLL_MORE). */
export const POLL_MORE_VERSION = 19;

/** Puts an event into the downloads folder as a calendar file (`calendarFile`) and says where. */
export const saveCalendarFile = async (name: string, text: string) =>
  (await toDownloads({ saved_path: await invoke<string>("save_calendar_file", { name, text }), mime_type: "text/calendar" })).saved_path!;

/** Retract my vote on an open poll. */
export async function retractVote(serverId: string, pollId: number): Promise<void> {
  return invoke<void>("retract_vote", { serverId, pollId });
}

/** Close a poll early (creator or MANAGE_SERVER — enforced server-side). */
export async function closePoll(serverId: string, pollId: number): Promise<void> {
  return invoke<void>("close_poll", { serverId, pollId });
}

/** Full giveaway state: shared GiveawayInfo plus whether I entered (self-only). */
export interface GiveawayState {
  giveaway: GiveawayInfo;
  my_entered: boolean;
}

/** Fetch a giveaway's current state plus whether I entered — the widget's
 *  state-recovery path on mount/reconnect/server switch. */
export async function getGiveaway(serverId: string, giveawayId: number): Promise<GiveawayState> {
  return invoke<GiveawayState>("get_giveaway", { serverId, giveawayId });
}

/** Enter an open giveaway (idempotent — already-entered is Ok). */
export async function enterGiveaway(serverId: string, giveawayId: number): Promise<void> {
  return invoke<void>("enter_giveaway", { serverId, giveawayId });
}

/** Leave an open giveaway (idempotent). */
export async function leaveGiveaway(serverId: string, giveawayId: number): Promise<void> {
  return invoke<void>("leave_giveaway", { serverId, giveawayId });
}

/** Cancel an open giveaway (creator or MANAGE_SERVER — enforced server-side). */
export async function cancelGiveaway(serverId: string, giveawayId: number): Promise<void> {
  return invoke<void>("cancel_giveaway", { serverId, giveawayId });
}

/** Redraw a finished giveaway's winner (creator or MANAGE_SERVER — enforced server-side). */
export async function rerollGiveaway(serverId: string, giveawayId: number): Promise<void> {
  return invoke<void>("reroll_giveaway", { serverId, giveawayId });
}

/** The first server version with giveaways for several winners, a role, or people who are here for a while. */
export const GIVEAWAY_MORE_VERSION = 22;
export interface GiveawayMore { giveaway_id: number; winners: number; role: number | null; role_name: string | null; days: number; won: { public_key: { bytes: number[] }; name: string }[] }
/** What a giveaway asks for and everybody who won; null from an older server. */
export const getGiveawayMore = (serverId: string, giveawayId: number) => invoke<GiveawayMore | null>("get_giveaway_more", { serverId, giveawayId });
/** Somebody else in place of one winner ("vk_..."). */
export const rerollGiveawayFor = (serverId: string, giveawayId: number, winner: string) => invoke<void>("reroll_giveaway_for", { serverId, giveawayId, winner });

// ── Event widgets ────────────────────────────────────────────────────────────

/** Fetch an event's current state plus my own RSVP — the widget's
 *  state-recovery path on mount/reconnect/server switch. Missing/invisible
 *  events reject with the server's opaque "event not found". */
export async function getEvent(serverId: string, eventId: number): Promise<EventState> {
  return invoke<EventState>("get_event", { serverId, eventId });
}

/** Set (or change) my RSVP — "going" | "maybe" | "no". The updated roster
 *  arrives via server:event_updated. */
export async function rsvpEvent(serverId: string, eventId: number, response: string): Promise<void> {
  return invoke<void>("rsvp_event", { serverId, eventId, response });
}

/** Withdraw my RSVP entirely (pressing my own option — the poll-retract idiom). */
export async function clearRsvp(serverId: string, eventId: number): Promise<void> {
  return invoke<void>("clear_rsvp", { serverId, eventId });
}

/** Cancel an upcoming event (creator or MANAGE_SERVER — enforced server-side).
 *  The server DMs every responder once. */
export async function cancelEvent(serverId: string, eventId: number): Promise<void> {
  return invoke<void>("cancel_event", { serverId, eventId });
}

/** Edit an upcoming event — FULL REPLACE of the editable fields (send them all
 *  every time; same validation as creation). Creator or MANAGE_SERVER. */
export async function editEvent(
  serverId: string,
  eventId: number,
  title: string,
  description: string | null,
  location: string | null,
  startsAt: number,
  remindLead: number | null,
): Promise<void> {
  return invoke<void>("edit_event", { serverId, eventId, title, description, location, startsAt, remindLead });
}

// ── Personal reminders ───────────────────────────────────────────────────────

/** My own pending reminders, soonest first. Owner-scoped server-side by the
 *  connection key — nothing here is another member's. */
export async function listMyReminders(serverId: string): Promise<ReminderInfo[]> {
  return invoke<ReminderInfo[]>("list_my_reminders", { serverId });
}

/** Cancel one of MY pending reminders. Someone else's id rejects with the same
 *  opaque "reminder not found" as a nonexistent one. */
export async function cancelReminder(serverId: string, reminderId: number): Promise<void> {
  return invoke<void>("cancel_reminder", { serverId, reminderId });
}

/** The channel's open widgets for the active-widgets bar — each list oldest-first,
 *  20 combined server-side. Shared state only (no per-viewer my_vote/my_entered/
 *  my_rsvp; the chip dropdown's widget pulls those via its own getPoll/
 *  getGiveaway/getEvent mount fetch). Visibility failures reject with the
 *  server's opaque "channel not found". */
export async function listActiveWidgets(serverId: string, channelId: number): Promise<{ polls: PollInfo[]; giveaways: GiveawayInfo[]; events: EventInfo[] }> {
  return invoke<{ polls: PollInfo[]; giveaways: GiveawayInfo[]; events: EventInfo[] }>("list_active_widgets", { serverId, channelId });
}

// ── Speech garbling over the log ─────────────────────────────────────────────

export interface GarbleRule {
  target: string;
  mode: string;
  phrase: string;
  remaining: number;
  by: string;
  moderation: boolean;
}
export interface GarbleConsent {
  target: string;
  controller: string;
  max_messages: number;
}
export interface GarbleState {
  rules: GarbleRule[];
  consents: GarbleConsent[];
  /** Whether I may start a moderation garble here. */
  can_moderate: boolean;
}

/** Garble `target`'s next `messages` messages as every viewer draws them.
 *  `consensual: false` is a moderation action; `true` needs their consent. */
export async function garbleSet(opts: {
  serverId: string; logServerId: string; target: string; mode: string;
  phrase: string; messages: number; consensual: boolean;
}): Promise<void> {
  await invoke("garble_set", opts);
}

/** End the garble running on `target`. */
export async function garbleClear(serverId: string, logServerId: string, target: string): Promise<void> {
  await invoke("garble_clear", { serverId, logServerId, target });
}

/** Let `controller` garble ME, up to `maxMessages` at a time; 0 revokes. */
export async function garbleConsent(serverId: string, logServerId: string, controller: string, maxMessages: number): Promise<void> {
  await invoke("garble_consent", { serverId, logServerId, controller, maxMessages });
}

export async function getGarbleState(serverId: string): Promise<GarbleState> {
  return invoke<GarbleState>("get_garble_state", { serverId });
}

// ── Delegating powers ────────────────────────────────────────────────────────

/** The powers a screen may hand out (mirrors GRANTABLE_CAPABILITIES in Rust). */
export const GRANTABLE_POWERS = ["invite", "kick", "ban", "garble"] as const;
export type Power = (typeof GRANTABLE_POWERS)[number];

export interface CapabilityHolder {
  member: string;
  capabilities: string[];
}

export async function grantCapability(serverId: string, logServerId: string, member: string, capability: Power): Promise<void> {
  await invoke("grant_capability", { serverId, logServerId, member, capability });
}

export async function revokeCapability(serverId: string, logServerId: string, member: string, capability: Power): Promise<void> {
  await invoke("revoke_capability", { serverId, logServerId, member, capability });
}

export async function getCapabilities(serverId: string): Promise<CapabilityHolder[]> {
  return invoke<CapabilityHolder[]>("get_capabilities", { serverId });
}

// ── Recovery owner (docs/recovery-owner-design.md) ───────────────────────────

export interface RecoveryStatus {
  key_set: boolean;
  recovery_key: string | null;
  /** How long a takeover must wait on this server, in seconds. */
  wait_secs: number;
  pending: { claim: string; new_owner: string; accepted_at: number; ready_at: number } | null;
}

/** Whether a recovery key exists and whether a takeover is waiting. Any member may ask. */
export async function recoveryStatus(serverId: string): Promise<RecoveryStatus> {
  return invoke<RecoveryStatus>("recovery_status", { serverId });
}

/** Owner only. Makes a recovery key, names it in the server's history and returns its 24
 *  words ONCE. Nothing about the words is kept on this computer. */
export async function recoveryCreate(serverId: string, logServerId: string): Promise<{ phrase: string; recovery_key: string }> {
  return invoke("recovery_create", { serverId, logServerId });
}

/** Replace the recovery key using the CURRENT 24 words; returns the NEW words ONCE. The old
 *  words stop working. Only the recovery key can do this (not the everyday owner key). */
export async function recoveryRotate(serverId: string, logServerId: string, phrase: string): Promise<{ phrase: string; recovery_key: string }> {
  return invoke("recovery_rotate", { serverId, logServerId, phrase });
}

/** Start a takeover with the recovery key's 24 words; `newOwner` must be a member. */
export async function recoveryClaim(serverId: string, logServerId: string, phrase: string, newOwner: string): Promise<void> {
  await invoke("recovery_claim", { serverId, logServerId, phrase, newOwner });
}

export async function recoveryCancel(serverId: string, logServerId: string, phrase: string): Promise<void> {
  await invoke("recovery_cancel", { serverId, logServerId, phrase });
}

/** Finish a takeover after the waiting period (the server refuses earlier). */
export async function recoveryFinalize(serverId: string, logServerId: string, phrase: string): Promise<void> {
  await invoke("recovery_finalize", { serverId, logServerId, phrase });
}

// ── Universal volume control ─────────────────────────────────────────────────

export interface AudioLimitsView {
  /** Master volume, 0..1.5; 1 = unchanged. */
  master: number;
  /** Loudness ceiling in dB (-40..-3); 0 = no ceiling. */
  max_db: number;
  /** The limit is on, but the window of a chat app plays without it: why. */
  problem?: string | null;
}

export async function getAudioLimits(): Promise<AudioLimitsView> {
  return invoke<AudioLimitsView>("get_audio_limits");
}

/** Set and save the master volume and the loudness ceiling (0 = off). The
 *  backend clamps both and returns what it actually applied. */
export async function setAudioLimits(master: number, maxDb: number): Promise<AudioLimitsView> {
  return invoke<AudioLimitsView>("set_audio_limits", { master, maxDb });
}

// ── Tray, start-up ───────────────────────────────────────────────────────────

export interface WindowBehavior {
  /** Closing the window keeps Farder running in the tray. */
  close_to_tray: boolean;
  /** Start in the tray instead of showing the window. */
  start_minimized: boolean;
  /** Start when I sign in to Windows (read from Windows, not cached). */
  autostart: boolean;
  /** Why the sign-in option cannot be used here, if it cannot. */
  autostart_unavailable: string | null;
  /** Whether the system tray exists (without it, closing quits). */
  tray_available: boolean;
}

/** A newer Farder. `optional` = not pushed: listed in Settings only, installed only by a click. */
export interface UpdateOffer { version: string; notes: string; optional: boolean; ready: boolean }
export type UpdateMode = "auto" | "ask" | "off";
export interface UpdateStatus {
  current: string;
  mode: UpdateMode;
  /** Why this copy cannot update itself, if it cannot. */
  unavailable: string | null;
  offers: UpdateOffer[];
}

export async function getUpdateStatus(): Promise<UpdateStatus> {
  return invoke<UpdateStatus>("get_update_status");
}

export async function setUpdateMode(mode: UpdateMode): Promise<UpdateStatus> {
  return invoke<UpdateStatus>("set_update_mode", { mode });
}

/** "Check now": looks for pushed and optional releases, whatever the setting is. */
export async function checkForUpdates(): Promise<UpdateStatus> {
  return invoke<UpdateStatus>("check_for_updates");
}

/** Closes Farder, installs `version`, and opens it again. Only returns if that failed. */
export async function installUpdate(version: string): Promise<void> {
  await invoke("install_update", { version });
}

export async function getWindowBehavior(): Promise<WindowBehavior> {
  return invoke<WindowBehavior>("get_window_behavior");
}

export async function setWindowBehavior(closeToTray: boolean, startMinimized: boolean): Promise<void> {
  await invoke("set_window_behavior", { closeToTray, startMinimized });
}

/** Returns the state Windows now reports. Rejects with the reason if it cannot be set. */
export async function setAutostart(enabled: boolean): Promise<boolean> {
  return invoke<boolean>("set_autostart", { enabled });
}

/** The soundboard (docs/modules/soundboard.md): short sounds kept on this computer. */
export interface SoundInfo { id: string; name: string; ms: number }
export interface SoundBoard { volume: number; sounds: SoundInfo[] }
export async function listSounds(): Promise<SoundBoard> { return invoke<SoundBoard>("list_sounds"); }
/** `pcm`: base64 of 16-bit 48 kHz mono. */
export async function addSound(name: string, pcm: string): Promise<SoundBoard> { return invoke<SoundBoard>("add_sound", { name, pcm }); }
/** Another name, or null: away with it. */
export async function changeSound(id: string, name: string | null): Promise<SoundBoard> { return invoke<SoundBoard>("change_sound", { id, name }); }
export async function setSoundVolume(volume: number): Promise<void> { return invoke("set_sound_volume", { volume }); }
/** Base64 WAV, to listen to it alone. */
export async function getSound(id: string): Promise<string> { return invoke<string>("get_sound", { id }); }
/** For everybody in the call. */
export async function playSound(id: string): Promise<void> { return invoke("play_sound", { id }); }
export async function stopSound(): Promise<void> { return invoke("stop_sound"); }
