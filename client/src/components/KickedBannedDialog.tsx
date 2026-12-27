import Dialog from "./Dialog";

interface Props {
  kind: "kick" | "ban" | "session";
  serverName: string;
  reason: string | null;
  onClose: () => void;
}

export default function KickedBannedDialog({ kind, serverName, reason, onClose }: Props) {
  const verb = kind === "kick" ? "kicked from" : "banned from";
  return (
    <Dialog title={kind === "session" ? `The session in ${serverName} has ended` : `You were ${verb} ${serverName}`} width={400} zIndex={3000}>
        <p>{kind === "session" ? "You joined it as a temporary guest. To come back, ask for a new link." : "You can go on using your other servers."}</p>
        {reason && (
          <p style={{ fontSize: 12, color: "var(--xp-text-muted, #666)" }}>
            Reason: {reason}
          </p>
        )}
        <div className="connect-actions"><button className="xp-button" onClick={onClose}>OK</button></div>
    </Dialog>
  );
}
