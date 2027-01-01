use farder_crypto::event_log::ChannelClass;
use farder_crypto::identity::PublicKey;
use serde::{Deserialize, Serialize};

pub const DELETED_USER_KEY: [u8; 32] = [0u8; 32];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DeletionStatus {
    pub pending: bool,
    pub requested_at: Option<u64>,
    pub expires_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChannelType {
    Text,
    Announcement,
    Thread,
    Dm,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    Audio,
    Video,
    ScreenAudio,
    /// A person's camera. Newer than the others: only for connections of at least
    /// [`MIN_VERSION_FOR_CAMERA`], in both directions (see [`event_min_version`]).
    Camera,
}

/// What a member is doing right now (ephemeral activity). Source-agnostic so a
/// future game source produces the same shape as the music source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PresenceKind { Music, Game, Ticker }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    pub kind: PresenceKind,
    /// Primary line: music = track title; game = game name.
    pub details: String,
    /// Secondary line: music = artist; game = None (for now).
    pub state: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VoiceMember {
    pub public_key: PublicKey,
    pub display_name: String,
    pub joined_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DmEntry {
    pub channel: ChannelInfo,
    pub participant: MemberInfo,
    pub last_message: Option<MessageInfo>,
}

/// A group chat as its members see it. The channel is a direct message with more than two people
/// (`ChannelType::Dm`), so everything that protects a direct message protects it too.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GroupEntry {
    pub channel: ChannelInfo,
    /// Empty: shown by the names of its people.
    pub name: String,
    /// Made it; may take people out. When they leave, it is whoever has been in it the longest.
    pub owner: PublicKey,
    pub members: Vec<MemberInfo>,
    pub last_message: Option<MessageInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum GroupChange {
    Name(String),
    Add(PublicKey),
    /// Oneself: leaving.
    Remove(PublicKey),
}

/// One message report, as a moderator sees it.
///
/// `evidence` is present only when the reporter chose to attach their decrypted
/// copy. A moderator reading it is reading content the server itself cannot —
/// which is exactly why it is optional, per-report, and never gathered silently.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReportInfo {
    pub id: u64,
    pub reporter: PublicKey,
    /// Resolved display name at report time, or `None` if they have since left.
    pub reporter_name: Option<String>,
    pub channel_id: u64,
    pub message_id: u64,
    pub event_hash: Option<String>,
    /// The message's author, when the server still holds that row.
    pub author: Option<PublicKey>,
    pub author_name: Option<String>,
    pub reason: String,
    pub evidence: Option<String>,
    pub created_at: u64,
    /// `None` while open; the recorded outcome once handled.
    pub outcome: Option<String>,
    pub resolved_by: Option<PublicKey>,
}

/// One entry of [`ServerResponse::BlockedList`].
///
/// The display name is resolved server-side and is `None` when the blocked
/// member has since left: a blocked key must still be listable (and unblockable)
/// after they are gone, so the name is a convenience, never the identity.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BlockedEntry {
    pub public_key: PublicKey,
    pub display_name: Option<String>,
    /// Unix seconds when the block was recorded.
    pub blocked_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttachmentInfo {
    pub id: u64,
    pub file_id: u64,
    pub name: String,
    pub size: u64,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    /// Hex SHA-256 of the bytes — lets the client build an AttachmentRedacted event.
    #[serde(default)]
    pub content_hash: String,
    /// Redaction state: None = live; Some(false) = removed by the uploader;
    /// Some(true) = removed by a moderator (redactor != original uploader).
    #[serde(default)]
    pub redacted_by_moderator: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReactionGroup {
    pub emoji: String,
    pub count: u32,
    pub me: bool,
    #[serde(default)]
    pub file_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UploadRequest {
    pub channel_id: u64,
    pub file_name: String,
    pub file_size: u64,
    pub hash: String,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UploadResponse {
    Ready,
    Complete { file_id: u64 },
    Error { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub file_id: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DownloadResponse {
    Start { file_name: String, file_size: u64, hash: String, mime_type: String },
    Error { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MessageInfo {
    pub id: u64,
    pub channel_id: u64,
    pub author: PublicKey,
    pub content: String,
    pub timestamp: u64,
    pub edited_at: Option<u64>,
    pub reply_to: Option<u64>,
    pub pinned: bool,
    pub attachments: Vec<AttachmentInfo>,
    pub reactions: Vec<ReactionGroup>,
    pub thread_id: Option<u64>,
    pub thread_message_count: Option<u32>,
    /// Display-name override for webhook-posted messages (non-member author).
    /// None for all regular member messages.
    #[serde(default)]
    pub author_name_override: Option<String>,
    /// Visual badge shown next to the message author (e.g. "WEBHOOK", "BOT").
    /// None for all regular member messages.
    #[serde(default)]
    pub author_badge: Option<String>,
    /// Interactive-widget JSON pointer (e.g. `{"type":"poll","id":3}`), server-written
    /// only. None for all plain messages; clients parse it as untrusted input.
    #[serde(default)]
    pub widget: Option<String>,
    /// How this message is to be DRAWN when a garble rule covered its author at
    /// the moment it was accepted (see `EventPayload::GarbleSet`). The words
    /// themselves are unchanged; the client draws them garbled and labels it.
    /// None for every ordinary message. Appended last (positional codec).
    #[serde(default)]
    pub garble: Option<farder_crypto::event_log::GarbleMark>,
    /// Content id of the log event this row was derived from; what a client
    /// cites as `reply_to` over the log. None for pre-log rows or old peers.
    #[serde(default)]
    pub event_hash: Option<String>,
}

/// One member and the log capabilities explicitly granted to them.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CapabilityHolder {
    pub member: PublicKey,
    pub capabilities: Vec<String>,
}

/// A garble rule that is running right now (see `EventPayload::GarbleSet`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GarbleRuleInfo {
    pub target: PublicKey,
    pub mode: String,
    pub phrase: String,
    /// Messages still to be garbled.
    pub remaining: u32,
    /// Who set it.
    pub by: PublicKey,
    /// `true` = a moderation action; `false` = the target agreed to it.
    pub moderation: bool,
}

/// "`target` lets `controller` garble them, up to `max_messages` at a time."
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GarbleConsentInfo {
    pub target: PublicKey,
    pub controller: PublicKey,
    pub max_messages: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChannelInfo {
    pub id: u64,
    pub name: String,
    pub channel_type: ChannelType,
    pub category_id: Option<u64>,
    pub position: u32,
    pub topic: Option<String>,
    pub nsfw: bool,
    pub slow_mode_secs: u32,
    pub retention_secs: Option<u64>,
    pub thread_parent_message_id: Option<u64>,
}

/// Why the server refuses `EnableTrack`: the person lacks SPEAK (or STREAM) in the channel, or is timed out.
/// The app compares with these, so they are part of the protocol; it shows them as they are.
pub const MAY_NOT_SPEAK: &str = "This server lets you listen here, but not talk.";
pub const MAY_NOT_SHOW_CAMERA: &str = "This server does not let you use your camera here.";
pub const MAY_NOT_SHARE: &str = "This server does not let you share your screen here.";

/// How a refusal starts when somebody writes too fast; the seconds to wait follow. The app sends the message again after a short one.
pub const TOO_MANY: &str = "slow down: that was a lot of messages at once. You can write again in ";
/// The same for a channel in slow mode.
pub const SLOW_MODE: &str = "slow mode is on in this channel: you can write again in ";

/// How many seconds to wait, when that is why a message was refused.
pub fn wait_before_writing(reason: &str) -> Option<u64> {
    let rest = [TOO_MANY, SLOW_MODE].iter().find_map(|s| reason.split_once(s))?.1;
    rest.split(' ').next()?.parse().ok()
}

/// What a server does not let its members write, in channels it can read. Whole words, in any case; `word*` also what starts with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordFilter {
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub links: bool,
    /// Invitations to servers, of Farder and Discord. `links` stops them too.
    #[serde(default)]
    pub invites: bool,
}

/// A message a moderator took out of sight.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HiddenMessage {
    pub message: MessageInfo,
    pub hidden_by: PublicKey,
    /// Seconds.
    pub hidden_at: u64,
}

/// The protocol version this server speaks. A client learns it with
/// `NegotiateProtocol` and, in the same round trip, tells the server its own.
pub const SERVER_PROTOCOL_VERSION: u32 = 29;

/// The first version with a check before somebody new can write (`HelperChange::Check`, `GetCheck`, `PassCheck`).
pub const MIN_VERSION_FOR_CHECK: u32 = 28;
/// The first version with dice and games (`HelperChange::Games`).
pub const MIN_VERSION_FOR_GAMES: u32 = 27;
/// The first version in which a program can put buttons below its messages (`PostButtons`).
pub const MIN_VERSION_FOR_BUTTONS: u32 = 26;
/// The first version with `GetStatistics`.
pub const MIN_VERSION_FOR_STATISTICS: u32 = 25;

/// The first version with levels (`HelperChange::Levels`, `GetLevels`, `HideMyLevel`).
pub const MIN_VERSION_FOR_LEVELS: u32 = 24;

/// The first version with a channel where people count together (`HelperChange::Counting`).
pub const MIN_VERSION_FOR_COUNTING: u32 = 23;

/// The first version with giveaways for several winners, or only for a role or for people who are here for a while (`GetGiveawayMore`).
pub const MIN_VERSION_FOR_GIVEAWAY_MORE: u32 = 22;

/// The first version that times people out by itself when their messages keep being stopped.
pub const MIN_VERSION_FOR_MISUSE: u32 = 21;

/// The first version that keeps what people say about themselves (`SetAbout`).
pub const MIN_VERSION_FOR_ABOUT: u32 = 20;
/// ... that can stop letting people in when too many come at once.
pub const MIN_VERSION_FOR_CROWD: u32 = 20;
/// ... that can bring a deleted channel back.
pub const MIN_VERSION_FOR_TRASH: u32 = 20;
/// ... that knows the parts of managing channels and messages (`permissions.rs`, bits 15 to 18).
pub const MIN_VERSION_FOR_FINER_POWERS: u32 = 20;
/// ... with labels on posts, forums where only moderators start posts, and following a post (`GetForum`).
pub const MIN_VERSION_FOR_POST_LABELS: u32 = 20;

/// The first version with polls where one can pick several answers, or where everybody sees who voted for what (`GetPollMore`).
pub const MIN_VERSION_FOR_POLL_MORE: u32 = 19;

/// The first version that passes sealed letters on between the devices of one account (`OwnLetter`).
pub const MIN_VERSION_FOR_OWN_LETTERS: u32 = 29;

/// The first version where one account can be connected with several devices at once. Before it only the newest connection got events,
/// so the computer went silent when the phone came on.
pub const MIN_VERSION_FOR_DEVICES: u32 = 18;

/// The first version with rules people make themselves (`SaveRule`).
pub const MIN_VERSION_FOR_RULES: u32 = 17;

/// The first version that hands out its setup and takes one (`GetSetup`).
pub const MIN_VERSION_FOR_SETUP: u32 = 16;

/// The first version with forum channels (`ListForums`).
pub const MIN_VERSION_FOR_FORUMS: u32 = 15;

/// The first version that tells a channel about new videos and streams (`AddFollow`).
pub const MIN_VERSION_FOR_FOLLOWS: u32 = 14;

/// The first version with things that repeat (`MakePlan`) and with a log of edited and deleted messages.
pub const MIN_VERSION_FOR_PLANS: u32 = 13;

/// The first version with helpers (welcome and the like) and with cards that have buttons.
pub const MIN_VERSION_FOR_HELPERS: u32 = 12;

/// The first version that searches by person, date and files (`SearchFor`) and copies a role (`CopyRole`).
pub const MIN_VERSION_FOR_SEARCH_FILTERS: u32 = 11;

/// The first version where an account can say that a program runs it.
pub const MIN_VERSION_FOR_PROGRAMS: u32 = 10;

/// The first version with a word filter, and with messages that can be hidden and shown again.
pub const MIN_VERSION_FOR_SAFETY: u32 = 9;

/// The first version where open copies tell each other what they took (`FetchHeld`), and take from a holder what others wrote.
pub const MIN_VERSION_FOR_SHARED_HELD: u32 = 8;

/// The first version where somebody who keeps a copy can let the other members read it (`OfferCopy`).
pub const MIN_VERSION_FOR_DOORS: u32 = 7;

/// The lowest version that passes on the letters of a direct call (`CallLetter`).
pub const MIN_VERSION_FOR_DIRECT_CALLS: u32 = 6;
/// The first version that answers `GetChannelOverrides`. An older server hangs up on a request it does not know.
pub const MIN_VERSION_FOR_CHANNEL_RULES: u32 = 6;

/// The lowest version where a member can ask to keep a copy of the server (`AskForCopy` and the events around it).
pub const MIN_VERSION_FOR_COPIES: u32 = 5;

/// The lowest version that knows group chats: an older app is told of none, an older server is asked for none.
pub const MIN_VERSION_FOR_GROUPS: u32 = 4;

/// The lowest version that knows [`TrackKind::Camera`]. An older app loses its whole event stream on the unknown name,
/// and an older server drops the connection that asks with it.
pub const MIN_VERSION_FOR_CAMERA: u32 = 3;

/// The lowest client version that may be shown an E2EE channel or handed a
/// v2-only frame. **Fail closed:** a connection that has not negotiated is
/// treated as v1, so silence is the safe answer, never an upgrade.
///
/// This bound exists because of how the codec fails. `rmp_serde` decodes an enum
/// by variant NAME, and an unknown name fails the decode of the WHOLE frame — so
/// handing a v1 client one v2-only event does not degrade gracefully, it breaks
/// that client's stream in plaintext channels too (spec M2). The only safe
/// treatment of an old client is to never send it a frame it cannot read.
pub const MIN_CLIENT_VERSION_FOR_E2EE: u32 = 2;

/// A channel plus its content class.
///
/// The class could not be added to [`ChannelInfo`]: `rmp_serde` encodes a struct
/// as a POSITIONAL ARRAY, so one extra field lengthens that array and every
/// un-updated client then fails to decode *plaintext* channels as well. New
/// struct, never a mutation (spec M2).
///
/// The shipped fields are EMBEDDED rather than copied so the two views cannot
/// drift as `ChannelInfo` grows — a field added there is carried here for free,
/// and there is no second list to forget to update.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChannelInfoV2 {
    pub base: ChannelInfo,
    pub class: ChannelClass,
}

/// A message plus the sealed-row fields a v1 client has no way to render.
///
/// New struct for the same reason as [`ChannelInfoV2`]. For a sealed row `base`
/// carries `content: ""` — the server holds ciphertext and cannot fill it — and
/// the payload rides in `sealed`. `event_hash` is what a client needs to cite a
/// message in a reply, edit or delete over the log.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MessageInfoV2 {
    pub base: MessageInfo,
    pub is_e2ee: bool,
    pub sealed: Option<Vec<u8>>,
    pub event_hash: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CategoryInfo {
    pub id: u64,
    pub name: String,
    pub position: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RoleInfo {
    pub id: u64,
    pub name: String,
    pub permissions: u64,
    pub color: Option<String>,
    pub position: u32,
    #[serde(default)]
    pub hoist: bool,
}

/// How a temporary session ends (docs/specs/2026-11-28-temporary-sessions-design.md).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum SessionEndMode { Empty, Manual, Timed }

/// A temporary session: a voice channel plus an invite whose joiners are temporary members.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SessionInfo {
    pub id: u64,
    pub name: String,
    pub creator: PublicKey,
    pub channel_id: u64,
    pub end_mode: SessionEndMode,
    /// When a `Timed` session ends (unix seconds); `None` for the other modes.
    pub ends_at: Option<u64>,
    pub allow_sharing: bool,
    pub max_uses: Option<u32>,
    pub created_at: u64,
    /// The session's invite code, given to its creator and the owner, and to everyone in it when friends may
    /// bring friends (`allow_sharing`). `None` otherwise (and from older servers). Appended last.
    #[serde(default)]
    pub invite_code: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MemberInfo {
    pub public_key: PublicKey,
    pub display_name: String,
    pub joined_at: u64,
    pub role_ids: Vec<u64>,
    #[serde(default)]
    pub timeout_until: Option<u64>,
    #[serde(default)]
    pub timeout_reason: Option<String>,
    /// Hex-encoded SHA-256 of the member's canonical serialized SignedProfile.
    #[serde(default)]
    pub profile_hash: Option<String>,
    #[serde(default)]
    pub presence: Option<Presence>,
    #[serde(default)]
    pub is_bot: bool,
    /// Set for a TEMPORARY member: the open session they joined (`docs/modules/sessions.md`). Appended last.
    #[serde(default)]
    pub session_id: Option<u64>,
    /// Connected right now. `None` from a server that does not say (made before this field).
    #[serde(default)]
    pub online: Option<bool>,
    /// "away" or "busy" while they are connected and chose so.
    #[serde(default)]
    pub availability: Option<String>,
    /// A program runs this account ([`ServerRequest::SayProgram`]). Unlike `is_bot`, which is one the server itself runs.
    #[serde(default)]
    pub program: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BannedMember {
    pub public_key: PublicKey,
    pub display_name: String,
    #[serde(default)]
    pub ban_reason: Option<String>,
    pub banned_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AuditEvent {
    pub id: u64,
    pub actor: PublicKey,
    #[serde(default)]
    pub target: Option<PublicKey>,
    pub action: String,
    #[serde(default)]
    pub metadata: serde_json::Value,
    pub timestamp_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OverrideInfo {
    pub role_id: u64,
    pub allow: u64,
    pub deny: u64,
}

/// A price alert as returned to clients (read-only view; armed state is internal).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BotAlertInfo {
    pub id: i64,
    pub metric: String,
    pub comparator: String,
    pub threshold: f64,
}

/// A webhook summary returned by `ListWebhooks` (no token field — tokens are
/// write-only after creation/rotation).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebhookInfo {
    pub id: i64,
    pub channel_id: u64,
    pub name: String,
}

/// Live poll state, broadcast whole on every change (`PollUpdated`) and returned
/// by `GetPoll`. Carries shared state only — the requester-specific `my_vote`
/// rides solely in `ServerResponse::Poll`. Winner is client-derived
/// (argmax(counts) when `closed && total_votes > 0`), not a server field.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PollInfo {
    pub id: i64,
    pub channel_id: u64,
    pub message_id: u64,
    pub creator: PublicKey,
    pub question: String,
    pub options: Vec<String>,
    /// Vote counts aligned index-for-index with `options`.
    pub counts: Vec<u32>,
    pub total_votes: u32,
    pub created_at: u64, // unix secs
    pub closes_at: Option<u64>,
    pub closed: bool,
}

/// What `PollInfo` does not say. MIN_VERSION_FOR_POLL_MORE.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PollMore {
    pub poll_id: i64,
    pub channel_id: u64,
    /// How many answers one person may pick.
    pub choices: u32,
    /// Everybody sees who voted for what. Said when the poll is made, and never changed.
    pub named: bool,
    /// How many people voted. `PollInfo::total_votes` counts their answers.
    pub voters: u32,
    /// If `named`: who picked each option, first ones first, at most `MOST_NAMES` for each.
    pub who: Vec<Vec<PublicKey>>,
}

/// Live giveaway state, broadcast whole on every change (`GiveawayUpdated`) and
/// returned by `GetGiveaway`. Carries shared state only — entrant identities
/// never leave the server in v1 (`entry_count`, not a list); the requester-specific
/// `my_entered` rides solely in `ServerResponse::Giveaway`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GiveawayInfo {
    pub id: i64,
    pub channel_id: u64,
    pub message_id: u64,
    pub creator: PublicKey,
    pub prize: String,
    pub ends_at: u64, // unix secs
    /// "open" | "ended" | "cancelled"
    pub status: String,
    /// Live entry count; identities stay server-side.
    pub entry_count: u32,
    pub winner: Option<PublicKey>,
    /// Server-resolved display name, set when ended with a winner still on the
    /// roster (`None` → clients fall back to the short key form).
    pub winner_name: Option<String>,
}

/// What `GiveawayInfo` does not say. MIN_VERSION_FOR_GIVEAWAY_MORE.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GiveawayMore {
    pub giveaway_id: i64,
    /// How many people win.
    pub winners: u32,
    /// Only who has this role may enter. The name is `None` when the role was deleted.
    pub role: Option<u64>,
    pub role_name: Option<String>,
    /// Only who has been a member for so many days may enter. 0: everybody.
    pub days: u32,
    /// Who won, with the name to show.
    pub won: Vec<GiveawayWinner>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GiveawayWinner { pub public_key: PublicKey, pub name: String }

/// Live event state, broadcast whole on every change (`EventUpdated`) and
/// returned by `GetEvent`. Carries the RSVP roster as SERVER-RESOLVED DISPLAY
/// NAMES ONLY, capped at 10 per option — attendee public keys never leave the
/// server and the payload stays bounded (worst case 30 short strings) at any
/// RSVP volume. The per-viewer `my_rsvp` rides solely in `ServerResponse::Event`.
/// Terminal states fold into `status`; there is no separate EventStarted event.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EventInfo {
    pub id: i64,
    pub channel_id: u64,
    pub message_id: u64,
    pub creator: PublicKey,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    /// Absolute unix secs — no timezone is stored or transmitted anywhere;
    /// every client renders it in ITS OWN local time.
    pub starts_at: u64,
    /// Secs before start for the lead-time DM: 900 | 3600 | 86400; None = none.
    pub remind_lead: Option<u64>,
    /// "upcoming" | "started" | "cancelled"
    pub status: String,
    pub going_count: u32,
    pub maybe_count: u32,
    pub no_count: u32,
    /// Display names of the first 10 responders per option (creation order);
    /// the client renders "and N more" from `count - names.len()`.
    pub going_names: Vec<String>,
    pub maybe_names: Vec<String>,
    pub no_names: Vec<String>,
}

/// One of the caller's own pending reminders (`ServerResponse::MyReminders`).
/// Owner-scoped by the connection key — `ListMyReminders` carries no owner
/// field, so there is nothing to forge and no other member's reminder can ever
/// appear here.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReminderInfo {
    pub id: i64,
    pub text: String,
    /// Absolute unix secs (no timezone stored anywhere; clients render locally).
    pub due_at: u64,
    pub created_at: u64,
    /// Where it was set — link-back context only.
    pub channel_id: u64,
}

/// A slash-command summary returned by `ListCommands`. Deliberately omits
/// `url_template` and `body_text` — those fields may hold API keys and must
/// never be exposed to members via this response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandInfo {
    pub id: i64,
    pub trigger: String,
    pub description: String,
    pub takes_arg: bool,
    /// Command kind ("text" | "api" | "poll" | "giveaway"). Not sensitive —
    /// unlike `url_template`/`body_text` it is safe to expose; clients use it
    /// to offer builder UIs for structured kinds. `default` so old servers
    /// (which omit it) decode as an empty string.
    #[serde(default)]
    pub kind: String,
}

/// First frame on every relay-bridged stream, identifying its role. Relay-mode
/// only; direct connections do not use it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RelayStreamRole {
    /// A new client session: the server runs the auth handshake on this stream.
    Primary,
    /// A file-transfer stream for an already-authenticated session, identified
    /// by the session token the server issued at login.
    Session { token: Vec<u8> },
    /// An incoming webhook delivery: the relay forwards the raw HTTP body and
    /// the webhook token to the server. The server validates, parses, and posts.
    Webhook { token: String, body: Vec<u8> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientFrame {
    Authenticate {
        public_key: PublicKey,
        signed_challenge: Vec<u8>,
        invite_code: Option<String>,
        setup_token: Option<String>,
    },
    Request {
        id: u32,
        body: ServerRequest,
    },
    /// Pre-auth invite preview: sent INSTEAD of Authenticate after the
    /// Challenge. Valid-code-gated; the connection is throwaway.
    GetInvitePreview { code: String },
    /// Pre-auth: sent INSTEAD of Authenticate after the Challenge. Asks for the newest hosting term this
    /// server holds; answered with [`ServerFrame::HostTerm`] and the connection ends. A host asking its
    /// copies uses this (it is not a member of the copy). The term is owner-signed and meant to be
    /// relayed, so anyone may read it; whoever asks must verify it. Appended last.
    GetHostTerm,
    /// Pre-auth: sent INSTEAD of Authenticate after the Challenge, by somebody who lost their account. Answered
    /// with [`ServerFrame::AccountBackup`] or [`ServerFrame::AccountBackupRefused`] and the connection ends.
    /// `code` = the six digits the authenticator app shows. Appended last.
    FetchAccountBackup { recovery_id: String, code: Hidden<String> },
}

/// A secret on its way: like the value itself on the wire, but it never shows up in a log line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hidden<T>(pub T);

impl<T> std::fmt::Debug for Hidden<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("<hidden>") }
}

/// What a member is told about the account backup a server keeps for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBackupInfo {
    pub recovery_id: String,
    pub created_at: u64,
    /// When the locked copy was last handed out, if ever. Survives replacing the backup.
    pub last_opened: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerRequest {
    Subscribe { channel_ids: Vec<u64> },
    SendMessage { channel_id: u64, content: String, reply_to: Option<u64>, attachment_ids: Vec<u64> },
    EditMessage { message_id: u64, new_content: String },
    DeleteMessage { message_id: u64 },
    FetchHistory { channel_id: u64, before_id: Option<u64>, limit: u32 },
    PinMessage { message_id: u64 },
    UnpinMessage { message_id: u64 },
    Search { query: String, channel_id: Option<u64>, limit: u32 },
    Typing { channel_id: u64 },
    CreateChannel { name: String, channel_type: ChannelType, category_id: Option<u64>, position: Option<u32> },
    UpdateChannel { channel_id: u64, name: Option<String>, topic: Option<String>, nsfw: Option<bool>, slow_mode_secs: Option<u32>, retention_secs: Option<Option<u64>>, category_id: Option<Option<u64>>, position: Option<u32> },
    DeleteChannel { channel_id: u64 },
    CreateCategory { name: String, position: Option<u32> },
    UpdateCategory { category_id: u64, name: Option<String>, position: Option<u32> },
    DeleteCategory { category_id: u64 },
    CreateRole { name: String, permissions: u64, color: Option<String>, position: Option<u32>, #[serde(default)] hoist: Option<bool> },
    UpdateRole { role_id: u64, name: Option<String>, permissions: Option<u64>, color: Option<String>, position: Option<u32>, #[serde(default)] hoist: Option<bool> },
    DeleteRole { role_id: u64 },
    AssignRole { member_key: PublicKey, role_id: u64 },
    RemoveRole { member_key: PublicKey, role_id: u64 },
    KickMember { member_key: PublicKey },
    BanMember {
        member_key: PublicKey,
        #[serde(default)]
        reason: Option<String>,
    },
    UnbanMember {
        member_key: PublicKey,
    },
    TimeoutMember { member_key: PublicKey, until_ms: u64, reason: Option<String> },
    RemoveTimeout { member_key: PublicKey },
    ListAuditEvents { before_id: Option<u64>, limit: u32 },
    ListBanned,
    CreateInvite { max_uses: Option<u32>, expires_in_secs: Option<u64>, target_channel: Option<u64> },
    /// Resolve an invite code to the hash of its log `InviteCreated` event, so a
    /// joiner can cite it in a `MemberJoined`. Returns None for an unknown code.
    ResolveInvite { code: String },
    GetServerInfo,
    GetMembers,
    /// Store the sender's signed profile (serialized `farder_crypto::profile::SignedProfile`).
    UpdateProfile { profile: Vec<u8> },
    /// Set or clear the sender's ephemeral presence (None clears it).
    /// `availability`: "away" or "busy"; None is plainly online (and what a client from before this field means).
    UpdatePresence { presence: Option<Presence>, #[serde(default)] availability: Option<String> },
    /// Fetch a member's stored signed profile blob.
    GetMemberProfile { member_key: PublicKey },
    /// What the caller says about themselves (`farder_crypto::about::SignedAbout`), in place of an older one. MIN_VERSION_FOR_ABOUT.
    SetAbout { about: Vec<u8> },
    /// The same of a member. Answered with `About`. MIN_VERSION_FOR_ABOUT.
    GetAbout { member_key: PublicKey },
    /// Deleted channels that can still come back, of those the caller may manage. Answered with `DeletedChannels`. This and the next two: MIN_VERSION_FOR_TRASH.
    GetDeletedChannels,
    RestoreChannel { channel_id: u64 },
    /// Do not wait: a deleted channel cannot come back after this.
    EraseChannel { channel_id: u64 },
    SetChannelOverride { channel_id: u64, role_id: u64, allow: u64, deny: u64 },
    SetCategoryOverride { category_id: u64, role_id: u64, allow: u64, deny: u64 },
    CreateThread { message_id: u64, name: Option<String> },
    AddReaction { message_id: u64, emoji: String, #[serde(default)] file_id: Option<u64> },
    RemoveReaction { message_id: u64, emoji: String, #[serde(default)] file_id: Option<u64> },
    RequestDeletion,
    CancelDeletion,
    GetDeletionStatus,
    FetchUrl { url: String, channel_id: u64 },
    OpenDm { target_key: PublicKey },
    ListDms,
    BlockUser { target_key: PublicKey },
    UnblockUser { target_key: PublicKey },
    JoinStream { channel_id: u64 },
    LeaveStream,
    EnableTrack { kind: TrackKind },
    DisableTrack { kind: TrackKind },
    SetDeafen { deafened: bool },
    SetMute { muted: bool },
    OfferStreamKey {
        kind: TrackKind,
        wrapped_keys: Vec<(PublicKey, Vec<u8>)>,
    },
    JoinChannelMedia { channel_id: u64 },
    LeaveChannelMedia { channel_id: u64 },
    GetMediaState { channel_id: u64 },
    /// Submit a signed mesh event (Rung 1). The server validates it through the
    /// authorization log and, for MessagePosted, derives a `messages` row.
    SubmitEvent { event: farder_crypto::event_log::Event },
    /// Ask the server whether the caller is a member, pending approval, or neither
    /// (per the event log). Allowed for non-members so a pending joiner can learn it.
    GetMembershipStatus,
    /// List members currently awaiting approval (pending-approval joins). Gated to
    /// holders of KICK_MEMBERS (i.e. approvers) and the owner.
    GetPendingMembers,
    /// Register a new server-managed crypto-ticker bot (owner only).
    AddBot { coin_id: String, label: String },
    /// Remove a server-managed bot by its public key (owner only).
    RemoveBot { bot_public_key: PublicKey },
    /// Set the bot price poll interval in seconds (MANAGE_SERVER gated).
    SetBotPollInterval { secs: u64 },
    /// Query the current bot price poll interval in seconds.
    GetBotPollInterval,
    /// Add a price alert for a bot (MANAGE_SERVER gated).
    AddBotAlert { bot_public_key: PublicKey, metric: String, comparator: String, threshold: f64 },
    /// Remove a price alert by id (MANAGE_SERVER gated).
    RemoveBotAlert { alert_id: i64 },
    /// List all price alerts for a bot (MANAGE_SERVER gated).
    ListBotAlerts { bot_public_key: PublicKey },
    /// Subscribe the authenticated member to a bot's alerts (any member).
    SubscribeBot { bot_public_key: PublicKey },
    /// Unsubscribe the authenticated member from a bot's alerts (any member).
    UnsubscribeBot { bot_public_key: PublicKey },
    /// List all bots the authenticated member is subscribed to (any member).
    ListMySubscriptions,
    /// Create an incoming webhook for a channel (MANAGE_SERVER gated).
    CreateWebhook { channel_id: u64, name: String },
    /// List webhooks for a channel (MANAGE_SERVER gated; tokens not returned).
    ListWebhooks { channel_id: u64 },
    /// Delete a webhook by id (MANAGE_SERVER gated).
    DeleteWebhook { id: i64 },
    /// Rotate the secret token for a webhook (MANAGE_SERVER gated).
    RegenerateWebhookToken { id: i64 },
    /// Register a new custom-monitor bot that polls an arbitrary JSON API (MANAGE_SERVER gated).
    AddCustomBot { name: String, source_url: String, value_path: String, unit: Option<String> },
    /// List all slash commands (available to all members).
    ListCommands {},
    /// Create a new slash command (MANAGE_SERVER gated).
    AddCommand {
        name: String,
        trigger: String,
        description: String,
        kind: String,
        body_text: Option<String>,
        url_template: Option<String>,
        value_path: Option<String>,
        response_template: Option<String>,
        unit: Option<String>,
    },
    /// Delete a slash command by id (MANAGE_SERVER gated).
    DeleteCommand { id: i64 },
    /// Invoke a slash command by trigger. Available to all members; per-user rate-limited.
    /// For `api` commands the `args` string is percent-encoded before URL substitution.
    RunCommand { trigger: String, channel_id: u64, args: String },
    /// Read full poll state (membership-gated; visibility-checked; allowed while timed out).
    GetPoll { poll_id: i64 },
    /// Cast or replace the caller's vote (one vote per member; upsert = re-vote).
    VotePoll { poll_id: i64, option_index: u32 },
    /// Retract the caller's vote (idempotent — no event when there was no vote).
    RetractVote { poll_id: i64 },
    /// Everything `GetPoll` leaves out. MIN_VERSION_FOR_POLL_MORE.
    GetPollMore { poll_id: i64 },
    /// All answers the caller picks, in place of the ones before. None: no vote. MIN_VERSION_FOR_POLL_MORE.
    VotePollFor { poll_id: i64, options: Vec<u32> },
    /// Close a poll early (creator or MANAGE_SERVER).
    ClosePoll { poll_id: i64 },
    /// Enter the giveaway (idempotent — already-entered returns Ok, no event).
    EnterGiveaway { giveaway_id: i64 },
    /// Withdraw the caller's entry (idempotent — no event when not entered).
    LeaveGiveaway { giveaway_id: i64 },
    /// Void an open giveaway (creator or MANAGE_SERVER). No draw, no announcement.
    CancelGiveaway { giveaway_id: i64 },
    /// Redraw an ended-with-winner giveaway among still-eligible entrants
    /// (creator or MANAGE_SERVER).
    RerollGiveaway { giveaway_id: i64 },
    /// Everything `GetGiveaway` leaves out. MIN_VERSION_FOR_GIVEAWAY_MORE.
    GetGiveawayMore { giveaway_id: i64 },
    /// Somebody else in place of this one winner. As for `RerollGiveaway`. MIN_VERSION_FOR_GIVEAWAY_MORE.
    RerollGiveawayFor { giveaway_id: i64, winner: PublicKey },
    /// Read full giveaway state (membership-gated; visibility-checked; allowed while timed out).
    GetGiveaway { giveaway_id: i64 },
    /// List a channel's OPEN widgets (membership-gated; visibility-checked;
    /// allowed while timed out; not rate-limited — GetPoll-class read).
    ListActiveWidgets { channel_id: u64 },
    /// List the CALLER's own pending reminders. Owner-scoped by the authenticated
    /// connection key — the request carries no owner field, so there is nothing to
    /// forge. Membership-gated by default-deny; no timeout gate (a read).
    ListMyReminders,
    /// Cancel one of the caller's own pending reminders. A foreign, already-fired
    /// or nonexistent id all return the same opaque "reminder not found".
    CancelReminder { reminder_id: i64 },
    /// Read full event state (membership-gated; visibility-checked; allowed while
    /// timed out). Returns the roster + the requester's own `my_rsvp`.
    GetEvent { event_id: i64 },
    /// Set or change the caller's RSVP: "going" | "maybe" | "no" (one per member;
    /// upsert = change of mind). Rejected once the event started or was cancelled.
    RsvpEvent { event_id: i64, response: String },
    /// Remove the caller's RSVP (idempotent — no event when there was none).
    ClearRsvp { event_id: i64 },
    /// Cancel an upcoming event (creator or MANAGE_SERVER). The sweeper DMs the
    /// Going list within one tick; no channel message is posted.
    CancelEvent { event_id: i64 },
    /// Full replace of the editable fields (creator or MANAGE_SERVER, upcoming
    /// only) — same validation as creation, no partial-patch ambiguity. Changing
    /// `starts_at` re-arms the reminder.
    EditEvent {
        event_id: i64,
        title: String,
        description: Option<String>,
        location: Option<String>,
        starts_at: u64,
        remind_lead: Option<u64>,
    },

    // ---- Rung-2 (v2) surfaces. ----
    //
    // THE WIRE RULE (measured, not assumed — see
    // `existing_variants_are_byte_stable_after_the_additions`): `rmp_serde`
    // encodes an enum variant by its NAME and a struct variant's fields as a
    // POSITIONAL ARRAY. So:
    //
    //   * adding a variant is safe at any position — names, not indices;
    //   * RENAMING a shipped variant breaks every client;
    //   * adding, removing or reordering a FIELD of a shipped variant or struct
    //     changes that array and breaks every client — which is exactly why the
    //     class could not be added to `ChannelInfo` and `ChannelInfoV2` exists.
    //
    // New variants still go at the end by convention, so the diff of a protocol
    // change is readable.
    /// Declare the client's protocol version and learn the server's. Until a
    /// connection sends this it is treated as v1 and never shown E2EE content.
    /// The only v2 addition to the bootstrap allow-list — a client must be able
    /// to negotiate before it is a member.
    NegotiateProtocol { client_version: u32 },
    /// Fetch MLS Welcomes addressed to the CALLER. `channel_id` narrows the
    /// result; it can never widen it — the recipient is always the authenticated
    /// connection key, never a field in this request.
    FetchWelcomes { channel_id: Option<u64>, since_accept_seq: u64 },
    /// Fetch the published KeyPackages for one member's device, so a committer
    /// can add them to a group. KeyPackages are public by design.
    FetchKeyPackages { member: PublicKey, device: String },
    /// `GetServerInfo` with per-channel classes. The v1 surface omits E2EE
    /// channels entirely, because `ChannelInfo` cannot express that a channel is
    /// sealed and a client that cannot tell would show a working composer.
    GetServerInfoV2,
    /// `FetchHistory` that can carry sealed rows.
    FetchHistoryV2 { channel_id: u64, before_id: Option<u64>, limit: u32 },
    /// Fetch one channel's MLS control plane — the raw signed `Event` bytes for
    /// `MlsCommit`, `MlsWelcome`, `MlsLeafConfirmed` and `MlsGroupReset` —
    /// oldest-first, starting after `since_accept_seq`. This is what a member
    /// uses to advance its group when ANOTHER member commits: `FetchWelcomes`
    /// only serves Welcomes addressed to the caller, so without this surface a
    /// client can never obtain the incoming `MlsCommit` it must feed to
    /// `process_commit_checked`. Channel-scoped and visibility-gated like
    /// `FetchHistoryV2`; `MlsKeyPackagePublished` is deliberately NOT here (it
    /// has no channel and is already served by `FetchKeyPackages`).
    FetchMlsControl { channel_id: u64, since_accept_seq: u64 },
    /// Fetch the device-lifecycle events for one identity — the raw signed
    /// `Event` bytes carrying `DeviceAuthorized` (one `DeviceCert` each) and
    /// `DeviceRevoked` (one revoked `DeviceId` each), oldest-first. A device
    /// cert is the log-valid trust anchor for the receive-side leaf-binding
    /// gate (`verify_leaf_binding`), so it must come from HERE (the log) —
    /// NEVER from the commit being validated. A client tells the two payloads
    /// apart by decoding each event's payload enum — no new wire shape. Public
    /// *within* the server by design (like `FetchKeyPackages`); membership
    /// gating still applies.
    FetchDeviceCerts { identity: PublicKey },
    /// Who this member has blocked here. Blocking was a one-way door without
    /// it: two places in the UI could block, nothing could list or undo it.
    ///
    /// **Appended at the end on purpose.** The codec is MessagePack over serde's
    /// default enum representation, which is positional — inserting a variant
    /// anywhere else renumbers every later one and breaks every un-updated
    /// client on every request.
    ListBlocked,
    /// Report a message to the server's moderators.
    ///
    /// `evidence` is the reporter's own DECRYPTED copy, attached only with their
    /// explicit consent. In an encrypted channel it is the only way a moderator
    /// can know what they are being asked to act on — the server cannot read the
    /// message itself — and it is therefore the reporter choosing to reveal that
    /// content to them. `None` means "act on my word", which is a legitimate
    /// choice and the default for anyone who does not tick the box.
    ReportMessage {
        channel_id: u64,
        message_id: u64,
        /// Log event hash when the row came from the mesh log, so a moderator
        /// can delete it content-blind even after the row is re-derived.
        event_hash: Option<String>,
        reason: String,
        evidence: Option<String>,
    },
    /// Moderator queue, newest first. MANAGE_MESSAGES.
    ListReports { before_id: Option<u64>, limit: u32 },
    /// Mark a report handled. MANAGE_MESSAGES. The outcome is recorded rather
    /// than the row being deleted: "we looked and did nothing" is an answer a
    /// moderation log has to be able to show.
    ResolveReport { id: u64, outcome: String },
    /// The activity half of the audit log: who joined, who left, who was in
    /// which voice channel. Same cursor contract as [`ServerRequest::ListAuditEvents`]
    /// and the same MANAGE_SERVER gate, but a separate request because the two
    /// lists must not share a page — see `audit::list`.
    ListActivityEvents { before_id: Option<u64>, limit: u32 },
    /// Read the activity log's settings. MANAGE_SERVER.
    GetActivityLogging,
    /// Turn activity logging on or off and set how long rows are kept.
    /// MANAGE_SERVER. `retention_days` is clamped server-side; turning it off
    /// stops new rows but does not delete the ones already written (the sweep
    /// does that as they age out).
    SetActivityLogging { enabled: bool, retention_days: u32 },
    /// What garbling touches the caller: rules running on them, rules they set
    /// (or, for a holder of "garble", every running rule), and consents they gave
    /// or hold. Answered with [`ServerResponse::GarbleState`]. Appended last
    /// (positional codec).
    GetGarbleState,
    /// Who holds which log capability. The owner is told everyone's; anyone else
    /// is told only their own. Answered with [`ServerResponse::Capabilities`].
    /// Appended last (positional codec).
    GetCapabilities,
    /// Whether a recovery key is set and whether a takeover is waiting, with the times
    /// the app needs for a countdown. Any member may ask: a takeover is meant to be
    /// SEEN by everyone. Answered with [`ServerResponse::RecoveryStatus`]. Appended last
    /// (positional codec).
    GetRecoveryStatus,
    /// A temporary GUEST invite (for a browser link): short-lived, limited to reading and
    /// sending in channels, no invites, no powers. Refused unless the owner turned guest links
    /// on. Answered with [`ServerResponse::InviteCreated`]. Appended last (positional codec).
    CreateGuestInvite { max_uses: Option<u32>, expires_in_secs: Option<u64> },
    /// Owner only: turn guest links on or off (off by default). Appended last.
    SetGuestLinks { enabled: bool },
    /// Whether guest links are on. Answered with [`ServerResponse::GuestLinks`]. Appended last.
    GetGuestLinks,
    /// OWNER ONLY. Hand over the server's signed history after position `after` (0 = from the
    /// start), at most `limit` events (the server may give fewer), so a second machine can keep a
    /// verified copy (docs/mesh-hosting-status.md, step 1). Owner-only because the raw history holds
    /// every channel's messages, including ones a member has no access to. Answered with
    /// [`ServerResponse::LogPage`]. Appended last (positional codec).
    FetchLog { after: u64, limit: u32 },
    /// OWNER ONLY: allow or stop a member keeping a full copy of this server (a "replica", see
    /// docs/mesh-hosting-status.md). A replica sees EVERYTHING the host sees (all channels, invite codes),
    /// so only trusted machines. Answered with [`ServerResponse::Replicas`]. Appended last.
    SetReplica { member: PublicKey, enabled: bool },
    /// OWNER ONLY: who is a replica. Answered with [`ServerResponse::Replicas`]. Appended last.
    ListReplicas,
    /// OWNER or a replica: take a consistent snapshot of the server's database and say how big it is
    /// and its SHA-256, then fetch it in pieces with `SnapshotChunk`. Answered with
    /// [`ServerResponse::SnapshotInfo`]. Appended last.
    SnapshotBegin,
    /// OWNER or a replica: `len` bytes (at most 1 MiB) of snapshot `id` from `offset`. Answered with
    /// [`ServerResponse::SnapshotData`]. Appended last.
    SnapshotChunk { id: u64, offset: u64, len: u32 },
    /// Any member: the newest accepted event of ONE of the caller's OWN devices (`device` is the
    /// device id), so a device whose submit answer was lost can find the head the server holds and
    /// re-link its chain. Refused for a device of any other identity. Read-only (also answered by a
    /// read-only copy). Answered with [`ServerResponse::OwnChainHead`]. Appended last.
    GetOwnChainHead { device: farder_crypto::event_log::DeviceId },
    /// Any member: the current hosting term of this server (see `farder_crypto::host_term`). Answered by
    /// the host AND by a read-only copy, with [`ServerResponse::HostTerm`]. Appended last.
    GetHostTerm,
    /// Send the owner-signed term that makes THIS read-only copy the host. Accepted only by a read-only
    /// copy, and only if the term verifies against the current owner, names this server and this copy's
    /// own host key, is higher than any term the copy holds, and continues after the head of the copy's
    /// log. Answered with `Ok` or `Error`. Appended last.
    PromoteToHost { term: farder_crypto::host_term::HostTerm },
    /// Any member: what the owner needs to sign a term that promotes THIS server: its host key, the
    /// newest event of its log, the term it holds, and whether it is a read-only copy. Answered with
    /// [`ServerResponse::PromotionInfo`]. Read-only. Appended last.
    GetPromotionInfo,
    /// Any member: tell this server a newer hosting term exists, so a REPLACED host learns it and goes
    /// read-only. Accepted only if the term verifies against the current owner, names this server, is
    /// higher than the stored term (none = 0), and its `host_key` is NOT this server's own identity
    /// (that is a promotion, which only `PromoteToHost` does). Also answered by a read-only copy.
    /// Answered with `Ok` or `Error`. Appended last.
    NotifyHostTerm { term: farder_crypto::host_term::HostTerm },
    /// OWNER or a replica (the same permission as `SnapshotBegin`): "a read-only copy of this folder can
    /// be reached at `address` (`host:port`)". The host keeps the newest 8 in its database
    /// (`server_settings.known_copies`) and asks them for a newer hosting term on start and every 10
    /// minutes. It WRITES, so it is not in [`ServerRequest::is_read_only`]. A server that does not know
    /// this request answers with an error, which a replica must tolerate. Answered with `Ok` or
    /// `Error`. Appended last.
    AnnounceCopy { address: String },
    /// Start a temporary session: a voice channel plus an invite. Needs CREATE_INVITES.
    /// `duration_secs` is used by `Timed`; `max_uses` only when `allow_sharing` is off (default 5).
    CreateSession { name: String, end_mode: SessionEndMode, duration_secs: Option<u64>, allow_sharing: bool, max_uses: Option<u32> },
    /// End a session now (its creator or the owner).
    EndSession { session_id: u64 },
    /// The open sessions the caller can see.
    ListSessions,
    /// Make a temporary member an ordinary member (the session's creator or the owner).
    KeepSessionMember { member: PublicKey },
    /// Give a `Timed` session ten more minutes: its end time becomes max(now, end) + 10 min, never more than
    /// 24 h from now. Allowed for anyone in the session (a temporary member or its creator) and for the owner;
    /// refused for other session kinds and for a session that is over. `SessionUpdated` goes to the session's
    /// members and its creator. Answered with `Ok` or `Error`. Appended last.
    ExtendSession { session_id: u64 },
    /// Keep a locked copy of the caller's account key, handed out to whoever shows a code of their authenticator app
    /// (docs/account-recovery-design.md). `code` proves the app was set up; `signature` is the account key's over
    /// `farder_crypto::recovery::backup_order_bytes`. Replaces the caller's earlier one. Answered with
    /// `AccountBackupStatus`. Refused for temporary members and guests.
    SetAccountBackup { recovery_id: String, secret: Hidden<Vec<u8>>, blob: Hidden<Vec<u8>>, code: Hidden<String>, time: u64, signature: Vec<u8> },
    /// The caller's own backup, if there is one. Answered with `AccountBackupStatus`.
    GetAccountBackup,
    /// Forget the caller's backup; signed like `SetAccountBackup`. Appended last.
    RemoveAccountBackup { recovery_id: String, time: u64, signature: Vec<u8> },
    // --- group chats (MIN_VERSION_FOR_GROUPS) ---
    /// Answer: `Groups` with the new one.
    CreateGroup { name: String, members: Vec<PublicKey> },
    /// Answer: `Ok`; the members learn of it with `GroupChanged` and `GroupGone`.
    ChangeGroup { channel_id: u64, change: GroupChange },
    ListGroups,
    // --- keeping a copy (MIN_VERSION_FOR_COPIES) ---
    /// Ask the owner for leave to keep a full copy of this server, or (`false`) take that back; that also gives up a
    /// permission already given. The owner answers with `SetReplica`. Answer: `CopyStatus`.
    AskForCopy { wanted: bool },
    /// Whether the caller may keep a copy. Answer: `CopyStatus`.
    GetCopyStatus,
    /// What each role may or may not do in one channel, apart from the server's own rules. Needs MANAGE_CHANNEL there.
    /// Answer: `ChannelOverrides`.
    GetChannelOverrides { channel_id: u64 },
    // --- direct calls (MIN_VERSION_FOR_DIRECT_CALLS) ---
    /// For the other person in the call of this direct message, while both are in it: sealed for them, so nothing in between can
    /// read it (it holds an internet address). At most [`MAX_CALL_LETTER`] bytes. Answer: `Ok`.
    CallLetter { channel_id: u64, sealed: Vec<u8> },
    /// For the other devices of the caller that are connected right now: sealed with a key only the account itself has. Never kept.
    /// At most [`MAX_OWN_LETTER`] bytes. Answer: `OwnLetterPassed`. MIN_VERSION_FOR_OWN_LETTERS.
    OwnLetter { sealed: Vec<u8> },
    /// From somebody who may keep a copy: while the host is off, the others may read it at this relay id (the key their reader
    /// has). `None`: not any more. Answer: `CopyStatus`. MIN_VERSION_FOR_DOORS.
    OfferCopy { door: Option<[u8; 32]> },
    /// To a copy that stands in for the host, from somebody who may keep a copy: the messages it took, from this place in its file on
    /// (0 = the start, then `HeldEvents.next`). MIN_VERSION_FOR_SHARED_HELD.
    FetchHeld { from: u64 },
    // --- the word filter (MIN_VERSION_FOR_SAFETY), needs MANAGE_SERVER ---
    /// Answer: `WordFilter`.
    GetWordFilter,
    /// Replaces the whole filter. Answer: `WordFilter`, as it is stored.
    SetWordFilter { filter: WordFilter },
    /// Take a message out of sight without deleting it, or put it back. Its author may (to undo a delete), and whoever has
    /// MANAGE_MESSAGES there; one that somebody else hid comes back only through the latter. Not in encrypted channels, and not for
    /// a message with a poll, giveaway or event. The others get `MessageDeleted`, and `MessageRestored` when it comes back. Answer: `Ok`.
    SetMessageHidden { message_id: u64, hidden: bool },
    /// The messages moderators hid, newest first, where the caller has MANAGE_MESSAGES. Answer: `HiddenMessages`.
    ListHiddenMessages,
    // --- programs (MIN_VERSION_FOR_PROGRAMS) ---
    /// The caller is run by a program, not by a person. Everybody sees it, and it cannot be taken back. It gives no powers.
    /// Not for the owner. Answer: `Ok`; the others get `MemberProfileUpdated`.
    SayProgram,
    // --- MIN_VERSION_FOR_SEARCH_FILTERS ---
    /// Like `Search`, with a filter. Without words the filter alone decides. Answer: `SearchResults`, newest first.
    SearchFor { query: String, channel_id: Option<u64>, filter: SearchFilter, limit: u32 },
    /// Makes a second role like this one: colour, permissions, and what is set for it in single channels and categories. Nobody
    /// has it yet. Needs MANAGE_ROLES and a role above it. Answer: `Ok`; everybody gets `RoleCreated`.
    CopyRole { role_id: u64 },
    // --- MIN_VERSION_FOR_HELPERS ---
    /// The caller is no member any more. On a server with a signed history the app says so there first (`MemberRemoved` of themselves).
    /// Not for the owner. Answer: `Ok`; the others get `MemberLeft`.
    LeaveServer,
    // --- helpers and cards (MIN_VERSION_FOR_HELPERS) ---
    /// What the server does by itself. Needs MANAGE_SERVER. Answer: `Helpers`.
    GetHelpers,
    /// Changes one of them. Needs MANAGE_SERVER. Answer: `Helpers`, as it is stored.
    SetHelper { change: HelperChange },
    /// The list of levels, and the place of one person (None: the caller). Answer: `Levels`. MIN_VERSION_FOR_LEVELS.
    GetLevels { about: Option<PublicKey> },
    /// The caller does not want to be counted: what was counted is erased. MIN_VERSION_FOR_LEVELS.
    HideMyLevel { hidden: bool },
    /// How busy the server was in the last `days` days (at most 90). `ahead`: minutes by which the caller's clock is before UTC, for where
    /// a day begins. Needs MANAGE_SERVER. Answer: `Statistics`. MIN_VERSION_FOR_STATISTICS.
    GetStatistics { days: u32, ahead: i32 },
    /// A card the server posted, and which buttons are on for the caller. Answer: `Card`.
    GetCard { card_id: i64 },
    /// Presses a button, with an answer for each of its questions (`CardButton.ask`). Answer: `Card`; the others get `CardUpdated`.
    PressCard { card_id: i64, button: u64, answers: Vec<String> },
    /// Posts a menu where people pick roles, or (`card_id`) changes one. Needs MANAGE_ROLES, and each role has to be below the
    /// caller's own and without power over others. Answer: `Card`.
    PostCard { channel_id: u64, card: NewCard, card_id: Option<i64> },
    /// A message with buttons, by an account that a program runs; with `card_id`, a new text and new buttons for one it wrote. No buttons:
    /// nothing is left to press. Checked like any message. Answer: `ButtonsPosted`. MIN_VERSION_FOR_BUTTONS.
    PostButtons { channel_id: u64, text: String, buttons: Vec<ProgramButton>, card_id: Option<i64> },
    /// From somebody who waits to be let in: what the server wants to know. Answer: `JoinQuestions`.
    GetJoinQuestions,
    /// Their answers, one for each question; they can be sent again until somebody decides. Answer: `Ok`.
    AnswerJoinQuestions { answers: Vec<String> },
    /// Whether the caller has to pass a check before writing. Answer: `Check`. This and the next: MIN_VERSION_FOR_CHECK.
    GetCheck,
    /// The answer to its question; anything when it has none. Answer: `Check`, or an error when it is wrong.
    PassCheck { answer: String },
    /// What the people who wait have answered. Needs KICK_MEMBERS, like `GetPendingMembers`. Answer: `JoinAnswers`.
    GetJoinAnswers,
    /// The tickets the caller is in. Answer: `Tickets`.
    ListTickets,
    /// Closes a ticket, or opens it again. For everybody who is in it. Answer: `Ok`.
    SetTicket { channel_id: u64, open: bool },
    // --- MIN_VERSION_FOR_PLANS ---
    /// Something at each of `times` (seconds, rising, at least an hour apart, within a year). The app works them out, so that "every day at
    /// nine" stays nine when the clocks change without the server knowing where anybody lives. Answer: `Plans`.
    MakePlan { channel_id: u64, what: PlanWhat, every: Every, times: Vec<u64> },
    /// The caller's own, and for MANAGE_SERVER everybody's but their private reminders. Answer: `Plans`.
    ListPlans,
    /// Ends one of those. Answer: `Plans`.
    StopPlan { id: i64 },
    /// Messages that were changed or deleted, newest first, from channels where the caller has MANAGE_MESSAGES and can read. `before`: the
    /// `id` of the last one the caller has. Answer: `MessageLog`.
    GetMessageLog { before: Option<i64> },
    /// What the server keeps that people would not expect. For every member. Answer: `Kept`.
    GetKept,
    // --- MIN_VERSION_FOR_FOLLOWS. All need MANAGE_SERVER, and are answered with `Follows`. ---
    ListFollows,
    AddFollow { follow: NewFollow },
    RemoveFollow { id: i64 },
    /// From an app that whoever runs this server registered at Twitch. Two empty ones take it away. It is never sent back.
    SetTwitchKey { client_id: String, secret: Secret },
    // --- MIN_VERSION_FOR_FORUMS ---
    /// Which of the channels the caller sees are forums. In a forum every message is a post, with a thread for the answers. Answer: `Forums`.
    ListForums,
    /// A new forum channel. Needs MANAGE_CHANNEL. Answer: `Ok`.
    CreateForum { name: String, category_id: Option<u64> },
    /// Makes a forum of a text channel, or an ordinary channel again. Needs MANAGE_CHANNEL there. Nothing is lost either way. Answer: `Ok`.
    SetForum { channel_id: u64, on: bool },
    /// Pinned ones first, then where somebody wrote last, or (`newest`) the newest posts. At most 50. Answer: `Posts`.
    /// `label`: only posts with this one (MIN_VERSION_FOR_POST_LABELS).
    ListPosts { channel_id: u64, newest: bool, skip: u32, limit: u32, #[serde(default)] label: Option<i64> },
    /// No more answers, but from who has MANAGE_MESSAGES. For them and for whoever wrote the post; who wrote it cannot open what somebody
    /// else closed. Answer: `Ok`.
    SetPostClosed { thread_id: u64, closed: bool },
    // --- MIN_VERSION_FOR_POST_LABELS ---
    /// For whoever may read the forum. Answer: `Forum`.
    GetForum { channel_id: u64 },
    /// Needs EDIT_CHANNELS there. A label with id 0 is new, one that is left out goes, from the posts too. Answer: `Forum`.
    ChangeForum { channel_id: u64, forum: ForumInfo },
    /// One post as `ListPosts` shows it. Answer: `Posts` with that one.
    GetPost { thread_id: u64 },
    /// The labels of a post. For whoever wrote it and for MANAGE_MESSAGES; `staff` labels only for the latter. Answer: `Ok`.
    LabelPost { message_id: u64, labels: Vec<i64> },
    /// Hear of new answers without having written there, or stop hearing of them. Answer: `Ok`.
    FollowPost { thread_id: u64, on: bool },
    // --- MIN_VERSION_FOR_RULES. All need MANAGE_SERVER, and are answered with `Rules`. ---
    ListRules,
    /// Makes a rule, or (`id`) puts this one in its place. It may do no more than the caller.
    SaveRule { id: Option<i64>, rule: Rule },
    SwitchRule { id: i64, on: bool },
    RemoveRule { id: i64 },
    // --- MIN_VERSION_FOR_SETUP. Both for the owner only. ---
    /// Roles, categories, channels and their rights as text (`setup.rs`). Answer: `Setup`.
    GetSetup,
    /// Adds what a setup has and this server has not. `everybody`: also what everybody may do. `look`: only say what would happen.
    /// Answer: `SetupAdded`.
    AddSetup { setup: String, everybody: bool, look: bool },
}

/// What a setup added to a server, by name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AddedSetup {
    pub roles: Vec<String>,
    /// Those of `roles` with power over other people or the server.
    pub powerful: Vec<String>,
    pub categories: Vec<String>,
    pub channels: Vec<String>,
    /// How many things were there already, by name, and stay as they are.
    pub kept: u32,
    /// What everybody may do is different there. Only changed if asked for.
    pub everybody: bool,
    pub filter: bool,
    /// How many encrypted channels the other server had, which are not in a setup.
    pub encrypted: u32,
}

/// A post in a forum: the message that starts it (`thread_id`: where the answers are).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostInfo {
    pub message: MessageInfo,
    /// Of the newest answer, or of the post itself. Seconds.
    pub last_at: u64,
    pub closed: bool,
    #[serde(default)]
    pub labels: Vec<i64>,
    /// Does the caller hear of new answers? Who wrote there does, unless they said no.
    #[serde(default)]
    pub following: bool,
}

/// How a forum is set up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ForumInfo {
    /// In the order they are shown.
    pub labels: Vec<PostLabel>,
    /// Only MANAGE_MESSAGES starts posts. Everybody who may write there answers.
    pub staff_posts: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostLabel {
    pub id: i64,
    pub name: String,
    /// Only MANAGE_MESSAGES gives it or takes it away.
    pub staff: bool,
}

/// What sets a rule off, or one thing it does. `kind` says which, and the rest is there for the kinds that need it, so new kinds need no
/// new form. An app that does not know a kind shows the rule but does not change it.
///
/// Sets it off: `joins`, `leaves`, `says` (`words`, `channels`; none: every channel), `gets_role`, `loses_role` (`role`).
/// Does: `say` (`text`, `channels`: one, or none for where it was written), `tell` (`text`), `give_role`, `take_role` (`role`),
/// `stop_message`, `timeout` (`minutes`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RulePart {
    pub kind: String,
    #[serde(default)]
    pub channels: Vec<u64>,
    #[serde(default)]
    pub role: Option<u64>,
    #[serde(default)]
    pub words: Vec<String>,
    /// `{name}`, `{server}`, `{count}` and `{channel}` are filled in.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub minutes: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule { pub name: String, pub when: RulePart, pub steps: Vec<RulePart> }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RuleInfo {
    pub id: i64,
    pub rule: Rule,
    /// Who answers for it. `None`: somebody whose data is gone.
    pub by: Option<PublicKey>,
    pub on: bool,
    /// Why it does nothing at the moment.
    #[serde(default)]
    pub trouble: Option<String>,
}

/// A text that is not printed with the request it is in.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("(secret)") } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowService { YouTube, Twitch }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewFollow {
    pub service: FollowService,
    /// What somebody pasted: a channel ID or address of YouTube, a name or address of Twitch.
    pub account: String,
    pub channel_id: u64,
    /// `{name}`, `{title}`, `{game}` and `{link}` are filled in. Empty: the usual words.
    #[serde(default)]
    pub text: String,
    /// Also the short videos of YouTube.
    #[serde(default)]
    pub shorts: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FollowInfo {
    pub id: i64,
    pub service: FollowService,
    pub account: String,
    /// The same as `account` until the service has said how they call themselves.
    pub name: String,
    pub channel_id: u64,
    pub text: String,
    #[serde(default)]
    pub shorts: bool,
    /// When it last worked.
    #[serde(default)]
    pub looked_at: Option<u64>,
    /// What went wrong the last time.
    #[serde(default)]
    pub trouble: Option<String>,
}

/// Something the server does again and again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlanWhat {
    /// A private message to whoever made it. `channel_id` does not matter.
    Reminder { text: String },
    /// A message of the server in the channel. Needs MANAGE_SERVER.
    Post { text: String },
    /// An event (`EventInfo`) with its own answers each time; the next one is posted when one starts.
    Event {
        title: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        location: Option<String>,
        #[serde(default)]
        remind_lead: Option<u64>,
    },
}

/// Only to say it in words: the times are what counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every { Day, Weekday, Week, TwoWeeks, Month }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanInfo {
    pub id: i64,
    pub by: PublicKey,
    pub channel_id: u64,
    pub what: PlanWhat,
    pub every: Every,
    pub next: u64,
    pub last: u64,
    /// The event that is open now.
    #[serde(default)]
    pub event_id: Option<i64>,
}

/// A message as it was before somebody changed or deleted it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoggedMessage {
    pub id: i64,
    pub message_id: u64,
    pub channel_id: u64,
    pub author: PublicKey,
    pub by: PublicKey,
    pub deleted: bool,
    pub text: String,
    /// How many files it had. They are not kept.
    pub files: u32,
    pub written: u64,
    pub at: u64,
}

/// Whether what people change or delete is kept for a while.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageLogSetting {
    /// 0: nothing is kept.
    #[serde(default)]
    pub days: u32,
    /// Since when it is on. What was written before that is never kept.
    #[serde(default)]
    pub since: u64,
}

/// A button below a message of a program. The program hears its place, from 1; `CardButton.id` is another number after every change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgramButton {
    pub label: String,
    /// `#rrggbb`
    pub colour: Option<String>,
    /// A question that is answered before it is pressed.
    pub ask: Option<String>,
}

/// A card that somebody who runs the server posts with `PostCard`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NewCard {
    /// Needs MANAGE_ROLES. The only one that can be changed afterwards.
    Roles(RoleMenu),
    /// Needs MANAGE_SERVER, like the next.
    Suggestions(SuggestionBox),
    Tickets(TicketDesk),
}

/// Where members leave ideas, which the others vote on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SuggestionBox {
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// The channel the ideas are posted in; None: where the box is.
    #[serde(default)]
    pub to: Option<u64>,
}

/// Where members ask for a private conversation with those who run the server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TicketDesk {
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// Everybody with one of these roles is in each ticket.
    pub roles: Vec<u64>,
}

/// A group chat (`GroupEntry`) between somebody and those who help them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TicketInfo {
    pub channel_id: u64,
    pub number: u32,
    pub by: PublicKey,
    /// Unix seconds; a week later it is deleted.
    pub closed_at: Option<u64>,
}

/// What somebody who waits to be let in answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JoinAnswer {
    pub public_key: PublicKey,
    /// Each question as it was when they answered it, and the answer.
    pub answers: Vec<(String, String)>,
    /// Unix seconds.
    pub at: u64,
}

/// Asked of people who come with an invite that needs approval.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JoinQuestions {
    /// Shown above the questions.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub questions: Vec<String>,
}

/// What somebody new has to do before writing: agree to `text`, or answer `question` with one of `answers`. Off when both are empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewcomerCheck {
    pub text: String,
    pub question: String,
    pub answers: Vec<String>,
    /// Whoever came before this moment (Unix seconds) is not asked. The server sets it.
    pub since: u64,
}

/// The same for the person who is asked. All empty when they are not.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckInfo { pub needed: bool, pub text: String, pub question: String }

/// What the server does by itself. Each part does nothing until it is filled in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Helpers {
    #[serde(default)]
    pub welcome: Welcome,
    #[serde(default)]
    pub questions: JoinQuestions,
    #[serde(default)]
    pub message_log: MessageLogSetting,
    #[serde(default)]
    pub crowd: Crowd,
    #[serde(default)]
    pub misuse: Misuse,
    #[serde(default)]
    pub counting: Counting,
    #[serde(default)]
    pub levels: LevelSettings,
    /// Whether members can roll dice and play games. None: the server is too old for them.
    #[serde(default)]
    pub games: Option<bool>,
    /// None: the server is too old for it.
    #[serde(default)]
    pub check: Option<NewcomerCheck>,
}

/// Levels for writing (docs/modules/levels.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelSettings {
    pub on: bool,
    /// Where the server says that somebody has a new level. None: nowhere.
    pub channel: Option<u64>,
    /// `{name}`, `{level}` and `{server}` are filled in.
    pub text: String,
    /// From this level on somebody has this role.
    pub roles: Vec<(u32, u64)>,
    /// Channels in which writing does not count.
    pub quiet: Vec<u64>,
}

impl Default for LevelSettings {
    fn default() -> Self { LevelSettings { on: false, channel: None, text: "{name} is now level {level}!".into(), roles: vec![], quiet: vec![] } }
}

/// One person in the list of levels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelRow {
    pub who: PublicKey,
    /// The minutes in which they wrote something.
    pub points: u64,
    pub level: u32,
    /// 1 has the most. Who has the same number has the same place.
    pub place: u32,
    /// The points for the next level.
    pub next: u64,
}

/// One day in `Statistics`: messages, how many different people wrote them, and who joined and is still here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DayCount { pub messages: u32, pub people: u32, pub joined: u32 }

/// Answer to `GetStatistics`. Numbers only, nobody is named. Of the channels the caller can see.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Statistics {
    /// Oldest first; the last one is today.
    pub days: Vec<DayCount>,
    /// Messages in each of the 24 hours of the day.
    pub hours: Vec<u32>,
    /// The ten busiest channels.
    pub channels: Vec<(u64, u32)>,
    pub messages: u32,
    /// In as many days before these.
    pub messages_before: u32,
    /// Different people who wrote.
    pub people: u32,
    pub members: u32,
}

/// Answer to `GetLevels`. Empty when levels are off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Levels {
    pub on: bool,
    /// The first hundred.
    pub top: Vec<LevelRow>,
    /// Whom was asked about; None: nothing yet, or they do not want to be counted.
    pub about: Option<LevelRow>,
    /// The caller does not want to be counted.
    pub hidden: bool,
}

/// A channel where people count together (docs/modules/helpers.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counting {
    /// None: there is no such channel.
    pub channel: Option<u64>,
    /// A wrong number starts it again at 1. Otherwise it is only refused.
    pub start_again: bool,
    /// The number that comes next, and how far they ever got.
    pub next: u64,
    pub best: u64,
}

impl Default for Counting {
    fn default() -> Self { Counting { channel: None, start_again: true, next: 1, best: 0 } }
}

/// A timeout by itself for somebody whose messages the word filter or the limit on floods keeps stopping (docs/modules/server-safety.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Misuse {
    /// This many stopped messages within `minutes` are too many. 0: never.
    pub most: u32,
    pub minutes: u32,
    pub timeout_minutes: u32,
}

impl Default for Misuse {
    fn default() -> Self { Misuse { most: 0, minutes: 10, timeout_minutes: 10 } }
}

/// A channel somebody deleted. It can come back until `erase_at` (Unix seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeletedChannel {
    pub id: u64,
    pub name: String,
    pub channel_type: ChannelType,
    pub deleted_at: u64,
    pub erase_at: u64,
}

/// When too many people join at once, nobody new comes in for a while (docs/modules/server-safety.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crowd {
    /// This many new people within `minutes` are too many. 0: never.
    pub most: u32,
    pub minutes: u32,
    /// For how long nobody new comes in then.
    pub close_minutes: u32,
    /// Nobody new comes in until then (Unix seconds), whether by itself or by hand.
    pub closed_until: u64,
    /// Who came before this moment is not counted: somebody opened the door again.
    pub counted_from: u64,
}

impl Default for Crowd {
    fn default() -> Self { Crowd { most: 0, minutes: 10, close_minutes: 60, closed_until: 0, counted_from: 0 } }
}

/// One helper at a time, so an app that does not know another one cannot erase it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum HelperChange {
    Welcome(Welcome),
    Questions(JoinQuestions),
    /// MIN_VERSION_FOR_PLANS. At most 30 days; 0 also deletes what was kept.
    MessageLog { days: u32 },
    /// MIN_VERSION_FOR_CROWD. `most` 0: off.
    Crowd { most: u32, minutes: u32, close_minutes: u32 },
    /// Nobody new for so many minutes, starting now; 0: people can join again. MIN_VERSION_FOR_CROWD.
    Door { closed_minutes: u32 },
    /// MIN_VERSION_FOR_MISUSE. `most` 0: off.
    Misuse { most: u32, minutes: u32, timeout_minutes: u32 },
    /// MIN_VERSION_FOR_COUNTING. Another channel starts with 1; None ends the game and forgets the record.
    Counting { channel: Option<u64>, start_again: bool },
    /// MIN_VERSION_FOR_LEVELS.
    Levels(LevelSettings),
    /// Everybody starts with nothing. MIN_VERSION_FOR_LEVELS.
    LevelsStartOver,
    /// MIN_VERSION_FOR_GAMES.
    Games { on: bool },
    /// MIN_VERSION_FOR_CHECK.
    Check(NewcomerCheck),
}

/// For people who join and leave. In the texts `{name}`, `{server}` and `{count}` are filled in; an empty one is not sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    /// Where `text` and `goodbye` go.
    #[serde(default)]
    pub channel: Option<u64>,
    #[serde(default)]
    pub text: String,
    /// To the new member alone.
    #[serde(default)]
    pub private_text: String,
    #[serde(default)]
    pub goodbye: String,
    /// Given to everybody who joins.
    #[serde(default)]
    pub roles: Vec<u64>,
}

/// Roles people pick themselves, as a card in a channel.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoleMenu {
    pub title: String,
    #[serde(default)]
    pub text: String,
    pub roles: Vec<u64>,
    /// Picking one takes the others of this menu away.
    #[serde(default)]
    pub one_only: bool,
}

/// A message of the server with buttons.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardInfo {
    pub id: i64,
    pub channel_id: u64,
    /// What it is about: `roles`, or `roles-one` when only one can be picked. An app shows a kind it does not know all the same.
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub status: Option<String>,
    pub buttons: Vec<CardButton>,
    /// Goes up with every change. Answers and events can overtake each other: one with a lower number than what is shown is old news.
    #[serde(default)]
    pub rev: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardButton {
    pub id: u64,
    pub label: String,
    /// How many people have it on.
    #[serde(default)]
    pub count: Option<u32>,
    /// `#rrggbb`
    #[serde(default)]
    pub colour: Option<String>,
    /// Asked before it is pressed.
    #[serde(default)]
    pub ask: Vec<String>,
    /// Only for those who manage the server.
    #[serde(default)]
    pub staff: bool,
}

/// What [`ServerRequest::SearchFor`] looks for besides words. Every part that is set has to fit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchFilter {
    #[serde(default)]
    pub author: Option<PublicKey>,
    /// Written at this second or later.
    #[serde(default)]
    pub since: Option<u64>,
    /// Written before this second.
    #[serde(default)]
    pub until: Option<u64>,
    /// Only messages with a picture or file.
    #[serde(default)]
    pub files: bool,
}

/// The largest [`ServerRequest::CallLetter`].
pub const MAX_CALL_LETTER: usize = 4096;
/// The largest [`ServerRequest::OwnLetter`].
pub const MAX_OWN_LETTER: usize = 8192;

impl ServerRequest {
    /// Requests that change nothing: the only ones a read-only copy answers, and the only ones an app
    /// sends to a host it knows has been replaced (a lower hosting term). The server and the app use
    /// this one list, so they cannot disagree.
    pub fn is_read_only(&self) -> bool {
        matches!(
            self,
            ServerRequest::GetServerInfo
                | ServerRequest::GetServerInfoV2
                | ServerRequest::GetMembers
                | ServerRequest::GetMemberProfile { .. }
                | ServerRequest::GetAbout { .. }
                | ServerRequest::GetDeletedChannels
                | ServerRequest::GetMembershipStatus
                | ServerRequest::FetchHistory { .. }
                | ServerRequest::FetchHistoryV2 { .. }
                | ServerRequest::Search { .. }
                | ServerRequest::SearchFor { .. }
                | ServerRequest::Subscribe { .. }
                | ServerRequest::NegotiateProtocol { .. }
                | ServerRequest::GetOwnChainHead { .. }
                | ServerRequest::GetHostTerm
                | ServerRequest::PromoteToHost { .. }
                | ServerRequest::GetPromotionInfo
                | ServerRequest::NotifyHostTerm { .. }
                | ServerRequest::GetCopyStatus
                | ServerRequest::FetchHeld { .. }
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerFrame {
    Challenge { nonce: [u8; 32] },
    Authenticated { session_token: Vec<u8> },
    AuthError { reason: String },
    Response { request_id: u32, body: ServerResponse },
    Event(ServerEvent),
    InvitePreview { server_name: String, member_count: u32, online_count: u32 },
    /// Uniform for invalid/expired/exhausted codes — reveals nothing.
    InvitePreviewError { reason: String },
    /// Answer to the pre-auth [`ClientFrame::GetHostTerm`]: the newest term held, `None` = original host.
    /// Appended last.
    HostTerm { term: Option<farder_crypto::host_term::HostTerm> },
    /// Answers to [`ClientFrame::FetchAccountBackup`]. The refusal is the same whatever was wrong. Appended last.
    /// `at` = when, as the server will report it in `AccountBackupInfo::last_opened`.
    AccountBackup { blob: Hidden<Vec<u8>>, at: u64 },
    AccountBackupRefused,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerResponse {
    Ok,
    Error { reason: String },
    MessageSent { id: u64, timestamp: u64 },
    History { messages: Vec<MessageInfo> },
    SearchResults { messages: Vec<MessageInfo> },
    ServerInfo {
        name: String,
        member_count: u32,
        channels: Vec<ChannelInfo>,
        categories: Vec<CategoryInfo>,
        roles: Vec<RoleInfo>,
        #[serde(default)]
        owner_public_key: Option<PublicKey>,
        #[serde(default)]
        server_id: Option<String>,
    },
    Members { members: Vec<MemberInfo> },
    /// `about`: a `SignedAbout`, if they ever wrote one. `writing_since`: the first private message between them and the caller (Unix seconds).
    About { about: Option<Vec<u8>>, writing_since: Option<u64> },
    DeletedChannels { channels: Vec<DeletedChannel> },
    MemberProfile { member_key: PublicKey, #[serde(default)] profile: Option<Vec<u8>> },
    BannedMembers {
        entries: Vec<BannedMember>,
    },
    AuditEventsList { events: Vec<AuditEvent> },
    InviteCreated { code: String },
    InviteResolved { invite_event: Option<String> },
    DeletionStatusResp { status: DeletionStatus },
    UrlFetched { file_id: u64 },
    DmOpened { channel: ChannelInfo, participant: MemberInfo },
    DmList { dms: Vec<DmEntry> },
    StreamSessionStarted { session_id: [u8; 16] },
    MediaStateResp { participants: Vec<VoiceMember> },
    EventAccepted { event_hash: String, timestamp: u64 },
    MembershipStatus { status: String },
    PendingMembers { members: Vec<MemberInfo> },
    BotPollInterval { secs: u64 },
    /// The list of price alerts for a bot.
    BotAlerts { alerts: Vec<BotAlertInfo> },
    /// The list of bot public keys the authenticated member is subscribed to.
    MySubscriptions { bot_public_keys: Vec<PublicKey> },
    /// The id and secret token for a newly created or rotated webhook.
    /// `server_id_hex` is present on relay-enabled servers so the client can
    /// assemble the delivery URL; `None` on legacy direct-only servers.
    WebhookToken { id: i64, token: String, server_id_hex: Option<String> },
    /// The webhooks registered for a channel (no tokens).
    Webhooks { webhooks: Vec<WebhookInfo> },
    /// The slash commands registered for the server (safe fields only — no secrets).
    Commands { commands: Vec<CommandInfo> },
    /// Full poll state for `GetPoll`. `my_vote` is requester-specific (self-only —
    /// per-voter data never leaves the server in v1).
    Poll { poll: PollInfo, my_vote: Option<u32> },
    /// Full giveaway state for `GetGiveaway`. `my_entered` is requester-specific
    /// (self-only — entrant identities never leave the server in v1).
    Giveaway { giveaway: GiveawayInfo, my_entered: bool },
    /// The requested channel's OPEN widgets for `ListActiveWidgets` — each list
    /// oldest-first (creation order), 20 combined by `created_at`. Shared state
    /// only: no per-viewer fields (`my_vote`/`my_entered` stay exclusive to
    /// `GetPoll`/`GetGiveaway`).
    ActiveWidgets {
        polls: Vec<PollInfo>,
        giveaways: Vec<GiveawayInfo>,
        /// Upcoming events only (started/cancelled drop out of the bar).
        #[serde(default)]
        events: Vec<EventInfo>,
    },
    /// Invoker-only confirmation delivered on the request's own `request_id`: no
    /// broadcast, no message row. The `Ok`-but-say-something case (used by the
    /// `/remind` dispatch, which deliberately posts nothing in the channel).
    Notice { text: String },
    /// The caller's own pending reminders (`ListMyReminders`), soonest first.
    MyReminders { reminders: Vec<ReminderInfo> },
    /// Full event state for `GetEvent`. `my_rsvp` is requester-specific and never
    /// rides in the `EventUpdated` broadcast.
    Event { event: EventInfo, my_rsvp: Option<String> },

    // ---- Rung-2 (v2) responses. Same wire rule as `ServerRequest`. ----
    /// Answer to `NegotiateProtocol`.
    ProtocolVersion { server_version: u32, min_client_version_for_e2ee: u32 },
    /// Raw signed `Event` bytes (`rmp_serde`), oldest-first. The server hands out
    /// OPAQUE bytes: it stores and orders MLS traffic, it never interprets it.
    ///
    /// `next_accept_seq` is the cursor to pass as the NEXT request's
    /// `since_accept_seq`, and `more` says whether the server truncated. Without
    /// them the cursor would be unusable: `accept_seq` is a server-local column
    /// that appears nowhere in the returned event bytes, so a client could only
    /// ever ask from 0 and — once its backlog exceeded the per-fetch cap — could
    /// never reach the NEWEST Welcome, i.e. never join the current epoch.
    Welcomes { events: Vec<Vec<u8>>, next_accept_seq: u64, more: bool },
    /// Raw signed `Event` bytes carrying `MlsKeyPackagePublished`, oldest-first.
    KeyPackages { events: Vec<Vec<u8>> },
    ServerInfoV2 {
        name: String,
        member_count: u32,
        channels: Vec<ChannelInfoV2>,
        categories: Vec<CategoryInfo>,
        roles: Vec<RoleInfo>,
        owner_public_key: Option<PublicKey>,
        server_id: Option<String>,
    },
    HistoryV2 { messages: Vec<MessageInfoV2> },
    /// Answer to `FetchMlsControl`: raw signed `Event` bytes (the four
    /// channel-scoped MLS control payloads), oldest-first. Same cursor contract
    /// as [`ServerResponse::Welcomes`]: `next_accept_seq` is the cursor for the
    /// next request's `since_accept_seq`, and `more` says whether the server
    /// truncated the page.
    MlsControl { events: Vec<Vec<u8>>, next_accept_seq: u64, more: bool },
    /// Answer to `FetchDeviceCerts`: raw signed `Event` bytes, oldest-first,
    /// mixing `DeviceAuthorized` (one `DeviceCert` each) and `DeviceRevoked`
    /// (one revoked `DeviceId` each). A client tells the two payloads apart by
    /// decoding each event's payload enum.
    DeviceCerts { events: Vec<Vec<u8>> },
    /// Answer to [`ServerRequest::ListBlocked`]: who the caller has blocked,
    /// newest first. Only ever the CALLER's own list — a member never learns
    /// who blocked them, which is the point of a block.
    BlockedList { blocked: Vec<BlockedEntry> },
    /// Answer to [`ServerRequest::ListReports`].
    ReportList { reports: Vec<ReportInfo> },
    /// Answer to [`ServerRequest::GetActivityLogging`].
    ActivityLogging { enabled: bool, retention_days: u32 },
    /// Answer to [`ServerRequest::GetGarbleState`]. `rules` holds only rules the
    /// caller may see (on them, set by them, or all of them for a moderator);
    /// `consents` holds consents the caller gave or was given. `can_moderate` says
    /// whether the caller may start a moderation garble (holds "garble").
    GarbleState { rules: Vec<GarbleRuleInfo>, consents: Vec<GarbleConsentInfo>, can_moderate: bool },
    /// Answer to [`ServerRequest::GetCapabilities`]: explicit grants only (the
    /// owner holds everything implicitly and is not listed).
    Capabilities { holders: Vec<CapabilityHolder> },
    /// Answer to [`ServerRequest::GetRecoveryStatus`]. `wait_secs` is how long a takeover
    /// must wait on this server; `pending` is the takeover in progress, if any.
    RecoveryStatus {
        key_set: bool,
        recovery_key: Option<PublicKey>,
        wait_secs: u64,
        pending: Option<RecoveryPendingInfo>,
    },
    /// Answer to [`ServerRequest::GetGuestLinks`] and [`ServerRequest::SetGuestLinks`].
    GuestLinks { enabled: bool },
    /// Answer to [`ServerRequest::FetchLog`]: the genesis (so the copy can check the server's id),
    /// the next events in acceptance order, and whether that is all of them.
    LogPage { genesis: farder_crypto::event_log::Genesis, events: Vec<StoredEvent>, done: bool },
    /// Answer to `SetReplica` / `ListReplicas`.
    /// `asking` = members waiting for the owner's answer (`AskForCopy`).
    Replicas { members: Vec<PublicKey>, #[serde(default)] asking: Vec<PublicKey> },
    /// Answer to `SnapshotBegin`.
    SnapshotInfo { id: u64, size: u64, sha256: String },
    /// Answer to `SnapshotChunk`.
    SnapshotData { data: Vec<u8> },
    /// Answer to [`ServerRequest::GetOwnChainHead`]: the device's newest accepted event, or `None`
    /// if it has none. The caller must verify the signature itself; the server's word is not trusted.
    OwnChainHead { event: Option<farder_crypto::event_log::Event> },
    /// Answer to [`ServerRequest::GetHostTerm`]: the newest term this server holds, or `None` for the
    /// original host (term 0, never signed).
    HostTerm { term: Option<farder_crypto::host_term::HostTerm> },
    /// Answer to [`ServerRequest::GetPromotionInfo`]. `host_key` is hex of the server's 32-byte
    /// identity (`<data-dir>/server_id`); `head_event` is the newest event hash ("" for none).
    /// `address` = the relay id (hex) the owner can bring along by promoting this copy, empty for none.
    PromotionInfo { host_key: String, head_event: String, term: u64, read_only: bool, #[serde(default)] address: String },
    /// Answer to [`ServerRequest::CreateSession`]: the session and the invite code that joins it.
    SessionCreated { session: SessionInfo, code: String },
    /// Answer to [`ServerRequest::ListSessions`].
    Sessions { sessions: Vec<SessionInfo> },
    /// Answer to `SetAccountBackup`, `GetAccountBackup` and `RemoveAccountBackup`. Appended last.
    AccountBackupStatus { info: Option<AccountBackupInfo> },
    Groups { groups: Vec<GroupEntry> },
    /// Answer to `AskForCopy` and `GetCopyStatus`. The owner is always allowed.
    /// `holders` = everybody the owner allows: members may know who holds their messages.
    CopyStatus { allowed: bool, asked: bool, #[serde(default)] holders: Vec<PublicKey>, #[serde(default)] doors: Vec<CopyDoor> },
    ChannelOverrides { overrides: Vec<OverrideInfo> },
    /// To how many other devices of the caller the letter went. 0: none is connected here.
    OwnLetterPassed { devices: u32 },
    /// Answer to `FetchHeld`: some of them, in the order they were taken. None: that was all for now.
    HeldEvents { events: Vec<farder_crypto::event_log::Event>, next: u64 },
    /// Answer to `GetWordFilter` and `SetWordFilter`.
    WordFilter { filter: WordFilter },
    /// Answer to `ListHiddenMessages`.
    HiddenMessages { messages: Vec<HiddenMessage> },
    /// Answer to `GetHelpers` and `SetHelper`.
    Helpers { helpers: Helpers },
    /// Answer to `GetLevels`.
    Levels { levels: Levels },
    /// Answer to `GetStatistics`.
    Statistics { statistics: Statistics },
    /// Answer to `GetJoinQuestions`. `answered`: what the caller has sent, empty when nothing yet.
    JoinQuestions { ask: JoinQuestions, answered: Vec<String> },
    /// Answer to `GetCheck` and `PassCheck`.
    Check { check: CheckInfo },
    /// Answer to `GetJoinAnswers`.
    JoinAnswers { people: Vec<JoinAnswer> },
    /// Answer to `ListTickets`.
    Tickets { tickets: Vec<TicketInfo> },
    /// Answer to `MakePlan`, `ListPlans` and `StopPlan`.
    Plans { plans: Vec<PlanInfo> },
    /// Answer to `GetMessageLog`.
    MessageLog { days: u32, entries: Vec<LoggedMessage> },
    /// Answer to `GetKept`. 0: edited and deleted messages are not kept.
    Kept { message_log_days: u32 },
    Follows { follows: Vec<FollowInfo>, twitch_ready: bool },
    /// Answer to `ListForums`.
    Forums { channels: Vec<u64> },
    /// Answer to `GetForum` and `ChangeForum`.
    Forum { forum: ForumInfo },
    /// Answer to `ListPosts`.
    Posts { posts: Vec<PostInfo> },
    Rules { rules: Vec<RuleInfo> },
    /// Answer to `GetPollMore`. `mine`: what the caller picked.
    PollMore { more: PollMore, mine: Vec<u32> },
    /// Answer to `GetGiveawayMore`.
    GiveawayMore { more: GiveawayMore },
    /// Answer to `GetSetup`.
    Setup { setup: String },
    /// Answer to `AddSetup`.
    SetupAdded { added: AddedSetup },
    /// Answer to `PostButtons`.
    ButtonsPosted { card_id: i64, message_id: u64 },
    /// Answer to `GetCard`, `PressCard` and `PostCard`. `mine`: the buttons that are on for the caller. `said`: what to tell them.
    /// `go_to`: a channel to open.
    Card {
        card: CardInfo,
        mine: Vec<u64>,
        #[serde(default)]
        said: Option<String>,
        #[serde(default)]
        go_to: Option<u64>,
    },
}

/// Where a member lets the others read their copy while the host is off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CopyDoor {
    pub holder: PublicKey,
    /// Its id at the relay, which is the public key it proves to have there.
    pub id: [u8; 32],
}

/// One accepted event with the server's own bookkeeping, as handed to a copy.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredEvent {
    /// The server's acceptance position (a copy resumes after the last one it has).
    pub accept_seq: u64,
    /// When the server accepted it (unix seconds, the SERVER's clock: waiting periods use it).
    pub accepted_at: u64,
    pub event: farder_crypto::event_log::Event,
}

/// A takeover started by the recovery key and not yet finished or withdrawn.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RecoveryPendingInfo {
    /// Hash of the claim record (what a cancel or finish must cite).
    pub claim: String,
    /// Who becomes the owner when it completes.
    pub new_owner: PublicKey,
    /// When THIS server recorded the claim (unix seconds, the server's clock).
    pub accepted_at: u64,
    /// The earliest moment the server will accept its completion.
    pub ready_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerEvent {
    NewMessage { message: MessageInfo },
    MessageEdited { message_id: u64, channel_id: u64, new_content: String, edited_at: u64 },
    MessageDeleted { message_id: u64, channel_id: u64 },
    MessagePinned { message_id: u64, channel_id: u64 },
    MessageUnpinned { message_id: u64, channel_id: u64 },
    MemberJoined { public_key: PublicKey, display_name: String },
    MemberLeft { public_key: PublicKey },
    MemberBanned {
        public_key: PublicKey,
        #[serde(default)]
        reason: Option<String>,
    },
    MemberUnbanned {
        public_key: PublicKey,
    },
    MemberTimeoutChanged {
        public_key: PublicKey,
        #[serde(default)]
        until_ms: Option<u64>,
        #[serde(default)]
        reason: Option<String>,
    },
    MemberProfileUpdated {
        public_key: PublicKey,
        /// Hex-encoded SHA-256 of the member's canonical serialized SignedProfile.
        #[serde(default)]
        profile_hash: Option<String>,
    },
    /// A member's ephemeral presence changed (None = cleared/offline).
    /// `availability`: "away" or "busy", as they chose; a reader treats anything it does not know as online.
    MemberPresenceUpdated { public_key: PublicKey, presence: Option<Presence>, #[serde(default)] availability: Option<String> },
    YouWereKicked,
    YouWereBanned {
        #[serde(default)]
        reason: Option<String>,
    },
    AuditEventCreated { event: AuditEvent },
    TypingStarted { channel_id: u64, public_key: PublicKey },
    ChannelCreated { channel: ChannelInfo },
    ChannelUpdated { channel: ChannelInfo },
    ChannelDeleted { channel_id: u64 },
    CategoryCreated { category: CategoryInfo },
    CategoryUpdated { category: CategoryInfo },
    CategoryDeleted { category_id: u64 },
    RoleCreated { role: RoleInfo },
    RoleUpdated { role: RoleInfo },
    RoleDeleted { role_id: u64 },
    PermissionsChanged,
    ReactionAdded { message_id: u64, channel_id: u64, emoji: String, public_key: PublicKey, #[serde(default)] file_id: Option<u64> },
    ReactionRemoved { message_id: u64, channel_id: u64, emoji: String, public_key: PublicKey, #[serde(default)] file_id: Option<u64> },
    DeletionRequested { public_key: PublicKey },
    DeletionCancelled { public_key: PublicKey },
    DeletionExecuted { public_key: PublicKey },
    DmCreated { channel: ChannelInfo, participant: MemberInfo },
    MediaJoined  { channel_id: u64, public_key: PublicKey, display_name: String },
    MediaLeft    { channel_id: u64, public_key: PublicKey },
    StreamJoined {
        channel_id: u64,
        public_key: PublicKey,
        display_name: String,
        session_id: [u8; 16],
        active_tracks: Vec<TrackKind>,
        muted: bool,
        deafened: bool,
    },
    StreamLeft {
        channel_id: u64,
        session_id: [u8; 16],
    },
    TrackEnabled  { channel_id: u64, session_id: [u8; 16], kind: TrackKind },
    TrackDisabled { channel_id: u64, session_id: [u8; 16], kind: TrackKind },
    TrackActivityChanged {
        channel_id: u64,
        session_id: [u8; 16],
        kind: TrackKind,
        active: bool,
    },
    StreamStateChanged {
        channel_id: u64,
        session_id: [u8; 16],
        muted: bool,
        deafened: bool,
    },
    StreamCallIncoming {
        channel_id: u64,
        caller: PublicKey,
        caller_name: String,
    },
    StreamCallEnded { channel_id: u64 },
    StreamKeyOffer {
        channel_id: u64,
        sender: PublicKey,
        session_id: [u8; 16],
        kind: TrackKind,
        wrapped_key: Vec<u8>,
    },
    /// A membership transition (join-pending / approve / remove / ban) for `public_key`.
    /// Clients re-fetch their own status + the member list + the pending queue on this.
    MembershipChanged { public_key: PublicKey },
    /// An attachment was taken down (bytes gone). Clients flip its placeholder.
    AttachmentRedacted { content_hash: String, by_moderator: bool },
    /// Poll state changed (vote cast/retracted, or the poll closed — terminal close
    /// folds into this same shape with `closed: true`; there is no separate PollClosed).
    PollUpdated { poll: PollInfo },
    /// Giveaway state changed (enter/leave/cancel/draw/reroll — terminal states
    /// fold into `status` + `winner`; there is no separate GiveawayEnded).
    GiveawayUpdated { giveaway: GiveawayInfo },
    /// Event state changed (RSVP set/cleared, edited, cancelled, or started —
    /// terminal states fold into `status`; there is no separate EventStarted /
    /// EventCancelled). Targets `Subscribers(channel_id)` only: the roster is
    /// visible to exactly the audience that can read the channel.
    EventUpdated { event: EventInfo },

    // ---- Rung-2 (v2-only) events. Same wire rule as `ServerRequest`.
    // Every variant below MUST be listed in `event_requires_v2` — a v2-only
    // frame delivered to a v1 connection fails that connection's decode of the
    // WHOLE frame (an unknown variant name is a hard decode error), not just
    // this event.
    /// A sealed post. Rides its own variant because `NewMessage` carries a
    /// `String` body and ciphertext is not a string.
    SealedMessage { channel_id: u64, message: MessageInfoV2 },
    /// A sealed edit — the whole row, not a diff: there is no server-side notion
    /// of "the new text" when the server cannot read either version.
    SealedMessageEdited { channel_id: u64, message: MessageInfoV2 },
    /// A content-blind delete in a sealed channel. Distinct from the shipped
    /// `MessageDeleted` so a v2 client can tell the two paths apart.
    MessageTombstoned { channel_id: u64, message_id: u64 },
    /// An MLS control event landed (KeyPackage / Commit / Welcome / LeafConfirmed
    /// / GroupReset). Carries only the pointer — the client fetches and verifies
    /// the signed event itself rather than trusting a server-shaped summary.
    MlsControlEvent { channel_id: Option<u64>, event_hash: String, payload_type: String },
    /// A newly declared channel WITH its class. `ChannelCreated` announces only
    /// plaintext channels, for the reason given on `ChannelInfoV2`.
    ChannelCreatedV2 { channel: ChannelInfoV2 },
    /// A member's data deletion was EXECUTED (the grace period ran out and the
    /// sweep removed them). Distinct from `MemberLeft` on purpose: leaving is
    /// reversible and leaves the member's messages standing, while this one
    /// says their messages were anonymized and their files removed — which is
    /// the only signal that tells a client to drop its own decrypted copies.
    /// Appended at the end: the codec is positional over serde enums.
    MemberDataDeleted { public_key: PublicKey },
    /// A member reported a message. Delivered only to MANAGE_MESSAGES holders —
    /// a report is not an announcement. v2-only, like every variant added after
    /// v1 shipped.
    ReportCreated { report: ReportInfo },
    /// A garble rule or consent changed. A bare pointer: clients re-ask
    /// `GetGarbleState` rather than trusting a server-shaped summary. v2-only.
    GarbleChanged { target: PublicKey },
    /// To each member of a group chat: it is new, or its name or people changed.
    GroupChanged { group: GroupEntry },
    /// To somebody who is not in the group any more.
    GroupGone { channel_id: u64 },
    /// The receiver's own account backup was just handed out. Best effort: the app also compares
    /// `AccountBackupInfo` at every connect. v2-only.
    AccountBackupOpened { at: u64 },
    /// A session was made or changed. v2-only.
    SessionUpdated { session: SessionInfo },
    /// A session ended: its members are signed out and refused from now on. v2-only.
    SessionEnded { session_id: u64 },
    /// To the owner: this member asks to keep a copy of the server.
    CopyAsked { member: PublicKey },
    /// To the member who asked: the owner's answer, or the permission was taken away.
    CopyAnswered { allowed: bool },
    /// From the other person in a call between two (`ServerRequest::CallLetter`).
    CallLetter { channel_id: u64, from: PublicKey, sealed: Vec<u8> },
    /// From another device of the same account (`ServerRequest::OwnLetter`).
    OwnLetter { sealed: Vec<u8> },
    /// The copies the members can read while the host is off: the whole list, after a change.
    CopyDoors { doors: Vec<CopyDoor> },
    /// A hidden message is back, in its old place. MIN_VERSION_FOR_SAFETY.
    MessageRestored { message: MessageInfo },
    /// A card has changed. MIN_VERSION_FOR_HELPERS.
    CardUpdated { card: CardInfo },
    /// Somebody pressed a button of a program; only that program is told. MIN_VERSION_FOR_BUTTONS.
    ButtonPressed { card_id: i64, channel_id: u64, message_id: u64, button: u64, label: String, who: PublicKey, answer: Option<String> },
    /// A channel became a forum, or an ordinary channel again. This and the next two: MIN_VERSION_FOR_FORUMS.
    ForumChanged { channel_id: u64, on: bool },
    /// Something changed in this post, or (`thread_id` 0) in the list of posts: ask again.
    PostChanged { channel_id: u64, thread_id: u64, closed: bool },
    /// A new answer in a post, to the people who wrote in it. `channel_id`: the forum.
    PostAnswered { channel_id: u64, message: MessageInfo },
    /// Somebody voted, in a poll with several answers or with names. MIN_VERSION_FOR_POLL_MORE.
    PollMoreUpdated { more: PollMore },
}

/// Whether an event may only be delivered to a connection that negotiated
/// [`MIN_CLIENT_VERSION_FOR_E2EE`] or higher.
///
/// Stated as an exhaustive `match` with no wildcard arm ON PURPOSE: adding a
/// variant to `ServerEvent` then fails to compile here, so a future v2-only
/// event cannot be silently classified as safe for v1 clients. Every shipped
/// (v1) variant answers `false` — v1 clients keep receiving exactly what they
/// received before.
/// The lowest protocol version whose app can read this event.
pub fn event_min_version(event: &ServerEvent) -> u32 {
    match event {
        ServerEvent::TrackEnabled { kind: TrackKind::Camera, .. }
        | ServerEvent::TrackDisabled { kind: TrackKind::Camera, .. }
        | ServerEvent::StreamKeyOffer { kind: TrackKind::Camera, .. }
        | ServerEvent::TrackActivityChanged { kind: TrackKind::Camera, .. } => MIN_VERSION_FOR_CAMERA,
        ServerEvent::GroupChanged { .. } | ServerEvent::GroupGone { .. } => MIN_VERSION_FOR_GROUPS,
        ServerEvent::CopyAsked { .. } | ServerEvent::CopyAnswered { .. } => MIN_VERSION_FOR_COPIES,
        ServerEvent::CallLetter { .. } => MIN_VERSION_FOR_DIRECT_CALLS,
        ServerEvent::OwnLetter { .. } => MIN_VERSION_FOR_OWN_LETTERS,
        ServerEvent::CopyDoors { .. } => MIN_VERSION_FOR_DOORS,
        ServerEvent::MessageRestored { .. } => MIN_VERSION_FOR_SAFETY,
        ServerEvent::CardUpdated { .. } => MIN_VERSION_FOR_HELPERS,
        ServerEvent::ButtonPressed { .. } => MIN_VERSION_FOR_BUTTONS,
        ServerEvent::ForumChanged { .. } | ServerEvent::PostChanged { .. } | ServerEvent::PostAnswered { .. } => MIN_VERSION_FOR_FORUMS,
        ServerEvent::PollMoreUpdated { .. } => MIN_VERSION_FOR_POLL_MORE,
        e if event_requires_v2(e) => MIN_CLIENT_VERSION_FOR_E2EE,
        _ => 1,
    }
}

pub fn event_requires_v2(event: &ServerEvent) -> bool {
    match event {
        ServerEvent::SealedMessage { .. }
        | ServerEvent::SealedMessageEdited { .. }
        | ServerEvent::MessageTombstoned { .. }
        | ServerEvent::MlsControlEvent { .. }
        | ServerEvent::ChannelCreatedV2 { .. }
        // Variants added after v1 shipped: an old client cannot decode them, so
        // they must be v2-only whatever they carry.
        | ServerEvent::MemberDataDeleted { .. }
        | ServerEvent::ReportCreated { .. }
        | ServerEvent::MessageRestored { .. }
        | ServerEvent::CardUpdated { .. }
        | ServerEvent::ButtonPressed { .. }
        | ServerEvent::ForumChanged { .. }
        | ServerEvent::PostChanged { .. }
        | ServerEvent::PostAnswered { .. }
        | ServerEvent::PollMoreUpdated { .. }
        | ServerEvent::GarbleChanged { .. }
        | ServerEvent::GroupChanged { .. }
        | ServerEvent::GroupGone { .. }
        | ServerEvent::AccountBackupOpened { .. }
        | ServerEvent::SessionUpdated { .. }
        | ServerEvent::SessionEnded { .. }
        | ServerEvent::CopyAsked { .. }
        | ServerEvent::CopyAnswered { .. }
        | ServerEvent::CallLetter { .. }
        | ServerEvent::OwnLetter { .. }
        | ServerEvent::CopyDoors { .. } => true,

        // Every shipped (v1) variant, listed rather than wildcarded. v1 clients
        // keep receiving exactly what they received before.
        ServerEvent::NewMessage { .. }
        | ServerEvent::MessageEdited { .. }
        | ServerEvent::MessageDeleted { .. }
        | ServerEvent::MessagePinned { .. }
        | ServerEvent::MessageUnpinned { .. }
        | ServerEvent::MemberJoined { .. }
        | ServerEvent::MemberLeft { .. }
        | ServerEvent::MemberBanned { .. }
        | ServerEvent::MemberUnbanned { .. }
        | ServerEvent::MemberTimeoutChanged { .. }
        | ServerEvent::MemberProfileUpdated { .. }
        | ServerEvent::MemberPresenceUpdated { .. }
        | ServerEvent::YouWereKicked
        | ServerEvent::YouWereBanned { .. }
        | ServerEvent::AuditEventCreated { .. }
        | ServerEvent::TypingStarted { .. }
        | ServerEvent::ChannelCreated { .. }
        | ServerEvent::ChannelUpdated { .. }
        | ServerEvent::ChannelDeleted { .. }
        | ServerEvent::CategoryCreated { .. }
        | ServerEvent::CategoryUpdated { .. }
        | ServerEvent::CategoryDeleted { .. }
        | ServerEvent::RoleCreated { .. }
        | ServerEvent::RoleUpdated { .. }
        | ServerEvent::RoleDeleted { .. }
        | ServerEvent::PermissionsChanged
        | ServerEvent::ReactionAdded { .. }
        | ServerEvent::ReactionRemoved { .. }
        | ServerEvent::DeletionRequested { .. }
        | ServerEvent::DeletionCancelled { .. }
        | ServerEvent::DeletionExecuted { .. }
        | ServerEvent::DmCreated { .. }
        | ServerEvent::MediaJoined { .. }
        | ServerEvent::MediaLeft { .. }
        | ServerEvent::StreamJoined { .. }
        | ServerEvent::StreamLeft { .. }
        | ServerEvent::TrackEnabled { .. }
        | ServerEvent::TrackDisabled { .. }
        | ServerEvent::TrackActivityChanged { .. }
        | ServerEvent::StreamStateChanged { .. }
        | ServerEvent::StreamCallIncoming { .. }
        | ServerEvent::StreamCallEnded { .. }
        | ServerEvent::StreamKeyOffer { .. }
        | ServerEvent::MembershipChanged { .. }
        | ServerEvent::AttachmentRedacted { .. }
        | ServerEvent::PollUpdated { .. }
        | ServerEvent::GiveawayUpdated { .. }
        | ServerEvent::EventUpdated { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec;
    use farder_crypto::identity::Keypair;


    /// The M2 append-only rule, ENFORCED rather than asserted.
    ///
    /// These literals were captured from the shipped protocol BEFORE the Rung-2
    /// additions and verified byte-for-byte against it. A future change that
    /// renames a shipped variant, or adds/removes/reorders a field of one, moves
    /// these bytes and fails here — which is the whole point, because every such
    /// change silently breaks every deployed client's decode of the frame.
    ///
    /// What the bytes show (this is the real wire rule, measured not assumed):
    ///
    /// * `GetServerInfo` is `[173, b"GetServerInfo"]` — a bare fixstr. A unit
    ///   variant is its NAME, so variant ORDER is irrelevant and adding variants
    ///   anywhere is safe.
    /// * `MessageSent { id, timestamp }` is a 1-entry map from the name to
    ///   `[4, 5]` — a POSITIONAL ARRAY of the fields. So a struct's field list is
    ///   the fragile part, not the enum's variant list. That is exactly why
    ///   `ChannelInfoV2`/`MessageInfoV2` are new structs instead of new fields on
    ///   `ChannelInfo`/`MessageInfo`.
    #[test]
    fn existing_variants_are_byte_stable_after_the_additions() {
        // These pin the OLD positional bytes (`rmp_serde::to_vec`) that deployed
        // peers emit; `codec::decode` must keep reading them. The live encoder is
        // `codec::encode` (named maps) and is covered by the compat tests below.
        let cases: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
            (
                "ServerRequest::GetServerInfo",
                rmp_serde::to_vec(&ServerRequest::GetServerInfo).unwrap(),
                vec![173, 71, 101, 116, 83, 101, 114, 118, 101, 114, 73, 110, 102, 111],
            ),
            (
                "ServerRequest::FetchHistory",
                rmp_serde::to_vec(&ServerRequest::FetchHistory {
                    channel_id: 7,
                    before_id: None,
                    limit: 50,
                })
                .unwrap(),
                vec![129, 172, 70, 101, 116, 99, 104, 72, 105, 115, 116, 111, 114, 121, 147, 7, 192, 50],
            ),
            (
                "ServerRequest::EditEvent (the last shipped variant)",
                rmp_serde::to_vec(&ServerRequest::EditEvent {
                    event_id: 3,
                    title: "t".to_string(),
                    description: None,
                    location: None,
                    starts_at: 9,
                    remind_lead: None,
                })
                .unwrap(),
                vec![129, 169, 69, 100, 105, 116, 69, 118, 101, 110, 116, 150, 3, 161, 116, 192, 192, 9, 192],
            ),
            (
                "ServerResponse::Ok",
                rmp_serde::to_vec(&ServerResponse::Ok).unwrap(),
                vec![162, 79, 107],
            ),
            (
                "ServerResponse::MessageSent",
                rmp_serde::to_vec(&ServerResponse::MessageSent { id: 4, timestamp: 5 }).unwrap(),
                vec![129, 171, 77, 101, 115, 115, 97, 103, 101, 83, 101, 110, 116, 146, 4, 5],
            ),
            (
                "ServerResponse::Notice",
                rmp_serde::to_vec(&ServerResponse::Notice { text: "n".to_string() }).unwrap(),
                vec![129, 166, 78, 111, 116, 105, 99, 101, 145, 161, 110],
            ),
            (
                "ServerEvent::MessageDeleted",
                rmp_serde::to_vec(&ServerEvent::MessageDeleted { message_id: 1, channel_id: 2 })
                    .unwrap(),
                vec![129, 174, 77, 101, 115, 115, 97, 103, 101, 68, 101, 108, 101, 116, 101, 100, 146, 1, 2],
            ),
        ];
        for (label, actual, expected) in cases {
            assert_eq!(actual, expected, "{label} changed on the wire");
        }
    }

    /// Every v2-only event is classified as such, and no shipped one is.
    ///
    /// The companion to the byte-stability test: that one pins what a v1 client
    /// CAN decode, this one pins what it is never sent.
    #[test]
    fn v2_only_events_are_classified_and_shipped_events_are_not() {
        assert!(event_requires_v2(&ServerEvent::MessageTombstoned {
            channel_id: 1,
            message_id: 2
        }));
        assert!(event_requires_v2(&ServerEvent::MlsControlEvent {
            channel_id: None,
            event_hash: "h".to_string(),
            payload_type: "MlsCommit".to_string(),
        }));
        assert!(!event_requires_v2(&ServerEvent::MessageDeleted {
            message_id: 1,
            channel_id: 2
        }));
        assert!(!event_requires_v2(&ServerEvent::MembershipChanged {
            public_key: Keypair::generate().public_key()
        }));
    }

    /// The two Task-9 additions round-trip through `codec` and — because they are
    /// NEW variants, not fields added to a shipped struct — leave every shipped
    /// variant's bytes untouched (pinned by the byte-stability test above).
    #[test]
    fn fetch_mls_control_variants_roundtrip() {
        let req = ServerRequest::FetchMlsControl { channel_id: 42, since_accept_seq: 7 };
        let req_bytes = codec::encode(&req).unwrap();
        match codec::decode::<ServerRequest>(&req_bytes).unwrap() {
            ServerRequest::FetchMlsControl { channel_id, since_accept_seq } => {
                assert_eq!(channel_id, 42);
                assert_eq!(since_accept_seq, 7);
            }
            other => panic!("wrong request variant: {other:?}"),
        }

        let resp = ServerResponse::MlsControl {
            events: vec![vec![1, 2, 3], vec![4, 5]],
            next_accept_seq: 99,
            more: true,
        };
        let resp_bytes = codec::encode(&resp).unwrap();
        match codec::decode::<ServerResponse>(&resp_bytes).unwrap() {
            ServerResponse::MlsControl { events, next_accept_seq, more } => {
                assert_eq!(events, vec![vec![1, 2, 3], vec![4, 5]]);
                assert_eq!(next_accept_seq, 99);
                assert!(more);
            }
            other => panic!("wrong response variant: {other:?}"),
        }
    }

    /// The Task-10 additions (`FetchDeviceCerts` / `DeviceCerts`) round-trip
    /// through `codec` and — being NEW variants — leave every shipped
    /// variant's bytes untouched (pinned by the byte-stability test above).
    #[test]
    fn fetch_device_certs_variants_roundtrip() {
        let kp = Keypair::generate();
        let req = ServerRequest::FetchDeviceCerts { identity: kp.public_key() };
        let req_bytes = codec::encode(&req).unwrap();
        match codec::decode::<ServerRequest>(&req_bytes).unwrap() {
            ServerRequest::FetchDeviceCerts { identity } => {
                assert_eq!(identity, kp.public_key());
            }
            other => panic!("wrong request variant: {other:?}"),
        }

        let resp = ServerResponse::DeviceCerts {
            events: vec![vec![1, 2, 3], vec![4, 5]],
        };
        let resp_bytes = codec::encode(&resp).unwrap();
        match codec::decode::<ServerResponse>(&resp_bytes).unwrap() {
            ServerResponse::DeviceCerts { events } => {
                assert_eq!(events, vec![vec![1, 2, 3], vec![4, 5]]);
            }
            other => panic!("wrong response variant: {other:?}"),
        }
    }

    #[test]
    fn test_invite_preview_frames_roundtrip() {
        let f = ClientFrame::GetInvitePreview { code: "AbCd1234".to_string() };
        let bytes = codec::encode(&f).unwrap();
        match codec::decode::<ClientFrame>(&bytes).unwrap() {
            ClientFrame::GetInvitePreview { code } => assert_eq!(code, "AbCd1234"),
            other => panic!("wrong variant: {other:?}"),
        }

        let f = ServerFrame::InvitePreview { server_name: "The Spot".into(), member_count: 12, online_count: 3 };
        let bytes = codec::encode(&f).unwrap();
        match codec::decode::<ServerFrame>(&bytes).unwrap() {
            ServerFrame::InvitePreview { server_name, member_count, online_count } => {
                assert_eq!(server_name, "The Spot");
                assert_eq!(member_count, 12);
                assert_eq!(online_count, 3);
            }
            other => panic!("wrong variant: {other:?}"),
        }

        let f = ServerFrame::InvitePreviewError { reason: "invalid".into() };
        let bytes = codec::encode(&f).unwrap();
        assert!(matches!(codec::decode::<ServerFrame>(&bytes).unwrap(), ServerFrame::InvitePreviewError { .. }));
    }

    #[test]
    fn test_roundtrip_client_frame_authenticate() {
        let kp = Keypair::generate();
        let frame = ClientFrame::Authenticate {
            public_key: kp.public_key(),
            signed_challenge: vec![1, 2, 3],
            invite_code: Some("abc123".to_string()),
            setup_token: None,
        };
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ClientFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ClientFrame::Authenticate { public_key, invite_code, .. } => {
                assert_eq!(public_key, kp.public_key());
                assert_eq!(invite_code, Some("abc123".to_string()));
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn test_roundtrip_client_frame_request() {
        let frame = ClientFrame::Request {
            id: 42,
            body: ServerRequest::SendMessage {
                channel_id: 1,
                content: "hello".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
        };
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ClientFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ClientFrame::Request { id, body } => {
                assert_eq!(id, 42);
                match body {
                    ServerRequest::SendMessage { channel_id, content, reply_to, attachment_ids } => {
                        assert_eq!(channel_id, 1);
                        assert_eq!(content, "hello");
                        assert!(reply_to.is_none());
                        assert!(attachment_ids.is_empty());
                    }
                    _ => panic!("wrong request variant"),
                }
            }
            _ => panic!("wrong frame variant"),
        }
    }

    #[test]
    fn test_roundtrip_server_frame_challenge() {
        let nonce = [42u8; 32];
        let frame = ServerFrame::Challenge { nonce };
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ServerFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ServerFrame::Challenge { nonce: n } => assert_eq!(n, nonce),
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn test_roundtrip_server_frame_response() {
        let kp = Keypair::generate();
        let msg = MessageInfo {
            id: 1,
            channel_id: 5,
            author: kp.public_key(),
            content: "test message".to_string(),
            timestamp: 1000,
            edited_at: None,
            reply_to: None,
            pinned: false,
            attachments: vec![],
            reactions: vec![],
            thread_id: None,
            thread_message_count: None,
            author_name_override: None,
            author_badge: None,
            widget: None,
            garble: None,
            event_hash: None,
        };
        let frame = ServerFrame::Response {
            request_id: 7,
            body: ServerResponse::History { messages: vec![msg.clone()] },
        };
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ServerFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ServerFrame::Response { request_id, body } => {
                assert_eq!(request_id, 7);
                match body {
                    ServerResponse::History { messages } => {
                        assert_eq!(messages.len(), 1);
                        assert_eq!(messages[0].content, "test message");
                    }
                    _ => panic!("wrong response variant"),
                }
            }
            _ => panic!("wrong frame variant"),
        }
    }

    #[test]
    fn test_roundtrip_server_event() {
        let kp = Keypair::generate();
        let event = ServerEvent::NewMessage {
            message: MessageInfo {
                id: 99,
                channel_id: 3,
                author: kp.public_key(),
                content: "event msg".to_string(),
                timestamp: 2000,
                edited_at: Some(2001),
                reply_to: Some(50),
                pinned: true,
                attachments: vec![],
                reactions: vec![],
                thread_id: None,
                thread_message_count: None,
                author_name_override: None,
                author_badge: None,
                widget: None,
                garble: None,
            event_hash: None,
            },
        };
        let frame = ServerFrame::Event(event);
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ServerFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ServerFrame::Event(ServerEvent::NewMessage { message }) => {
                assert_eq!(message.id, 99);
                assert_eq!(message.edited_at, Some(2001));
                assert_eq!(message.reply_to, Some(50));
                assert!(message.pinned);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn test_roundtrip_all_request_variants() {
        let kp = Keypair::generate();
        let requests = vec![
            ServerRequest::Subscribe { channel_ids: vec![1, 2, 3] },
            ServerRequest::SendMessage { channel_id: 1, content: "hi".into(), reply_to: Some(5), attachment_ids: vec![] },
            ServerRequest::EditMessage { message_id: 10, new_content: "edited".into() },
            ServerRequest::DeleteMessage { message_id: 10 },
            ServerRequest::FetchHistory { channel_id: 1, before_id: Some(100), limit: 50 },
            ServerRequest::PinMessage { message_id: 10 },
            ServerRequest::UnpinMessage { message_id: 10 },
            ServerRequest::Search { query: "hello".into(), channel_id: Some(1), limit: 20 },
            ServerRequest::Typing { channel_id: 1 },
            ServerRequest::CreateChannel { name: "general".into(), channel_type: ChannelType::Text, category_id: None, position: Some(0) },
            ServerRequest::UpdateChannel { channel_id: 1, name: Some("renamed".into()), topic: None, nsfw: None, slow_mode_secs: None, retention_secs: None, category_id: None, position: None },
            ServerRequest::DeleteChannel { channel_id: 1 },
            ServerRequest::CreateCategory { name: "General".into(), position: Some(0) },
            ServerRequest::UpdateCategory { category_id: 1, name: Some("Renamed".into()), position: None },
            ServerRequest::DeleteCategory { category_id: 1 },
            ServerRequest::CreateRole { name: "Mod".into(), permissions: 0xFF, color: Some("#00FF00".into()), position: Some(2), hoist: None },
            ServerRequest::UpdateRole { role_id: 1, name: None, permissions: Some(0xFFFF), color: None, position: None, hoist: None },
            ServerRequest::DeleteRole { role_id: 1 },
            ServerRequest::AssignRole { member_key: kp.public_key(), role_id: 1 },
            ServerRequest::RemoveRole { member_key: kp.public_key(), role_id: 1 },
            ServerRequest::KickMember { member_key: kp.public_key() },
            ServerRequest::BanMember { member_key: kp.public_key(), reason: Some("spam".into()) },
            ServerRequest::UnbanMember { member_key: kp.public_key() },
            ServerRequest::TimeoutMember { member_key: kp.public_key(), until_ms: 9999, reason: Some("test".into()) },
            ServerRequest::RemoveTimeout { member_key: kp.public_key() },
            ServerRequest::ListAuditEvents { before_id: Some(100), limit: 50 },
            ServerRequest::ListBanned,
            ServerRequest::CreateInvite { max_uses: Some(10), expires_in_secs: Some(3600), target_channel: Some(1) },
            ServerRequest::GetServerInfo,
            ServerRequest::GetMembers,
            ServerRequest::SetChannelOverride { channel_id: 1, role_id: 2, allow: 0x03, deny: 0x04 },
            ServerRequest::SetCategoryOverride { category_id: 1, role_id: 2, allow: 0x03, deny: 0x04 },
            ServerRequest::CreateThread { message_id: 1, name: Some("thread".into()) },
            ServerRequest::AddReaction { message_id: 1, emoji: "👍".into(), file_id: None },
            ServerRequest::RemoveReaction { message_id: 1, emoji: "👍".into(), file_id: None },
            ServerRequest::RequestDeletion,
            ServerRequest::CancelDeletion,
            ServerRequest::GetDeletionStatus,
            ServerRequest::FetchUrl { url: "https://example.com/img.png".into(), channel_id: 1 },
            ServerRequest::OpenDm { target_key: kp.public_key() },
            ServerRequest::ListDms,
            ServerRequest::BlockUser { target_key: kp.public_key() },
            ServerRequest::UnblockUser { target_key: kp.public_key() },
            ServerRequest::JoinStream { channel_id: 7 },
            ServerRequest::LeaveStream,
            ServerRequest::EnableTrack { kind: TrackKind::Audio },
            ServerRequest::DisableTrack { kind: TrackKind::Video },
            ServerRequest::SetDeafen { deafened: true },
            ServerRequest::SetMute { muted: true },
            ServerRequest::OfferStreamKey {
                kind: TrackKind::Audio,
                wrapped_keys: vec![(kp.public_key(), vec![1, 2, 3, 4])],
            },
            ServerRequest::JoinChannelMedia { channel_id: 7 },
            ServerRequest::LeaveChannelMedia { channel_id: 7 },
            ServerRequest::GetMediaState { channel_id: 7 },
            ServerRequest::AddBotAlert { bot_public_key: kp.public_key(), metric: "price_usd".into(), comparator: "above".into(), threshold: 70000.0 },
            ServerRequest::RemoveBotAlert { alert_id: 1 },
            ServerRequest::ListBotAlerts { bot_public_key: kp.public_key() },
            ServerRequest::SubscribeBot { bot_public_key: kp.public_key() },
            ServerRequest::UnsubscribeBot { bot_public_key: kp.public_key() },
            ServerRequest::ListMySubscriptions,
            ServerRequest::ListBlocked,
            ServerRequest::ReportMessage {
                channel_id: 3, message_id: 9, event_hash: Some("ab".repeat(32)),
                reason: "spam".into(), evidence: Some("the text they sent".into()),
            },
            ServerRequest::ListReports { before_id: None, limit: 50 },
            ServerRequest::ResolveReport { id: 1, outcome: "deleted".into() },
        ];
        for req in requests {
            let frame = ClientFrame::Request { id: 1, body: req };
            let bytes = codec::encode(&frame).unwrap();
            let _decoded: ClientFrame = codec::decode(&bytes).unwrap();
        }

        let events = vec![
            ServerEvent::MediaJoined { channel_id: 1, public_key: kp.public_key(), display_name: "alice".into() },
            ServerEvent::MediaLeft   { channel_id: 1, public_key: kp.public_key() },
            ServerEvent::StreamJoined {
                channel_id: 1,
                public_key: kp.public_key(),
                display_name: "alice".into(),
                session_id: [9u8; 16],
                active_tracks: vec![TrackKind::Audio],
                muted: false,
                deafened: false,
            },
            ServerEvent::StreamLeft { channel_id: 1, session_id: [9u8; 16] },
            ServerEvent::TrackEnabled  { channel_id: 1, session_id: [9u8; 16], kind: TrackKind::Audio },
            ServerEvent::TrackDisabled { channel_id: 1, session_id: [9u8; 16], kind: TrackKind::Video },
            ServerEvent::TrackActivityChanged {
                channel_id: 1, session_id: [9u8; 16], kind: TrackKind::Audio, active: true,
            },
            ServerEvent::StreamCallIncoming {
                channel_id: 1, caller: kp.public_key(), caller_name: "alice".into(),
            },
            ServerEvent::StreamCallEnded { channel_id: 1 },
            ServerEvent::StreamKeyOffer {
                channel_id: 1,
                sender: kp.public_key(),
                session_id: [9u8; 16],
                kind: TrackKind::Audio,
                wrapped_key: vec![10, 11, 12],
            },
        ];
        for ev in events {
            let frame = ServerFrame::Event(ev);
            let bytes = codec::encode(&frame).unwrap();
            let _decoded: ServerFrame = codec::decode(&bytes).unwrap();
        }
    }

    #[test]
    fn test_roundtrip_relay_stream_role() {
        let p = RelayStreamRole::Primary;
        let back: RelayStreamRole = codec::decode(&codec::encode(&p).unwrap()).unwrap();
        assert!(matches!(back, RelayStreamRole::Primary));

        let s = RelayStreamRole::Session { token: vec![1u8, 2, 3] };
        let back: RelayStreamRole = codec::decode(&codec::encode(&s).unwrap()).unwrap();
        match back {
            RelayStreamRole::Session { token } => assert_eq!(token, vec![1u8, 2, 3]),
            other => panic!("expected Session, got {other:?}"),
        }
    }

    #[test]
    fn test_roundtrip_upload_request() {
        let req = UploadRequest {
            channel_id: 42,
            file_name: "photo.png".to_string(),
            file_size: 1024,
            hash: "abc123".to_string(),
            mime_type: "image/png".to_string(),
            width: Some(800),
            height: Some(600),
            duration_secs: None,
        };
        let bytes = codec::encode(&req).unwrap();
        let decoded: UploadRequest = codec::decode(&bytes).unwrap();
        assert_eq!(decoded.channel_id, 42);
        assert_eq!(decoded.file_name, "photo.png");
        assert_eq!(decoded.width, Some(800));
        assert!(decoded.duration_secs.is_none());
    }

    #[test]
    fn test_roundtrip_upload_response() {
        let variants = vec![
            UploadResponse::Ready,
            UploadResponse::Complete { file_id: 99 },
            UploadResponse::Error { reason: "too large".to_string() },
        ];
        for variant in variants {
            let bytes = codec::encode(&variant).unwrap();
            let _decoded: UploadResponse = codec::decode(&bytes).unwrap();
        }
        let complete = UploadResponse::Complete { file_id: 99 };
        let bytes = codec::encode(&complete).unwrap();
        let decoded: UploadResponse = codec::decode(&bytes).unwrap();
        match decoded {
            UploadResponse::Complete { file_id } => assert_eq!(file_id, 99),
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn test_roundtrip_download_request() {
        let req = DownloadRequest { file_id: 7 };
        let bytes = codec::encode(&req).unwrap();
        let decoded: DownloadRequest = codec::decode(&bytes).unwrap();
        assert_eq!(decoded.file_id, 7);
    }

    #[test]
    fn test_roundtrip_reaction_group() {
        let rg = ReactionGroup {
            emoji: "👍".to_string(),
            count: 5,
            me: true,
            file_id: None,
        };
        let bytes = codec::encode(&rg).unwrap();
        let decoded: ReactionGroup = codec::decode(&bytes).unwrap();
        assert_eq!(decoded.emoji, "👍");
        assert_eq!(decoded.count, 5);
        assert!(decoded.me);
    }

    #[test]
    fn test_roundtrip_create_thread() {
        let frame = ClientFrame::Request {
            id: 99,
            body: ServerRequest::CreateThread {
                message_id: 42,
                name: Some("my thread".to_string()),
            },
        };
        let bytes = codec::encode(&frame).unwrap();
        let decoded: ClientFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ClientFrame::Request { id, body } => {
                assert_eq!(id, 99);
                match body {
                    ServerRequest::CreateThread { message_id, name } => {
                        assert_eq!(message_id, 42);
                        assert_eq!(name, Some("my thread".to_string()));
                    }
                    _ => panic!("wrong request variant"),
                }
            }
            _ => panic!("wrong frame variant"),
        }
    }

    #[test]
    fn presence_roundtrips() {
        let p = Presence { kind: PresenceKind::Music, details: "Song".into(), state: Some("Artist".into()) };
        let bytes = codec::encode(&p).unwrap();
        let back: Presence = codec::decode(&bytes).unwrap();
        assert_eq!(p, back);
        // None clears
        let req = ServerRequest::UpdatePresence { presence: None, availability: None };
        let b = codec::encode(&req).unwrap();
        let _back: ServerRequest = codec::decode(&b).unwrap();
    }

    /// Clients and servers from before `availability` must go on understanding each other's presence.
    #[test]
    fn availability_can_be_missing_and_can_be_unknown() {
        #[derive(Serialize, Deserialize, Debug)]
        enum OldRequest { UpdatePresence { presence: Option<Presence> } }
        #[derive(Serialize, Deserialize, Debug)]
        enum OldEvent { MemberPresenceUpdated { public_key: PublicKey, presence: Option<Presence> } }
        let song = Some(Presence { kind: PresenceKind::Music, details: "Song".into(), state: None });
        let key = farder_crypto::identity::Keypair::generate().public_key();
        let old = codec::encode(&OldRequest::UpdatePresence { presence: song.clone() }).unwrap();
        assert!(matches!(codec::decode::<ServerRequest>(&old).unwrap(), ServerRequest::UpdatePresence { availability: None, presence: Some(_) }));
        let new = codec::encode(&ServerRequest::UpdatePresence { presence: song.clone(), availability: Some("busy".into()) }).unwrap();
        let OldRequest::UpdatePresence { presence } = codec::decode(&new).unwrap();
        assert_eq!(presence, song);
        let new = codec::encode(&ServerEvent::MemberPresenceUpdated { public_key: key, presence: song.clone(), availability: Some("away".into()) }).unwrap();
        let OldEvent::MemberPresenceUpdated { presence, .. } = codec::decode(&new).unwrap();
        assert_eq!(presence, song);
    }

    #[test]
    fn test_roundtrip_deletion_status() {
        let status = DeletionStatus {
            pending: true,
            requested_at: Some(1_000_000),
            expires_at: Some(1_000_000 + 72 * 3600),
        };
        let bytes = codec::encode(&status).unwrap();
        let decoded: DeletionStatus = codec::decode(&bytes).unwrap();
        assert_eq!(decoded, status);

        // Also test the non-pending variant.
        let status_none = DeletionStatus {
            pending: false,
            requested_at: None,
            expires_at: None,
        };
        let bytes2 = codec::encode(&status_none).unwrap();
        let decoded2: DeletionStatus = codec::decode(&bytes2).unwrap();
        assert_eq!(decoded2, status_none);
    }

    #[test]
    fn test_profile_protocol_roundtrip() {
        let kp = farder_crypto::identity::Keypair::generate();
        let req = ClientFrame::Request {
            id: 7,
            body: ServerRequest::UpdateProfile { profile: vec![1, 2, 3] },
        };
        let bytes = codec::encode(&req).unwrap();
        let decoded: ClientFrame = codec::decode(&bytes).unwrap();
        match decoded {
            ClientFrame::Request { id: 7, body: ServerRequest::UpdateProfile { profile } } => {
                assert_eq!(profile, vec![1, 2, 3]);
            }
            other => panic!("unexpected decode: {:?}", other),
        }

        let ev = ServerFrame::Event(ServerEvent::MemberProfileUpdated {
            public_key: kp.public_key(),
            profile_hash: Some("ab".repeat(32)),
        });
        let bytes = codec::encode(&ev).unwrap();
        let decoded: ServerFrame = codec::decode(&bytes).unwrap();
        let expected_hash = "ab".repeat(32);
        match decoded {
            ServerFrame::Event(ServerEvent::MemberProfileUpdated { public_key, profile_hash }) => {
                assert_eq!(public_key, kp.public_key());
                assert_eq!(profile_hash.as_deref(), Some(expected_hash.as_str()));
            }
            other => panic!("unexpected decode: {:?}", other),
        }

        let resp = ServerResponse::MemberProfile { member_key: kp.public_key(), profile: None };
        let bytes = codec::encode(&resp).unwrap();
        let decoded: ServerResponse = codec::decode(&bytes).unwrap();
        match decoded {
            ServerResponse::MemberProfile { member_key, profile } => {
                assert_eq!(member_key, kp.public_key());
                assert!(profile.is_none());
            }
            other => panic!("unexpected decode: {:?}", other),
        }
    }

    #[test]
    fn test_roundtrip_message_info_with_attachments() {
        let kp = Keypair::generate();
        let msg = MessageInfo {
            id: 10,
            channel_id: 1,
            author: kp.public_key(),
            content: "check out this file".to_string(),
            timestamp: 5000,
            edited_at: None,
            reply_to: None,
            pinned: false,
            attachments: vec![
                AttachmentInfo {
                    id: 1,
                    file_id: 42,
                    name: "document.pdf".to_string(),
                    size: 2048,
                    mime_type: "application/pdf".to_string(),
                    width: None,
                    height: None,
                    duration_secs: None,
                    content_hash: String::new(),
                    redacted_by_moderator: None,
                },
            ],
            reactions: vec![],
            thread_id: None,
            thread_message_count: None,
            author_name_override: None,
            author_badge: None,
            widget: None,
            garble: None,
            event_hash: None,
        };
        let bytes = codec::encode(&msg).unwrap();
        let decoded: MessageInfo = codec::decode(&bytes).unwrap();
        assert_eq!(decoded.id, 10);
        assert_eq!(decoded.attachments.len(), 1);
        assert_eq!(decoded.attachments[0].file_id, 42);
        assert_eq!(decoded.attachments[0].name, "document.pdf");
    }

    // ---- real-codec compatibility (named-map encoding; see docs/modules/protocol.md) ----

    fn sample_message(content: &str) -> MessageInfo {
        MessageInfo {
            id: 1,
            channel_id: 2,
            author: Keypair::generate().public_key(),
            content: content.to_string(),
            timestamp: 3,
            edited_at: None,
            reply_to: None,
            pinned: false,
            attachments: vec![],
            reactions: vec![],
            thread_id: None,
            thread_message_count: None,
            author_name_override: None,
            author_badge: None,
            widget: Some("w".to_string()),
            garble: None,
            event_hash: None,
        }
    }

    /// `MessageInfo` as it was before `widget` and `garble` were appended.
    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct OldMessageInfo {
        id: u64,
        channel_id: u64,
        author: farder_crypto::identity::PublicKey,
        content: String,
        timestamp: u64,
        edited_at: Option<u64>,
        reply_to: Option<u64>,
        pinned: bool,
        attachments: Vec<AttachmentInfo>,
        reactions: Vec<ReactionGroup>,
        thread_id: Option<u64>,
        thread_message_count: Option<u32>,
        #[serde(default)]
        author_name_override: Option<String>,
        #[serde(default)]
        author_badge: Option<String>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    enum OldEvent {
        NewMessage { message: OldMessageInfo },
    }

    #[test]
    fn old_positional_bytes_decode_into_current_message_info() {
        let m = sample_message("old");
        let old = OldMessageInfo {
            id: m.id, channel_id: m.channel_id, author: m.author.clone(), content: m.content.clone(),
            timestamp: m.timestamp, edited_at: None, reply_to: None, pinned: false,
            attachments: vec![], reactions: vec![], thread_id: None, thread_message_count: None,
            author_name_override: None, author_badge: None,
        };
        let bytes = rmp_serde::to_vec(&old).unwrap(); // what a deployed peer sent
        let back: MessageInfo = codec::decode(&bytes).unwrap();
        assert_eq!(back.content, "old");
        assert_eq!(back.widget, None);
        assert_eq!(back.garble, None);
    }

    #[test]
    fn current_encoder_output_decodes_into_older_message_info() {
        let m = sample_message("new");
        let bytes = codec::encode(&m).unwrap();
        let old: OldMessageInfo = codec::decode(&bytes).unwrap();
        assert_eq!(old.content, "new");
        assert_eq!(old.id, 1);
    }

    #[test]
    fn message_info_crosses_server_event_and_frame_both_ways() {
        let m = sample_message("framed");
        // New encoder -> old reader, through an enum variant.
        let bytes = codec::encode(&ServerEvent::NewMessage { message: m.clone() }).unwrap();
        let OldEvent::NewMessage { message } = codec::decode(&bytes).unwrap();
        assert_eq!(message.content, "framed");
        // ...and through the full ServerFrame.
        let frame = codec::encode(&ServerFrame::Event(ServerEvent::NewMessage { message: m })).unwrap();
        let ServerFrame::Event(ServerEvent::NewMessage { message }) = codec::decode(&frame).unwrap() else { panic!() };
        assert_eq!(message.widget.as_deref(), Some("w"));
        // Old positional event -> current reader.
        let old = OldEvent::NewMessage { message: OldMessageInfo {
            id: 9, channel_id: 2, author: Keypair::generate().public_key(), content: "o".into(),
            timestamp: 1, edited_at: None, reply_to: None, pinned: false, attachments: vec![],
            reactions: vec![], thread_id: None, thread_message_count: None,
            author_name_override: None, author_badge: None } };
        let ServerEvent::NewMessage { message } = codec::decode(&rmp_serde::to_vec(&old).unwrap()).unwrap() else { panic!() };
        assert_eq!((message.id, message.widget, message.garble), (9, None, None));
    }

    /// Named maps are bigger than positional arrays; confirm a worst-case history
    /// page still sits far under the 16 MiB frame cap (server + client connection.rs).
    #[test]
    fn named_history_page_fits_the_frame_cap() {
        let mut m = sample_message(&"x".repeat(4000));
        m.attachments = vec![];
        let page = ServerFrame::Response { request_id: 1, body: ServerResponse::History { messages: vec![m; 100] } };
        let named = codec::encode(&page).unwrap().len();
        let positional = rmp_serde::to_vec(&page).unwrap().len();
        eprintln!("100x4000-char history page: named={named} positional={positional}");
        assert!(named < 16 * 1024 * 1024 / 8, "named page is {named} bytes");
    }
}
