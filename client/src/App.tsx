import GroupHost from "./components/GroupHost";
import ForwardHost from "./components/ForwardDialog";
import { useState, useEffect, useRef } from "react";
import { listen } from "./lib/events";
import { AppProvider, useApp } from "./context/ServerContext";
import { MediaPlayersProvider } from "./context/MediaPlayersContext";
import { DataSaverProvider } from "./context/DataSaverContext";
import { useSmallWindows } from "./hooks/useSmallWindows";
import { useSubscriptions } from "./hooks/useSubscriptions";
import { useForums } from "./hooks/useForums";
import { useKnownNames } from "./hooks/useKnownNames";
import { useServerEvents } from "./hooks/useServerEvents";
import { useMlsSteward } from "./hooks/useMlsSteward";
import { useSealedDecrypt } from "./hooks/useSealedDecrypt";
import { useLocalHistory } from "./hooks/useLocalHistory";
import { useHistoryRetention } from "./hooks/useHistoryRetention";
import Messenger from "./components/Messenger";
import { useMessengerScreen } from "./hooks/useMessengerScreen";
import { getLayout, setLayout } from "./lib/layout";
import { useLayout } from "./hooks/useLayout";
import { PHONE, initPhone } from "./lib/phone";
import { initPhoneNotes } from "./lib/phoneNotes";
import { initPhoneApps } from "./lib/phoneApps";
import { openChatAt } from "./lib/openChatAt";
import ConnectDialog from "./components/ConnectDialog";
import AppShell from "./components/AppShell";
import IdentityGate from "./components/IdentityGate";
import { TranslationFirstRunModal } from "./components/TranslationFirstRunModal";
import IconEditor from "./components/IconEditor";
import ToastContainer from "./components/ToastContainer";
import { toast } from "./lib/toast";
import { selectServer } from "./lib/selectServer";
import JoinConfirmModal from "./components/JoinConfirmModal";
import * as api from "./lib/tauri-bridge";
import { parseInviteLink, serverKey } from "./lib/invite";
import { refreshServerClasses } from "./lib/refreshServerClasses";
import { connectOnce } from "./lib/connectOnce";

/** How long the start waits for servers that do not answer. */
const CONNECT_WAIT_MS = 6000;

/** This page and the app each keep the choice (one draws, the other decides about windows). The app's one counts: it is in a file at once,
 *  while the web view writes this page's a few seconds later, so a Farder that was killed in between comes back with the old one here. */
async function startMessenger(): Promise<void> {
  const on = (await api.getBuddySettings()).messenger;
  if (on !== (getLayout() === "messenger")) {
    setLayout(on ? "messenger" : "full");
    await api.setWindowLayout(on ? "panel" : "full");
  }
  await api.messengerReady();
}

// Module-level guard: React StrictMode in dev mounts the root twice, which
// would otherwise run init() twice — spawning duplicate local servers and
// opening two QUIC sessions per identity (and causing the server to tear
// itself down via a races on its `clients` map).
let initStarted = false;

function AppInner() {
  const { state, dispatch } = useApp();
  const [initializing, setInitializing] = useState(true);
  const [unlocked, setUnlocked] = useState(false);
  const [pendingInvite, setPendingInvite] = useState<string | null>(null);
  const layout = useLayout();
  const [screen, go] = useMessengerScreen();
  useServerEvents();
  useSmallWindows();
  useSubscriptions();
  useForums();
  useKnownNames();
  useMlsSteward();
  // Order matters: hydration sets the gate `useSealedDecrypt` waits on.
  useLocalHistory();
  useHistoryRetention();
  useSealedDecrypt();

  // Handle farder:// deep links passed via CLI argument at launch.
  // The link can arrive before the identity is unlocked, so just queue it;
  // a separate effect processes it once `unlocked` becomes true.
  useEffect(() => {
    const unlisten = listen<string>("deep-link", (e) => {
      setPendingInvite(e.payload);
    });
    return () => { unlisten.then((u) => u()); };
  }, []);

  // On a phone the system hands over a tapped link, and asks what "Back" does.
  useEffect(() => { initPhone(setPendingInvite); }, []);
  const servers = useRef(state.servers);
  servers.current = state.servers;
  useEffect(() => { if (unlocked) initPhoneApps(); }, [unlocked]);
  useEffect(() => { if (unlocked) initPhoneNotes((c) => void openChatAt(dispatch, servers.current[c.server_id], c.server_id, c.channel_id)); }, [unlocked]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!unlocked) return;
    if (initStarted) return;
    initStarted = true;
    async function init() {
      dispatch({ type: "SET_IDENTITY" });

      // Restart any locally-managed servers first, then get the updated list
      let savedServers: { id: string; name: string }[];
      try {
        savedServers = await api.restartLocalServers();
      } catch {
        savedServers = await api.getSavedServers();
      }
      if (savedServers.length === 0) { setInitializing(false); return; }

      // Wait for local servers to become ready
      await new Promise(r => setTimeout(r, 2000));

      // All of them are in the list from the start, in their order, also one that is off: `useReconnect` (in `AppShell`)
      // goes on trying. All at once, and no longer than this, so one that is off does not hold up the rest.
      for (const server of savedServers) dispatch({ type: "SERVER_OFFLINE", serverId: server.id, name: server.name });
      const reached = new Set<string>();
      let waiting = true;
      const attempts = savedServers.map(async (server) => {
        try {
          const result = await connectOnce(server.id);
          reached.add(server.id);
          dispatch({ type: "SERVER_ADDED", serverId: server.id, payload: result });
          refreshServerClasses(server.id, dispatch, api);
          if (!waiting) dispatch({ type: "SET_MEMBERS", serverId: server.id, payload: await api.getMembers(server.id) });
        } catch (e) {
          console.error(`[init] failed to connect to ${server.name} (${server.id}):`, e);
        }
      });
      await Promise.race([Promise.all(attempts), new Promise((r) => setTimeout(r, CONNECT_WAIT_MS))]);
      waiting = false;

      // Activate the last-used server; if it is off, the first one that answered.
      if (savedServers.length > 0) {
        const lastServerId = await api.getLastServer().catch(() => null);
        const known = savedServers.map((s) => s.id);
        const last = lastServerId && known.includes(lastServerId) ? lastServerId : known[0];
        const targetId = reached.has(last) ? last : (known.find((id) => reached.has(id)) ?? last);
        dispatch({ type: "SET_ACTIVE_SERVER", serverId: targetId });
        try {
          const members = await api.getMembers(targetId);
          dispatch({ type: "SET_MEMBERS", serverId: targetId, payload: members });
          const dms = await api.listDms(targetId);
          dispatch({ type: "SET_DMS", serverId: targetId, payload: dms });
        } catch {}
      }

      setInitializing(false);
    }
    init().catch(() => setInitializing(false));
  }, [unlocked]);

  // Messenger mode: once the PIN is right, the buddy list takes over from this window.
  useEffect(() => { if (unlocked && !PHONE) startMessenger().catch((e) => console.warn("[messenger] could not open the buddy list:", e)); }, [unlocked]);

  /** A refused join in plain words; the server's own reason otherwise. */
  function joinErrorText(reason: string): string {
    if (/banned/i.test(reason)) return "You are banned from this server, so you cannot join it again. Ask its owner if you think that is a mistake.";
    return `Could not join that server: ${reason}`;
  }

  async function joinFromInvite(url: string) {
    const parsed = parseInviteLink(url);
    if (!parsed.address) {
      console.error("[deep-link] unrecognized invite:", url);
      toast.error("That invite link is not one Farder can read. Ask for a new one.");
      return;
    }
    // Already in it: joining again would end a call there and count as another use of the invitation.
    const [hereId, here] = Object.entries(state.servers).find(([id]) => serverKey(id) === serverKey(parsed.address!)) ?? [];
    if (hereId && here?.connected && here.membershipStatus === "member" && !parsed.setupToken) {
      dispatch({ type: "SET_ACTIVE_SERVER", serverId: hereId });
      toast.info(`You are already in ${here.serverName || "this server"}.`);
      return;
    }
    try {
      const result = await api.connectServer(parsed.address, parsed.inviteCode, parsed.setupToken);
      dispatch({ type: "SERVER_ADDED", serverId: parsed.address, payload: result });
      refreshServerClasses(parsed.address, dispatch, api);
      dispatch({ type: "SET_ACTIVE_SERVER", serverId: parsed.address });
      if (parsed.inviteCode && result.server_id) {
        try {
          await api.joinLogServer(parsed.address, result.server_id, parsed.inviteCode);
          // What was loaded on connect was asked BEFORE this person was in the signed history, when the server
          // may hold content back. A normal member is told by the server-wide `MembershipChanged` broadcast, but a
          // temporary session member gets no server-wide broadcasts, so it stayed on "Not a member" for good.
          // Ask for the status and load the server again now.
          const status = await api.getMembershipStatus(parsed.address).catch(() => null);
          if (status) dispatch({ type: "SET_MEMBERSHIP_STATUS", serverId: parsed.address, status: status as "member" | "pending" | "none" });
          await selectServer(dispatch, parsed.address);
        }
        catch (e) {
          console.error("[mesh] join_log_server failed:", e);
          toast.error(`Joined, but the server did not take your membership: ${e}. You may not be able to post until you rejoin.`);
        }
      }
      try { const members = await api.getMembers(parsed.address); dispatch({ type: "SET_MEMBERS", serverId: parsed.address, payload: members }); } catch {}
      try { const dms = await api.listDms(parsed.address); dispatch({ type: "SET_DMS", serverId: parsed.address, payload: dms }); } catch {}
    } catch (e) {
      console.error("[deep-link] failed to join from invite:", e);
      // This used to go to the console only, so a refused join (banned, expired link, server off) looked like
      // nothing happened at all.
      toast.error(joinErrorText(String(e)));
    }
  }

  // Process a queued farder:// deep link once the identity is unlocked.
  // Open the confirmation modal instead of auto-joining.
  useEffect(() => {
    if (!unlocked || !pendingInvite) return;
    dispatch({ type: "OPEN_JOIN_CONFIRM", link: pendingInvite });
    setPendingInvite(null);
  }, [unlocked, pendingInvite]);

  if (!unlocked) {
    return <IdentityGate onUnlocked={() => setUnlocked(true)} />;
  }

  // Still loading — show nothing (or a splash screen later)
  if (initializing && layout === "messenger") return <Messenger alone screen={screen} go={go} />;
  if (initializing) {
    return (
      <div className="connect-screen">
        <div className="connect-dialog">
          <div className="connect-dialog-titlebar">Farder</div>
          <div className="connect-dialog-body" style={{ textAlign: "center", padding: 32 }}>
            Connecting...
          </div>
        </div>
      </div>
    );
  }

  // Modal for confirming a join from an invite link. Extracted so every
  // post-unlock return branch can render it (a brand-new user with no servers
  // who clicks an invite must still see the confirm prompt).
  const confirmModal = state.joinConfirmLink ? (
    <JoinConfirmModal
      relayed={/^farder:\/\/relayd?\//i.test(parseInviteLink(state.joinConfirmLink).address ?? "")}
      link={state.joinConfirmLink}
      onConfirm={() => { const u = state.joinConfirmLink!; dispatch({ type: "CLOSE_JOIN_CONFIRM" }); void joinFromInvite(u).then(() => { if (layout === "messenger") go("nothing"); }); }}
      onCancel={() => dispatch({ type: "CLOSE_JOIN_CONFIRM" })}
    />
  ) : null;

  // Show onboarding if no identity yet
  if (!state.hasIdentity) {
    return (
      <>
        <ConnectDialog />
        {confirmModal}
      </>
    );
  }

  // Show first-server dialog if identity exists but no servers
  if (state.serverList.length === 0) {
    return (
      <>
        {layout === "messenger" ? <Messenger alone screen={screen} go={go} /> : <ConnectDialog />}
        {confirmModal}
      </>
    );
  }

  // Show main app shell
  return (
    <>
      <AppShell />
      {layout === "messenger" && <Messenger screen={screen} go={go} />}
      <GroupHost go={go} />
      <ForwardHost go={go} />
      <TranslationFirstRunModal />
      {confirmModal}
    </>
  );
}

export default function App() {
  return (
    <AppProvider>
      <MediaPlayersProvider>
        <DataSaverProvider>
          <AppInner />
        </DataSaverProvider>
      </MediaPlayersProvider>
      <ToastContainer />
      <IconEditor />
    </AppProvider>
  );
}
