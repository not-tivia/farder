import { useEffect, useState } from "react";
import TitleBar from "./TitleBar";
import ChannelSidebar from "./ChannelSidebar";
import ChatPanel from "./ChatPanel";
import ScreenShareStage from "./ScreenShareStage";
import { MessageSearchOverlay } from "./MessageSearchOverlay";
import MemberSidebar from "./MemberSidebar";
import DmPanel from "./DmPanel";
import ServerStrip from "./ServerStrip";
import CompactList from "./CompactList";
import { useLayout } from "../hooks/useLayout";
import KickedBannedDialog from "./KickedBannedDialog";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { useVoice } from "../hooks/useVoice";
import * as api from "../lib/tauri-bridge";

let openSearchRef: (() => void) | null = null;

/** Called from outside AppShell (e.g., ChatPanel's search button) to open the
 *  message-search overlay. No-op until AppShell mounts. */
export function openMessageSearch(): void {
  openSearchRef?.();
}

export default function AppShell() {
  const { state, dispatch } = useApp();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();

  // Single voice instance for the whole shell, threaded to the components that
  // need it. Sharing one instance keeps `watching`/`isSharing` consistent
  // between the sidebar's Join button and the main-area screen-share stage, and
  // avoids duplicate voice event listeners (which would double-decode video).
  const voice = useVoice();
  const layout = useLayout();

  const [searchOpen, setSearchOpen] = useState(false);
  // Counter that increments every time something tries to open the overlay.
  // The overlay treats it as a "refocus me" trigger so Ctrl+K refocuses the
  // input even when the overlay is already mounted (which setSearchOpen(true)
  // alone wouldn't trigger because React dedups identical state updates).
  const [openTrigger, setOpenTrigger] = useState(0);

  // Register the module-level ref so external callers (e.g. ChatPanel) can open
  // the overlay via openMessageSearch().
  useEffect(() => {
    openSearchRef = () => {
      setSearchOpen(true);
      setOpenTrigger((n) => n + 1);
    };
    return () => { openSearchRef = null; };
  }, []);

  // Global Ctrl+K (Cmd+K on macOS) opens / refocuses the search overlay.
  useEffect(() => {
    const isMac = navigator.platform.toUpperCase().startsWith("MAC");
    const handler = (e: KeyboardEvent) => {
      const modPressed = isMac ? e.metaKey : e.ctrlKey;
      if (modPressed && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setSearchOpen(true);
        setOpenTrigger((n) => n + 1);
      }
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, []);

  // Channel subscriptions live in hooks/useSubscriptions.ts (mounted in App.tsx).

  // "Re-read the member list" (detail: { serverId }), e.g. after keeping a temporary member.
  useEffect(() => {
    const on = (e: Event) => {
      const id = (e as CustomEvent<{ serverId: string }>).detail?.serverId;
      if (!id) return;
      api.getMembers(id).then((members) => dispatch({ type: "SET_MEMBERS", serverId: id, payload: members })).catch(() => {});
    };
    window.addEventListener("farder:members-refresh", on);
    return () => window.removeEventListener("farder:members-refresh", on);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Reconnect logic per-server
  useEffect(() => {
    if (!serverId || !activeServer?.connectionLost) return;
    let cancelled = false;
    async function tryReconnect() {
      while (!cancelled && serverId) {
        try {
          await api.getPublicKey();
          await api.connectServer(serverId);
          dispatch({ type: "RECONNECTED", serverId });
          const info = await api.getServerInfoV2(serverId);
          dispatch({ type: "CONNECTED", serverId, payload: info });
          const members = await api.getMembers(serverId);
          dispatch({ type: "SET_MEMBERS", serverId, payload: members });
          try {
            const dms = await api.listDms(serverId);
            dispatch({ type: "SET_DMS", serverId, payload: dms });
          } catch {}
          // (Channel subscriptions are re-sent by hooks/useSubscriptions.ts.)
          break;
        } catch (e) {
          console.error(`[reconnect] ${serverId}:`, e);
          // A temporary member whose session ended while this app was away: the server will never take them
          // back, so say so once instead of retrying every 3 seconds for ever.
          if (/session has ended/i.test(String(e))) {
            const serverName = activeServer?.serverName ?? "the server";
            dispatch({ type: "SESSION_ENDED_FOR_ME", serverId, serverName });
            dispatch({ type: "SERVER_REMOVED", serverId });
            break;
          }
          await new Promise((r) => setTimeout(r, 3000));
        }
      }
    }
    tryReconnect();
    return () => {
      cancelled = true;
    };
  }, [serverId, activeServer?.connectionLost]);

  // On connection loss, tear down any active voice call so the mic stops and we
  // don't show a zombie "in call" state over a dead connection.
  useEffect(() => {
    if (serverId && activeServer?.connectionLost && activeServer?.currentVoiceChannelId != null) {
      api.voiceLeave().catch(() => {});
      dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId });
    }
  }, [serverId, activeServer?.connectionLost, activeServer?.currentVoiceChannelId]);

  // Fetch membership status when connected to a log-mode (invite/join) server.
  // Default is "member" so the normal flow is never gated until explicitly fetched.
  useEffect(() => {
    if (!serverId || !activeServer?.connected || !activeServer?.logServerId) return;
    api.getMembershipStatus(serverId).then((status) => {
      dispatch({ type: "SET_MEMBERSHIP_STATUS", serverId, status: status as "member" | "pending" | "none" });
    }).catch(() => {});
  }, [serverId, activeServer?.connected, activeServer?.logServerId]);

  // Render waiting/declined screens for pending/none membership states
  if (activeServer?.connected && activeServer?.logServerId) {
    if (activeServer.membershipStatus === "pending") {
      return (
        <>
          <TitleBar />
          <div className="main-layout" style={{ position: "relative" }}>
            <ServerStrip />
            <div className="waiting-approval-panel">
              <div className="waiting-approval-heading">Waiting for approval</div>
              <div className="waiting-approval-text">
                Your request to join <strong>{activeServer.serverName}</strong> is pending review by the server owner.
                You will be admitted automatically once approved.
              </div>
            </div>
          </div>
        </>
      );
    }
    if (activeServer.membershipStatus === "none") {
      return (
        <>
          <TitleBar />
          <div className="main-layout" style={{ position: "relative" }}>
            <ServerStrip />
            <div className="waiting-approval-panel">
              <div className="waiting-approval-heading">Not a member</div>
              <div className="waiting-approval-text">
                Your request to join <strong>{activeServer.serverName}</strong> was not approved, or you are no longer a member of this server.
              </div>
            </div>
          </div>
        </>
      );
    }
  }

  return (
    <>
      <TitleBar />
      <div className="main-layout" style={{ position: "relative" }}>
        <ServerStrip />
        <ChannelSidebar voice={voice} />
        {layout === "small" && <CompactList voice={voice} />}
        <ChatPanel />
        <MemberSidebar />
        <ScreenShareStage voice={voice} />
        <DmPanel />
        {activeServer?.connectionLost && (
          <div className="reconnect-overlay" role="status">
            <span className="reconnect-pill">Connection lost. Reconnecting... You can still read what is here and switch servers.</span>
          </div>
        )}
        {state.kickedBanned && (
          <KickedBannedDialog
            kind={state.kickedBanned.kind}
            serverName={state.kickedBanned.serverName}
            reason={state.kickedBanned.reason}
            onClose={() => {
              dispatch({ type: "CLEAR_KICKED_BANNED" });
            }}
          />
        )}
        <MessageSearchOverlay open={searchOpen} openTrigger={openTrigger} onClose={() => setSearchOpen(false)} />
      </div>
    </>
  );
}
