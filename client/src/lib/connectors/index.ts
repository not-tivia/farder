// The one hub of the main window, and which connectors are switched on.

import { createHub } from "./hub";
import { createTestConnector } from "./testConnector";

export { isExternal } from "./hub";
export const connectorHub = createHub();

const TEST_KEY = "farder.connectors.test";

export function testConnectorEnabled(): boolean {
  try { return localStorage.getItem(TEST_KEY) === "1"; } catch { return false; }
}

export function setTestConnectorEnabled(on: boolean): void {
  try { localStorage.setItem(TEST_KEY, on ? "1" : "0"); } catch { /* lasts until the app closes */ }
  if (on) connectorHub.add(createTestConnector());
  else connectorHub.remove("test");
}

if (testConnectorEnabled()) connectorHub.add(createTestConnector());
