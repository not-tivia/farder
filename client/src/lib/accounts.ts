import { useEffect, useState } from "react";
import * as api from "./tauri-bridge";

/** The accounts on this computer; null until they are known. */
export function useAccounts(): api.Accounts | null {
  const [all, setAll] = useState<api.Accounts | null>(null);
  useEffect(() => { api.listAccounts().then(setAll).catch(() => { /* no switching then */ }); }, []);
  return all;
}
