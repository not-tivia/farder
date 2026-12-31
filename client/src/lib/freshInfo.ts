// A server's channels, categories and roles are loaded as one picture, and changes arrive as messages of their own. A channel
// made WHILE the picture is under way is not in it, and the picture then replaced the list the message had just added it to.
// So: whoever hears a change says so here, and a picture during which something changed is taken again.

/** The messages that change what the picture shows. */
export const PICTURE_EVENTS = ["channel_created", "channel_created_v2", "channel_deleted", "channel_updated", "category_created", "category_deleted", "category_updated", "role_created", "role_deleted", "role_updated"].map((n) => `server:${n}`);

/** The messages that change what the list of members shows: who is here, what they do, whether they are away or busy. */
export const MEMBER_EVENTS = ["member_joined", "member_left", "member_presence_updated", "member_profile_updated", "member_timeout_changed"].map((n) => `server:${n}`);
export const membersKey = (serverId: string): string => `${serverId} members`;

const changes = new Map<string, number>();
export function noteChange(serverId: string): void { changes.set(serverId, (changes.get(serverId) ?? 0) + 1); }

export async function loadFresh<T>(serverId: string, load: () => Promise<T>): Promise<T> {
  for (let n = 1; ; n++) {
    const before = changes.get(serverId);
    const picture = await load();
    // Somewhere that changes all the time, the fifth is good enough.
    if (changes.get(serverId) === before || n >= 5) return picture;
  }
}
