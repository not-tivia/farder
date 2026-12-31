import { useEffect, useState } from "react";
import { useReconnect } from "../hooks/useReconnect";
import TitleBar from "./TitleBar";
import ChannelSidebar from "./ChannelSidebar";
import ChatPanel from "./ChatPanel";
import UnreachableServer from "./UnreachableServer";
import CameraStage from "./CameraStage";
import ScreenShareStage from "./ScreenShareStage";
import { MessageSearchOverlay } from "./MessageSearchOverlay";
import MemberSidebar from "./MemberSidebar";
import DmPanel from "./DmPanel";
import JoinQuestions from "./JoinQuestions";
import ServerStrip from "./ServerStrip";
import CompactList from "./CompactList";
import { useLayout } from "../hooks/useLayout";
import KickedBannedDialog from "./KickedBannedDialog";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { useVoice } from "../hooks/useVoice";
import { useTalkNames } from "../hooks/useTalkNames";
import { useCalls } from "../hooks/useCalls";
import CallBar, { useCall } from "./CallBar";
import { PhoneVoiceBar } from "./PhoneVoice";
import { PHONE } from "../lib/phone";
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
  useTalkNames(voice);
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

  useReconnect();
  useCalls(voice);
  const call = useCall();

  // Fetch membership status when connected to a log-mode (invite/join) server.
  // Default is "member" so the normal flow is never gated until explicitly fetched.
  useEffect(() => {
    if (!serverId || !activeServer?.connected || !activeServer?.logServerId) return;
    api.getMembershipStatus(serverId).then((status) => {
      dispatch({ type: "SET_MEMBERSHIP_STATUS", serverId, status: status as "member" | "pending" | "none" });
    }).catch(() => {});
  }, [serverId, activeServer?.connected, activeServer?.logServerId]);

  // Not reached since Farder started: there is nothing of it to show yet.
  const unreached = !!activeServer?.connectionLost && !activeServer.ownerPublicKey && activeServer.channels.length === 0;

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
              {serverId && <JoinQuestions serverId={serverId} />}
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
      {call && <CallBar call={call} />}
      {PHONE && !call && <PhoneVoiceBar voice={voice} />}
      <div className="main-layout" style={{ position: "relative" }}>
        <ServerStrip />
        <ChannelSidebar voice={voice} />
        {layout === "small" && <CompactList voice={voice} />}
        {unreached && serverId ? <UnreachableServer serverId={serverId} name={activeServer!.serverName} /> : <ChatPanel />}
        <MemberSidebar />
        <ScreenShareStage voice={voice} />
        <CameraStage camera={voice.camera} />
        <DmPanel />
        {activeServer?.connectionLost && !unreached && (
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
