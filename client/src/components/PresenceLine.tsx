import { formatPresence } from "../lib/presence";
import type { Presence } from "../lib/types";
import Icon from "./Icon";

export default function PresenceLine({ presence }: { presence: Presence }) {
  return <>{presence.kind !== "Ticker" && <Icon name={presence.kind === "Music" ? "music" : "game"} />}{formatPresence(presence)}</>;
}
