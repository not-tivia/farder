import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import MemberAvatar from "./MemberAvatar";
import type { BuddyEntry } from "../lib/buddy";

const seen = new Map<string, string | null>();

/** Somebody from a chat service: their picture there, as far as the service's page showed it to Farder. */
function WebFace({ service, person, picture, name, className }: { service: string; person: string; picture: string; name: string; className: string }) {
  const [src, setSrc] = useState<string | null>(() => seen.get(picture) ?? null);
  useEffect(() => {
    let gone = false;
    const known = seen.get(picture);
    setSrc(known ?? null);
    if (known === undefined) api.webPicture(service, person).then((p) => { if (seen.size > 500) seen.clear(); seen.set(picture, p); if (!gone) setSrc(p); }).catch(() => { /* the letter stays; the next time the list opens it is tried again */ });
    return () => { gone = true; };
  }, [service, person, picture]);
  return <MemberAvatar serverId="" name={name} className={className} picture={src} />;
}

/** The picture in front of a row of the buddy list: the same one the rest of Farder shows for them, or their letter. */
export default function Face({ entry, className }: { entry: BuddyEntry; className: string }) {
  if (entry.web?.person && entry.web.picture) return <WebFace service={entry.web.service} person={entry.web.person} picture={entry.web.picture} name={entry.label} className={className} />;
  return <MemberAvatar serverId={entry.server_id} publicKey={entry.who?.key} profileHash={entry.who?.profile} name={entry.label} className={className} />;
}
