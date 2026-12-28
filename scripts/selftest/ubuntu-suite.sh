#!/bin/bash
# Real-world tests that need an UBUNTU (Linux) Farder server plus the two Windows test clients.
# Run from WSL, after scripts\selftest\build-windows.ps1 has built the Windows copy:
#
#   bash scripts/selftest/ubuntu-suite.sh [restore | relay | recovery | all]
#
#   restore   two clients chat on a Linux server; it is backed up, wiped and restored; they
#             reconnect and find their history and (for A) ownership; then the server is
#             switched off and the app must stay usable (banner, other servers, add-server)
#   relay     a Linux server reached THROUGH THE RELAY (no port forwarding): the owner claims it
#             with its setup link, invites the second client, they chat
#   recovery  the recovery owner: make the key, a member takes the server after the waiting
#             period, the old owner (still connected) is refused. Server started with a SHORT
#             --recovery-wait-secs (30)
#
# Needs: cargo (to build the server), powershell.exe, the Windows copy at $WIN_COPY.
# Uses only its own scratch folder and the processes it starts; stops with `pkill -x farder-server`
# (so do not run it on a machine where you run another farder-server you care about).
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WIN_COPY="${WIN_COPY:-/mnt/c/Users/Deez/farder-selftest}"
WIN_PATH="${WIN_PATH:-C:\\Users\\Deez\\farder-selftest}"
DATA="${WIN_DATA:-C:\\Users\\Deez\\farder-selftest-data}"
TMP="${SELFTEST_TMP:-/tmp/farder-selftest-ubuntu}"
BIN="$ROOT/target/debug/farder-server"
RELAY="${RELAY_ADDR:-45.61.136.29:4433}"
WSLIP=$(hostname -I | awk '{print $1}')
# NEW_RELAY=1: a relay built from this copy of the code, started here, takes the place of the public one.
RELAY_PORT=4549
start_new_relay() {
  local R="$TMP/newrelay"; mkdir -p "$TMP"; pkill -x farder-relay; rm -rf "$R"; RELAY="$WSLIP:$RELAY_PORT"
  RUST_LOG=info setsid nohup "$ROOT/target/debug/farder-relay" --bind "0.0.0.0:$RELAY_PORT" --webhook-bind 127.0.0.1:4548 --data-dir "$R" > "$TMP/relay.log" 2>&1 &
  for _ in $(seq 1 30); do [ -f "$R/relay_cert.der" ] && break; sleep 0.3; done
  echo "a new relay of our own at $RELAY, certificate $(relay_fp | cut -c1-12)..."
}
relay_fp() { sha256sum "$TMP/newrelay/relay_cert.der" | cut -c1-64; }
relay_link() { # relay_link <server_id file> <code>
  local id; id=$(xxd -p -c 64 "$1")
  if [ -n "${NEW_RELAY:-}" ]; then echo "farder://relay/$RELAY/$id/$(relay_fp)/$2"; else echo "farder://relayd/$id/$2"; fi
}
start_relay_n() { # start_relay_n <1|2>: one of the two relays of `tworelays`; its folder stays, so it comes back as itself
  mkdir -p "$TMP/relay-$1"
  RUST_LOG=info setsid nohup "$ROOT/target/debug/farder-relay" --bind "0.0.0.0:$((RELAY_PORT + $1))" --webhook-bind 127.0.0.1:0 --data-dir "$TMP/relay-$1" >> "$TMP/relay-$1.log" 2>&1 &
  RELAY_PID=$!
  for _ in $(seq 1 30); do [ -f "$TMP/relay-$1/relay_cert.der" ] && break; sleep 0.3; done
}
PS="powershell.exe -NoProfile -ExecutionPolicy Bypass -File"

winrun() { # winrun <scenario>   (UBU_* come from the environment)
  powershell.exe -NoProfile -Command "Set-Location $WIN_PATH; \$env:SHOTS='$DATA\\shots-ubuntu'; \$env:STATE='$DATA\\state.json'; \$env:RESULTS='$DATA\\r.json'; \$env:UBU_ADDR='${UBU_ADDR:-}'; \$env:UBU_TOKEN='${UBU_TOKEN:-}'; \$env:UBU_LINK='${UBU_LINK:-}'; \$env:UBU_NAME='${UBU_NAME:-}'; \$env:GUEST_PHASE='${GUEST_PHASE:-make}'; \$env:GUEST_ROUTE='${GUEST_ROUTE:-ubuntu}'; \$env:GUEST_SITE='${GUEST_SITE:-}'; \$env:GUEST_LINK_OUT='${GUEST_LINK_OUT:-}'; \$env:RESET_PASS='${RESET_PASS:-1}'; \$env:FAILOVER_PHASE='${FAILOVER_PHASE:-}'; \$env:COPY_PHASE='${COPY_PHASE:-}'; \$env:FAILOVER_ADDR='${FAILOVER_ADDR:-}'; \$env:REPLICA_KEY='${REPLICA_KEY:-}'; \$env:INVITE_OUT='${INVITE_OUT:-}'; \$env:E2EE_WORD='${E2EE_WORD:-}'; \$env:KEEP_CHANNEL='${KEEP_CHANNEL:-}'; \$env:MENU_TRACE='${MENU_TRACE:-}'; node scripts\\selftest\\driver.mjs $1 2>&1" | cut -c1-300
}
fresh_pair() {
  [ -n "${PAIR_STARTED:-}" ] && monitor_check; PAIR_STARTED=1   # before -Fresh wipes the log
  $PS "$WIN_PATH\\scripts\\selftest\\stop-pair.ps1" >/dev/null
  $PS "$WIN_PATH\\scripts\\selftest\\start-pair.ps1" -Fresh >/dev/null 2>&1
  UBU_ADDR= UBU_TOKEN= UBU_LINK= UBU_NAME= winrun core | grep -E "^FAIL|passed,"
}
# Prints a FAIL for every test window that touched the main monitor (see watch-monitor.ps1).
WATCH_LOG="$(wslpath "$DATA")/watch-monitor.log"
monitor_check() {
  [ -f "$WATCH_LOG" ] || { echo "FAIL  monitor watcher left no log"; return; }
  tr -d '\r' < "$WATCH_LOG" | grep "^WRONG" | sed 's/^/FAIL  /' || true
  tr -d '\r' < "$WATCH_LOG" | grep -q "^WRONG" || echo "PASS  no test window touched the main monitor"
}
wait_for() { for _ in $(seq 1 90); do grep -q "$2" "$1" 2>/dev/null && return 0; sleep 1; done; return 1; }
token_of() { grep -o "token instead: [0-9a-f]*" "$1" | awk '{print $3}'; }

start_direct() { # start_direct <port> <dir> [extra args]
  local port=$1 dir=$2; shift 2
  setsid nohup "$BIN" --bind 0.0.0.0:$port --name "${SRV_NAME:-Ubuntu Server}" --db "$dir/u.db" --storage-dir "$dir/files" --data-dir "$dir/sd" "$@" > "$dir/server.log" 2>&1 &
  wait_for "$dir/server.log" "Server listening"; sleep 1
}

suite_restore() {
  local D="$TMP/restore" PORT=4571; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D" --backup-dir "$D/auto"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== manual backup while running"
  local BK; BK=$("$BIN" --backup-now "$D/manual" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" 2>/dev/null | tail -1); echo "backup: $(basename "$BK")"
  echo "== NUKE: stop, destroy the data, restore"; pkill -x farder-server; sleep 2; rm -rf "$D/u.db" "$D/u.db-wal" "$D/u.db-shm" "$D/files" "$D/sd"
  "$BIN" --restore-from "$BK" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | tail -1 | cut -c1-160
  start_direct $PORT "$D" --backup-dir "$D/auto"
  echo "== clients after the restore"; winrun ubuntu-restored
  python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
print('server database: members', c.execute('select count(*) from members').fetchone()[0], 'messages', c.execute('select count(*) from messages').fetchone()[0])"
  echo "== server switched off: the app must stay usable"; pkill -x farder-server; sleep 1
  winrun server-down
  pkill -x farder-server
}

suite_relay() {
  local D="$TMP/relay"; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  setsid nohup "$BIN" --relay "$RELAY" --name "Ubuntu Relay" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
  wait_for "$D/server.log" "registered with relay"; sleep 1
  export UBU_ADDR= UBU_TOKEN= UBU_NAME="Ubuntu Relay" UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim through the relay, invite, chat"; winrun ubuntu
  pkill -x farder-server
}

suite_recovery() {
  local D="$TMP/recovery" PORT=4572; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D" --recovery-wait-secs 30
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== recovery owner"; winrun recovery
  python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
print('audit log:', [r[0] for r in c.execute(\"select action from audit_events where action like 'recovery_%' order by id\")])"
  pkill -x farder-server
}

suite_reset() {
  local D="$TMP/reset" PORT=4573; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  pkill -x farder-server; sleep 2
  # B's key, as the host would read it from the members list (B joined second).
  local BKEY; BKEY=$(python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
print('vk_'+c.execute('select hex(public_key) from members order by joined_at desc, rowid desc limit 1').fetchone()[0].lower())")
  echo "== host resets the owner to B ($BKEY)"
  "$BIN" --reset-owner "$BKEY" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-200 | tail -4
  start_direct $PORT "$D"
  echo "== after the reset"; RESET_PASS=1 winrun host-reset
  echo "== restart the server: same answer"; pkill -x farder-server; sleep 2; start_direct $PORT "$D"
  RESET_PASS=2 winrun host-reset
  pkill -x farder-server
}

suite_guestlink() {
  local D="$TMP/guestlink" PORT=4574; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server; pkill -x farder-gateway
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  setsid nohup "$ROOT/target/debug/farder-gateway" --listen 127.0.0.1:8480 --route ubuntu=127.0.0.1:$PORT > "$D/gateway.log" 2>&1 &
  local STATIC_PID= SITE_ENV=
  if [ -n "${GUEST_CADDY:-}" ]; then
    # The real deploy/website/Caddyfile in Docker, over TLS (Caddy's own local certificate for localhost):
    # checks the /<name>/t rewrite and the /ws/* proxy to the gateway, which the static server skips.
    docker rm -f farder-caddy-test >/dev/null 2>&1
    docker run -d --name farder-caddy-test --network host -e FARDER_SITE_DOMAIN=localhost:8443 \
      -v "$ROOT/website:/srv:ro" -v "$ROOT/deploy/website/Caddyfile:/etc/caddy/Caddyfile:ro" caddy:2-alpine >/dev/null
    for i in $(seq 1 30); do curl -sk -o /dev/null https://localhost:8443/ && break; sleep 1; done
    echo "caddy: $(curl -sk -o /dev/null -w '%{http_code} %{content_type}' https://localhost:8443/ubuntu/t) for /ubuntu/t (want 200 text/html)"
    SITE_ENV="\$env:GUEST_SITE='https://localhost:8443';"
  else
    ( cd "$ROOT/website" && exec setsid python3 -m http.server 8099 --bind 127.0.0.1 > "$D/static.log" 2>&1 ) &
    STATIC_PID=$!
  fi
  cp -r "$ROOT/website/guest" "$WIN_COPY/website/" 2>/dev/null
  cp "$ROOT/scripts/selftest/guest-browser.mjs" "$WIN_COPY/scripts/selftest/"
  sleep 2
  echo "== the owner makes a guest link in the app"
  export GUEST_LINK_OUT="$DATA\\guest-link.txt"; rm -f "$WIN_COPY/../farder-selftest-data/guest-link.txt"
  GUEST_PHASE=make GUEST_ROUTE=ubuntu winrun guest-link
  local LINK; LINK=$(tr -d '\r\n' < /mnt/c/Users/Deez/farder-selftest-data/guest-link.txt)
  echo "link: $LINK"
  echo "== a real browser joins with that link"
  powershell.exe -NoProfile -Command "Set-Location $WIN_PATH; $SITE_ENV\$env:SHOTS='$DATA\\shots-guest'; \$env:GUEST_SERVER_NAME='Ubuntu Server'; \$env:GUEST_WELCOME='hello from A to ubuntu'; node scripts\\selftest\\guest-browser.mjs '$LINK' 2>&1" | tr -d '\r' | cut -c1-240
  echo "== the app sees the browser guest"
  GUEST_PHASE=seen winrun guest-link
  echo "== a session's browser link, made in the app"
  GUEST_SITE="${GUEST_CADDY:+https://localhost:8443}" GUEST_ROUTE=ubuntu winrun session-web
  python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
print('server: guest members:', c.execute('select display_name from members where guest_expires_at is not null').fetchall())"
  [ -n "${GUEST_CADDY:-}" ] && { echo "caddy log (last lines):"; docker logs farder-caddy-test 2>&1 | tail -3 | cut -c1-200; docker rm -f farder-caddy-test >/dev/null; }
  pkill -x farder-server; pkill -x farder-gateway; [ -n "$STATIC_PID" ] && kill $STATIC_PID 2>/dev/null
}

suite_brake() {
  local D="$TMP/brake" PORT=4575; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== bulk-damage brake"; winrun brake
  python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
print('audit log:', [r[0] for r in c.execute(\"select action from audit_events where action in ('destructive_brake') order by id\")])"
  pkill -x farder-server
}

suite_failover() {
  local D="$TMP/failover" PORT=4576 CPORT=4577; rm -rf "$D"; mkdir -p "$D/rep" "$D/copy"; pkill -x farder-server; pkill -x farder-replica
  fresh_pair
  start_direct $PORT "$D"; local HOSTPID=$!
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== the owner makes an invite for the copy machine"
  export INVITE_OUT="$DATA\\replica-invite.txt"; rm -f /mnt/c/Users/Deez/farder-selftest-data/replica-invite.txt
  FAILOVER_PHASE=invite winrun failover
  local LINK; LINK=$(tr -d '\r\n' < /mnt/c/Users/Deez/farder-selftest-data/replica-invite.txt)
  local REP="$ROOT/target/debug/farder-replica"
  echo "== the copy machine joins; before the owner allows it, it must wait (exit 3)"
  # The link exactly as the app's invite dialog gave it (the address inside it is used; no --server).
  "$REP" --dir "$D/rep" --invite "$LINK" --once > "$D/rep1.log" 2>&1; local RC=$?; echo "replica exit: $RC (want 3)"
  [ $RC = 3 ] || { sed 's/^/  replica: /' "$D/rep1.log"; pkill -x farder-server; return 1; }
  export REPLICA_KEY; REPLICA_KEY=$(grep -o "replica key: [^ ]*" "$D/rep1.log" | awk '{print $3}'); echo "replica key: $REPLICA_KEY"
  export FAILOVER_ADDR="$WSLIP:$CPORT"
  echo "== the owner allows it in Backup copy; A and B save the backup address"
  FAILOVER_PHASE=allow winrun failover
  "$REP" --server "$WSLIP:$PORT" --dir "$D/rep" --once > "$D/rep2.log" 2>&1; RC=$?; echo "replica exit: $RC (want 0): $(grep 'copy saved' "$D/rep2.log")"
  echo "replica files: $(grep -i 'files' "$D/rep2.log" | tail -1) | on disk: $(find "$D/rep/files" -type f | wc -l)"
  [ $RC = 0 ] || { sed 's/^/  replica: /' "$D/rep2.log"; pkill -x farder-server; return 1; }
  echo "== the copy serves read-only; the HOST IS STOPPED"
  setsid nohup "$BIN" --bind 0.0.0.0:$CPORT --read-only --db "$D/rep/latest.db" --storage-dir "$D/rep/files" --data-dir "$D/copy/sd" > "$D/copy.log" 2>&1 &
  wait_for "$D/copy.log" "Server listening"
  # kill -9: a PC that is switched off sends no goodbye, so the apps must notice by themselves.
  kill -9 "$HOSTPID"; sleep 1; echo "servers running now: $(pgrep -x farder-server | wc -l) (want 1, the copy)"
  FAILOVER_PHASE=down winrun failover
  echo "== the HOST IS STARTED again"
  start_direct $PORT "$D"
  FAILOVER_PHASE=back winrun failover
  python3 -c "
import sqlite3
def has(db, t): return sqlite3.connect(db).execute('select count(*) from messages where content like ?', ('%'+t+'%',)).fetchone()[0]
host, copy = '$D/u.db', '$D/rep/latest.db'
print('host has \'back on the host\':', has(host, 'back on the host'), '(want 1 or more)')
print('\'sent while on the copy\' in host:', has(host, 'sent while on the copy'), 'in copy:', has(copy, 'sent while on the copy'), '(want 0 0)')"
  pkill -x farder-server
}

suite_keepcopy() {  # "Keep a copy of this server on my computer"; keepcopy [relay]: the same through the real relay
  local D="$TMP/keepcopy" PORT=4578; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_copyhost() {
    if [ "${1:-}" = relay ]; then
      setsid nohup "$BIN" --relay "$RELAY" --name "Ubuntu Server" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
      wait_for "$D/server.log" "registered with relay"; sleep 1
    else start_direct $PORT "$D"; fi
  }
  start_copyhost "${1:-}"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  [ "${1:-}" = relay ] && export UBU_ADDR= UBU_TOKEN= UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim, invite, chat"; winrun ubuntu
  COPY_PHASE=ask winrun keepcopy
  echo "== the HOST IS STOPPED (kill -9: a PC that is switched off says no goodbye)"; pkill -9 -x farder-server; sleep 1
  COPY_PHASE=down winrun keepcopy
  echo "== both apps are closed and started again, the host still off"
  monitor_check; $PS "$WIN_PATH\\scripts\\selftest\\stop-pair.ps1" >/dev/null; $PS "$WIN_PATH\\scripts\\selftest\\start-pair.ps1" >/dev/null 2>&1
  COPY_PHASE=restarted winrun keepcopy
  echo "== the HOST IS STARTED again"; start_copyhost "${1:-}"
  COPY_PHASE=back winrun keepcopy
  pkill -x farder-server
}

suite_door() {  # B lets the others read the copy it keeps: A reads there while the host is off
  local D="$TMP/door"; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  NEW_RELAY=1; start_new_relay
  fresh_pair
  door_host() {
    setsid nohup "$BIN" --relay "$RELAY" --name "Ubuntu Server" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
    wait_for "$D/server.log" "registered with relay"; sleep 1
  }
  door_host
  export UBU_ADDR= UBU_TOKEN= UBU_NAME="Ubuntu Server" UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim, invite, chat"; winrun ubuntu
  COPY_PHASE=ask winrun keepcopy; COPY_PHASE=door winrun keepcopy
  echo "== the HOST IS STOPPED"; pkill -9 -x farder-server; sleep 1
  COPY_PHASE=doordown winrun keepcopy
  echo "== the HOST IS STARTED again"; door_host
  COPY_PHASE=doorback winrun keepcopy
  python3 - "$D/u.db" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
rows = [r[0].split(" 1")[0] for r in c.execute("select content from messages where content like 'held %' order by id")]
gaps = c.execute("select count(*) from (select author, device, count(*) n, max(seq) - min(seq) + 1 m from events group by author, device) where n <> m").fetchone()[0]
print("PASS" if len(rows) == 5 and [r.split(",")[0] for r in rows] == ["held one", "held two", "held three", "held four", "held five"] and gaps == 0 else "FAIL", "the host's own database has all five, once, in order, in chains without a hole", rows, gaps)
PY
  [ $? = 0 ] || echo "FAIL the look into the host's own database"
  pkill -x farder-server; pkill -x farder-relay
}

suite_shared() {  # both keep a copy; the host goes off, then B's computer too: what B wrote is at A, and reaches the host through A
  local D="$TMP/shared"; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  NEW_RELAY=1; start_new_relay
  fresh_pair
  shared_host() {
    setsid nohup "$BIN" --relay "$RELAY" --name "Ubuntu Server" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
    wait_for "$D/server.log" "registered with relay"; sleep 1
  }
  shared_host
  export UBU_ADDR= UBU_TOKEN= UBU_NAME="Ubuntu Server" UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim, invite, chat"; winrun ubuntu
  COPY_PHASE=ask winrun keepcopy; COPY_PHASE=door winrun keepcopy; COPY_PHASE=sharedown winrun keepcopy
  echo "== the HOST IS STOPPED"; pkill -9 -x farder-server; sleep 1
  COPY_PHASE=shareddown winrun keepcopy
  echo "== B's app IS STOPPED"
  $PS "$WIN_PATH\\scripts\\selftest\\stop-pair.ps1" -Only 1 >/dev/null 2>&1
  COPY_PHASE=sharedgone winrun keepcopy
  echo "== the HOST IS STARTED again, B stays off"; shared_host
  COPY_PHASE=sharedback winrun keepcopy
  python3 - "$D/u.db" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
rows = [r[0].split(",")[0] for r in c.execute("select content from messages where content like 'shared %' order by id")]
print("PASS" if rows == ["shared one", "shared two", "shared three", "shared four"] else "FAIL", "the host has all four, once, in order, two of them from somebody who is not online", rows)
PY
  [ $? = 0 ] || echo "FAIL the look into the host's own database"
  pkill -x farder-server; pkill -x farder-relay
}

suite_takeover() {  # the owner's app takes the server over from its own copy; links go on working; the old host comes back and steps aside
  local D="$TMP/takeover"; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  NEW_RELAY=1; start_new_relay
  fresh_pair
  start_host() {
    setsid nohup "$BIN" --relay "$RELAY" --name "Ubuntu Server" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
    wait_for "$D/server.log" "registered with relay\|REPLACED"; sleep 1
  }
  start_host
  export UBU_ADDR= UBU_TOKEN= UBU_NAME="Ubuntu Server" UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim, invite, chat"; winrun ubuntu
  COPY_PHASE=own winrun takeover
  echo "== the HOST IS STOPPED"; pkill -9 -x farder-server; sleep 1
  COPY_PHASE=take winrun takeover
  echo "== the OLD HOST IS STARTED again"; start_host
  if wait_for "$D/server.log" "REPLACED"; then echo "PASS the old host learned from the relay that it was replaced, and only reads"; else echo "FAIL the old host does not know it was replaced"; tail -5 "$D/server.log"; fi
  COPY_PHASE=after winrun takeover
  echo "== both apps are closed and started again"
  monitor_check; $PS "$WIN_PATH\\scripts\\selftest\\stop-pair.ps1" >/dev/null; $PS "$WIN_PATH\\scripts\\selftest\\start-pair.ps1" >/dev/null 2>&1
  COPY_PHASE=restarted winrun takeover
  python3 - "$D/u.db" <<'PY'
import sqlite3, sys
n = sqlite3.connect(sys.argv[1]).execute("select count(*) from messages where content like '%after the takeover%'").fetchone()[0]
print("PASS" if n == 0 else "FAIL", "nothing written after the takeover reached the old host")
PY
  pkill -x farder-server; pkill -x farder-relay
}

suite_tworelays() {  # a server and two apps go on over the second relay when the first goes down, and the other way round
  local D="$TMP/tworelays" ONE TWO P1 P2; rm -rf "$D" "$TMP"/relay-[12]*; mkdir -p "$D"; pkill -x farder-server; pkill -x farder-relay
  start_relay_n 1; P1=$RELAY_PID; start_relay_n 2; P2=$RELAY_PID
  ONE="$WSLIP:$((RELAY_PORT + 1))" TWO="$WSLIP:$((RELAY_PORT + 2))"
  export FARDER_RELAYS="$ONE/$(sha256sum "$TMP/relay-1/relay_cert.der" | cut -c1-64),$TWO/$(sha256sum "$TMP/relay-2/relay_cert.der" | cut -c1-64)"
  export WSLENV="${WSLENV:-}:FARDER_RELAYS"   # the Windows apps get the same list
  fresh_pair
  setsid nohup "$BIN" --relay farder --name "Ubuntu Server" --db "$D/u.db" --storage-dir "$D/files" --data-dir "$D/sd" > "$D/server.log" 2>&1 &
  wait_for "$D/server.log" "registered with relay $ONE" && wait_for "$D/server.log" "registered with relay $TWO" && echo "PASS the server is at both relays" || echo "FAIL the server is not at both relays"
  export UBU_ADDR= UBU_TOKEN= UBU_NAME="Ubuntu Server" UBU_LINK="$(relay_link "$D/sd/server_id" "setup:$(token_of "$D/server.log")")"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== the FIRST relay is stopped"; kill -9 $P1; sleep 1; COPY_PHASE=second winrun tworelays
  echo "== the first relay is back, the SECOND is stopped"
  start_relay_n 1; for _ in $(seq 1 60); do [ "$(grep -c "registered with relay $ONE" "$D/server.log")" -gt 1 ] && break; sleep 1; done
  kill -9 $P2; sleep 1; COPY_PHASE=first winrun tworelays
  pkill -x farder-server; pkill -x farder-relay
}

# UDP packets that reached this Linux side in 8 seconds: what the server still gets of a call.
packets_in() { local n; n=$(awk '/^Udp: [0-9]/{print $2}' /proc/net/snmp); sleep 8; echo $(( $(awk '/^Udp: [0-9]/{print $2}' /proc/net/snmp) - n )); }
suite_directcall() {  # a call between two goes past the server when both switched that on, and back over it when one switches it off
  local D="$TMP/directcall" PORT=4584 P1 OFF ON BACK; rm -rf "$D" "$TMP"/relay-1*; mkdir -p "$D"; pkill -x farder-server; pkill -x farder-relay
  start_relay_n 1; P1="$WSLIP:$((RELAY_PORT + 1))"
  export FARDER_RELAYS="$P1/$(sha256sum "$TMP/relay-1/relay_cert.der" | cut -c1-64)" WSLENV="${WSLENV:-}:FARDER_RELAYS"
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  COPY_PHASE=one winrun directcall; OFF=$(packets_in)
  COPY_PHASE=both winrun directcall; ON=$(packets_in)
  COPY_PHASE=back winrun directcall; BACK=$(packets_in)
  echo "packets to the server in 8 seconds of talking: $OFF with only one willing, $ON direct, $BACK after one switched it off"
  [ "$OFF" -gt 200 ] && [ "$ON" -lt $((OFF / 5)) ] && [ "$BACK" -gt 200 ] && echo "PASS the sound of a direct call does not go through the server" || echo "FAIL the sound of a direct call does not go through the server"
  pkill -x farder-server; pkill -x farder-relay
}

suite_newchannel() {  # a channel the owner makes in the app carries posts and deletes on a log server, across a restart
  local D="$TMP/newchannel" PORT=4583; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== everyday, keeping the new channel"; KEEP_CHANNEL="$DATA\\newchannel.txt" winrun everyday
  pkill -x farder-server; sleep 1
  start_direct $PORT "$D"
  python3 - "$D/u.db" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
kept = c.execute("select count(*) from messages where content like '%in the new channel%'").fetchone()[0]
back = c.execute("select count(*) from messages where content like '%A deletes this%'").fetchone()[0]
print(f"after a restart: B's line in the new channel {kept} (want 1); A's deleted line back {back} (want 0)")
print("PASS" if (kept, back) == (1, 0) else "FAIL", "a new channel's posts and deletes survive a restart")
PY
  pkill -x farder-server
}

suite_session() {  # a temporary session through the app: start, a stranger joins with its link, end (docs/modules/sessions.md)
  local D="$TMP/session" PORT=4584; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== session"; winrun session
  [ -n "${SESSION_HOLD:-}" ] && { echo "holding the server for ${SESSION_HOLD}s"; sleep "$SESSION_HOLD"; }
  python3 - "$D/u.db" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
print("sessions (id, end_mode, ended):", c.execute("select id, end_mode, ended_at is not null from sessions").fetchall())
print("temporary members:", c.execute("select display_name, session_id from members where session_id is not null").fetchall())
PY
  pkill -x farder-server
}

suite_offline() {  # the server goes away: the app says it cannot reach it, in plain words
  local D="$TMP/offline" PORT=4585; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  pkill -x farder-server; echo "server stopped; waiting 45 s for the app to notice"; sleep 45
  echo "== offline"; winrun offline
}

suite_only() {  # claim + chat, then ONE scenario: ubuntu-suite.sh only <scenario>
  local D="$TMP/only" PORT=4580; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== $1"; winrun "$1"
  pkill -x farder-server
}

suite_chatother() {  # buddy list + chat window for a server that is not on screen
  local D="$TMP/co1" D2="$TMP/co2"; rm -rf "$D" "$D2"; mkdir -p "$D" "$D2"; pkill -x farder-server
  fresh_pair
  start_direct 4581 "$D"
  SRV_NAME="Second Server" start_direct 4582 "$D2"
  export UBU_LINK=
  echo "== first server"; UBU_ADDR="$WSLIP:4581" UBU_TOKEN="$(token_of "$D/server.log")" UBU_NAME="Ubuntu Server" winrun ubuntu
  echo "== second server"; UBU_ADDR="$WSLIP:4582" UBU_TOKEN="$(token_of "$D2/server.log")" UBU_NAME="Second Server" winrun ubuntu
  echo "== chat window for the server not on screen"; UBU_NAME="Second Server" winrun chat-other
  pkill -x farder-server
}

suite_ui() {  # layout features measured in the real apps
  local D="$TMP/ui" PORT=4579; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  echo "== message density"; winrun density
  echo "== small window"; winrun smallwin
  echo "== autoplay (needs the internet: the public relay fetches the video)"; winrun autoplay
  echo "== reply"; winrun reply
  pkill -x farder-server
}

suite_promote() {  # a copy becomes the host; the old host is fenced (docs/specs/2026-11-27-promotion-design.md)
  local D="$TMP/promote" PORT=4581 CPORT=4582; rm -rf "$D"; mkdir -p "$D/rep" "$D/copy"; pkill -x farder-server; pkill -x farder-replica
  fresh_pair
  start_direct $PORT "$D"; local HOSTPID=$!
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  export INVITE_OUT="$DATA\\replica-invite.txt"; rm -f /mnt/c/Users/Deez/farder-selftest-data/replica-invite.txt
  FAILOVER_PHASE=invite winrun failover
  local LINK; LINK=$(tr -d '\r\n' < /mnt/c/Users/Deez/farder-selftest-data/replica-invite.txt)
  local REP="$ROOT/target/debug/farder-replica"
  "$REP" --dir "$D/rep" --invite "$LINK" --once > "$D/rep1.log" 2>&1
  export REPLICA_KEY; REPLICA_KEY=$(grep -o "replica key: [^ ]*" "$D/rep1.log" | awk '{print $3}')
  export FAILOVER_ADDR="$WSLIP:$CPORT"
  FAILOVER_PHASE=allow winrun failover
  "$REP" --server "$WSLIP:$PORT" --dir "$D/rep" --once --announce "$WSLIP:$CPORT" > "$D/rep2.log" 2>&1; echo "replica exit: $? (want 0)"
  echo "host knows the copy: $(python3 -c "import sqlite3; print(sqlite3.connect('$D/u.db').execute(\"select value from server_settings where key='known_copies'\").fetchone())") (want ['$WSLIP:$CPORT'])"
  setsid nohup "$BIN" --bind 0.0.0.0:$CPORT --read-only --db "$D/rep/latest.db" --storage-dir "$D/rep/files" --data-dir "$D/copy/sd" --backup-dir "$D/copy/bk" > "$D/copy.log" 2>&1 &
  local COPYPID=$!
  wait_for "$D/copy.log" "Server listening"
  kill -9 "$HOSTPID"; sleep 1
  FAILOVER_PHASE=down winrun failover
  echo "== the owner makes the copy the host"
  echo "backups on the copy before it is the host: $(grep -c "Backup written" "$D/copy.log") (want 0)"
  FAILOVER_PHASE=promote winrun failover
  echo "copy log: $(grep -c PROMOTED "$D/copy.log") PROMOTED line(s) (want 1)"
  sleep 3; echo "backups on the copy after it became the host: $(grep -c "Backup written" "$D/copy.log") in the log, $(ls "$D/copy/bk" 2>/dev/null | wc -l) in $D/copy/bk (want 1 or more, #43)"
  echo "== the OLD host is started again"
  start_direct $PORT "$D"; local OLDPID=$!
  # Step 4: before any app talks to it, the old host asks the copy it knows and goes read-only by itself.
  if wait_for "$D/server.log" "learned the newer term from the copy"; then echo "PASS the restarted old host learned from the copy by itself that it was replaced"
  else echo "FAIL the restarted old host did not learn from the copy (no 'learned the newer term' line)"; fi
  FAILOVER_PHASE=promoted-stays winrun failover
  echo "== the NEW host is stopped; only the old one answers"
  kill -9 "$COPYPID"; sleep 1
  FAILOVER_PHASE=old-host-fenced winrun failover
  echo "old host learned it was replaced: $(grep -c 'REPLACED:' "$D/server.log") REPLACED line(s) (want 1 or more)"
  python3 -c "
import sqlite3
def has(db, t): return sqlite3.connect(db).execute('select count(*) from messages where content like ?', ('%'+t+'%',)).fetchone()[0]
old, new = '$D/u.db', '$D/rep/latest.db'
print('new host has the promoted-era messages:', has(new, 'written on the promoted host'), has(new, 'still on the new host'), '(want 1 1)')
print('old host has them:', has(old, 'written on the promoted host'), has(old, 'still on the new host'), '(want 0 0)')
print('sent to the replaced host, on the old host:', has(old, 'sent to the replaced host'), '(want 0)')"
  pkill -x farder-server
}

suite_e2ee() {
  local D="$TMP/e2ee" PORT=4578; rm -rf "$D"; mkdir -p "$D"; pkill -x farder-server
  fresh_pair
  start_direct $PORT "$D"
  export UBU_ADDR="$WSLIP:$PORT" UBU_TOKEN="$(token_of "$D/server.log")" UBU_LINK= UBU_NAME="Ubuntu Server"
  echo "== claim, invite, chat"; winrun ubuntu
  export E2EE_WORD="zebracodeword$(date +%s)"
  echo "== encrypted channel through the apps (marker $E2EE_WORD)"; winrun e2ee | tee "$D/e2ee.out"
  grep -q "^FAIL" "$D/e2ee.out" && { echo "== diagnosis"; winrun e2ee-diag; }
  pkill -x farder-server; sleep 1
  # The proof is in the bytes the SERVER kept: every file it wrote (database, WAL, stored files, logs).
  local hits; hits=$(grep -r -a -l -F "$E2EE_WORD" "$D" 2>/dev/null)
  local plain; plain=$(grep -r -a -l -F "hello from A to ubuntu" "$D" 2>/dev/null | head -1)
  echo "server files holding the encrypted words: ${hits:-none} (want none)"
  echo "control: a normal-channel line IS readable in: ${plain:-NOWHERE (the check is blind)}"
  python3 -c "
import sqlite3; c=sqlite3.connect('$D/u.db')
for t in ('messages','events'):
    try: print(t, c.execute('select count(*) from '+t).fetchone()[0])
    except Exception as e: pass"
}

[ -n "${NEW_RELAY:-}" ] && [ "${1:-}" != takeover ] && start_new_relay
case "${1:-all}" in
  brake) suite_brake ;;
  failover) suite_failover ;;
  keepcopy) suite_keepcopy "${2:-}" ;;
  door) suite_door ;;
  shared) suite_shared ;;
  takeover) suite_takeover ;;
  tworelays) suite_tworelays ;;
  directcall) suite_directcall ;;
  e2ee) suite_e2ee ;;
  promote) suite_promote ;;
  ui) suite_ui ;;
  chatother) suite_chatother ;;
  only) suite_only "$2" ;;
  newchannel) suite_newchannel ;;
  session) suite_session ;;
  offline) suite_offline ;;
  guestlink) suite_guestlink ;;
  reset) suite_reset ;;
  restore) suite_restore ;;
  relay) suite_relay ;;
  recovery) suite_recovery ;;
  all) suite_restore; suite_relay; suite_recovery; suite_reset ;;
  *) echo "usage: $0 [restore|relay|recovery|reset|guestlink|brake|failover|keepcopy [relay]|door|shared|takeover|tworelays|directcall|e2ee|promote|ui|chatother|newchannel|session|offline|only <scenario>|all]"; exit 2 ;;
esac
# Close the test windows: left open, they look like the real app and point at servers this script stopped.
[ -z "${KEEP_PAIR:-}" ] && $PS "$WIN_PATH\\scripts\\selftest\\stop-pair.ps1" >/dev/null 2>&1
[ -n "${PAIR_STARTED:-}" ] && monitor_check
[ -n "${NEW_RELAY:-}" ] && pkill -x farder-relay
echo FINISHED
