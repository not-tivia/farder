import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { PHONE } from "../lib/system";
import { useAccounts } from "../lib/accounts";

/** The other accounts as plain buttons, for the screens that have no account menu (the PIN screen, "no servers yet"). */
export default function AccountPicker({ canAdd = false }: { canAdd?: boolean }) {
  const all = useAccounts();
  const [error, setError] = useState<string | null>(null);
  const others = all?.accounts.filter((a) => !a.current) ?? [];
  // Changing accounts closes Farder and opens it again, which an app on a phone cannot do.
  if (PHONE || !all || (!others.length && !canAdd)) return null;
  const go = (id: string | null) => { setError(null); api.switchAccount(id).catch((e) => setError(String(e))); };
  return (
    <div className="connect-section account-picker">
      <span className="connect-label">Use another account</span>
      {others.map((a) => <button key={a.id} type="button" className="xp-button" onClick={() => go(a.id)}>{a.name ?? "Account without a name"}</button>)}
      {canAdd && <button type="button" className="xp-button" onClick={() => go(null)}>Add an account</button>}
      {error && <div className="error-text">{error}</div>}
    </div>
  );
}
