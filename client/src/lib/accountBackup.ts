import type { AccountBackupWarning } from "./tauri-bridge";

/** What a warning about the locked copy of the account means, and what to do. */
export function backupWarningText(w: AccountBackupWarning, server: string, openedAt?: number | null): string {
  const when = openedAt ? ` on ${new Date(openedAt * 1000).toLocaleString()}` : "";
  switch (w) {
    case "opened": return `Somebody used your authenticator code to get the locked copy of your account from ${server}${when}. If that was not you: they still need your six words, but make a new setup now, and if they may have the words too, your account is no longer only yours.`;
    case "missing": return `${server} no longer keeps the locked copy of your account, so your authenticator app cannot bring it back. Set it up again.`;
    case "changed": return `The locked copy of your account on ${server} was replaced, and not from this computer. If that was not you, set it up again.`;
  }
}
