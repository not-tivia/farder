#!/usr/bin/env bash
# Pure-logic unit tests for the frontend (there is no JS test framework; these use
# node's built-in runner). Run from anywhere:  bash client/scripts/run-unit-tests.sh
set -euo pipefail
cd "$(dirname "$0")/.."
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
npx esbuild src/lib/garble.ts --bundle --platform=node --format=esm --outfile="$out/garble.mjs" --log-level=error
npx esbuild src/lib/autoplay.ts --bundle --platform=node --format=esm --outfile="$out/autoplay.mjs" --log-level=error
npx esbuild src/context/MediaPlayersContext.tsx --bundle --platform=node --format=esm --outfile="$out/players.mjs" --log-level=error
npx esbuild src/lib/visibleInterval.ts --bundle --platform=node --format=esm --outfile="$out/visible.mjs" --log-level=error
npx esbuild src/lib/notificationText.ts --bundle --platform=node --format=esm --outfile="$out/notiftext.mjs" --log-level=error
npx esbuild src/lib/audioLimiterWorklet.ts --bundle --platform=node --format=esm --outfile="$out/limiter.mjs" --log-level=error
npx esbuild src/lib/quickReply.ts --bundle --platform=node --format=esm --outfile="$out/quickreply.mjs" --log-level=error
npx esbuild src/lib/density.ts --bundle --platform=node --format=esm --outfile="$out/density.mjs" --log-level=error
npx esbuild src/lib/edgeStrip.ts --bundle --platform=node --format=esm --outfile="$out/edgestrip.mjs" --log-level=error
npx esbuild src/lib/layout.ts --bundle --platform=node --format=esm --outfile="$out/layout.mjs" --log-level=error
npx esbuild src/lib/recovery.ts --bundle --platform=node --format=esm --outfile="$out/recovery.mjs" --log-level=error
npx esbuild src/lib/invite.ts --bundle --platform=node --format=esm --outfile="$out/invite.mjs" --log-level=error
npx esbuild src/lib/buddy.ts --bundle --platform=node --format=esm --outfile="$out/buddy.mjs" --log-level=error
npx esbuild src/lib/talk.ts --bundle --platform=node --format=esm --outfile="$out/talk.mjs" --log-level=error
npx esbuild src/lib/calls.ts --bundle --platform=node --format=esm --outfile="$out/calls.mjs" --log-level=error
npx esbuild src/lib/popupStack.ts --bundle --platform=node --format=esm --outfile="$out/popupstack.mjs" --log-level=error
npx esbuild src/lib/freshInfo.ts --bundle --platform=node --format=esm --outfile="$out/freshinfo.mjs" --log-level=error
npx esbuild src/lib/voiceKeys.ts --bundle --platform=node --format=esm --outfile="$out/voicekeys.mjs" --log-level=error
npx esbuild src/lib/replyTarget.ts --bundle --platform=node --format=esm --outfile="$out/replytarget.mjs" --log-level=error
npx esbuild src/lib/translation/names.ts --bundle --platform=node --format=esm --outfile="$out/names.mjs" --log-level=error
npx esbuild src/lib/privateChat.ts --bundle --platform=node --format=esm --outfile="$out/privatechat.mjs" --log-level=error
npx esbuild src/lib/forward.ts --bundle --platform=node --format=esm --outfile="$out/forward.mjs" --log-level=error
npx esbuild src/lib/phoneNotes.ts --bundle --platform=node --format=esm --outfile="$out/phonenotes.mjs" --log-level=error
npx esbuild src/lib/phone.ts --bundle --platform=node --format=esm --outfile="$out/phone.mjs" --log-level=error
npx esbuild src/lib/system.ts --bundle --platform=node --format=esm --outfile="$out/system.mjs" --log-level=error
npx esbuild src/lib/avc.ts --bundle --platform=node --format=esm --outfile="$out/avc.mjs" --log-level=error
npx esbuild src/lib/soundFile.ts --bundle --platform=node --format=esm --outfile="$out/soundfile.mjs" --log-level=error
npx esbuild src/lib/lockedFiles.ts --bundle --platform=node --format=esm --outfile="$out/lockedfiles.mjs" --log-level=error
npx esbuild src/lib/serverCopy.ts --bundle --platform=node --format=esm --outfile="$out/servercopy.mjs" --log-level=error
npx esbuild src/lib/heldMessages.ts --bundle --platform=node --format=esm --outfile="$out/heldmessages.mjs" --log-level=error
npx esbuild src/lib/notifyRules.ts --bundle --platform=node --format=esm --outfile="$out/notifyrules.mjs" --log-level=error
npx esbuild src/lib/spoiler.ts --bundle --platform=node --format=esm --outfile="$out/spoiler.mjs" --log-level=error
npx esbuild src/lib/searchFilter.ts --bundle --platform=node --format=esm --outfile="$out/searchfilter.mjs" --log-level=error
npx esbuild src/lib/forum.ts --bundle --platform=node --format=esm --outfile="$out/forum.mjs" --log-level=error
npx esbuild src/lib/rejoin.ts --bundle --platform=node --format=esm --outfile="$out/rejoin.mjs" --log-level=error
npx esbuild src/lib/refreshed.ts --bundle --platform=node --format=esm --outfile="$out/refreshed.mjs" --log-level=error
npx esbuild src/lib/replies.ts --bundle --platform=node --format=esm --outfile="$out/replies.mjs" --log-level=error
npx esbuild src/lib/calendar.ts --bundle --platform=node --format=esm --outfile="$out/calendar.mjs" --log-level=error
npx esbuild src/lib/format.ts --bundle --platform=node --format=esm --outfile="$out/format.mjs" --log-level=error
npx esbuild src/lib/statistics.ts --bundle --platform=node --format=esm --outfile="$out/statistics.mjs" --log-level=error
npx esbuild src/lib/levels.ts --bundle --platform=node --format=esm --outfile="$out/levels.mjs" --log-level=error
npx esbuild src/lib/aloud.ts --bundle --platform=node --format=esm --outfile="$out/aloud.mjs" --log-level=error
npx esbuild src/lib/poll.ts --bundle --platform=node --format=esm --outfile="$out/poll.mjs" --log-level=error
npx esbuild src/lib/rules.ts --bundle --platform=node --format=esm --outfile="$out/rules.mjs" --log-level=error
npx esbuild src/lib/events.ts --bundle --platform=node --format=esm --outfile="$out/events.mjs" --log-level=error
npx esbuild src/lib/pressable.ts --bundle --platform=node --format=esm --outfile="$out/pressable.mjs" --log-level=error
npx esbuild src/lib/knownNames.ts --bundle --platform=node --format=esm --outfile="$out/knownnames.mjs" --log-level=error
npx esbuild src/lib/repeat.ts --bundle --platform=node --format=esm --outfile="$out/repeat.mjs" --log-level=error
npx esbuild src/lib/bigPicture.ts --bundle --platform=node --format=esm --outfile="$out/bigpicture.mjs" --log-level=error
npx esbuild src/lib/shareQuality.ts --bundle --platform=node --format=esm --outfile="$out/sharequality.mjs" --log-level=error
BIGPICTURE_JS="$out/bigpicture.mjs" SHAREQUALITY_JS="$out/sharequality.mjs" FORMAT_JS="$out/format.mjs" STATISTICS_JS="$out/statistics.mjs" LEVELS_JS="$out/levels.mjs" PHONENOTES_JS="$out/phonenotes.mjs" PHONE_JS="$out/phone.mjs" SYSTEM_JS="$out/system.mjs" AVC_JS="$out/avc.mjs" ALOUD_JS="$out/aloud.mjs" REJOIN_JS="$out/rejoin.mjs" REFRESHED_JS="$out/refreshed.mjs" EVENTS_JS="$out/events.mjs" PRESSABLE_JS="$out/pressable.mjs" KNOWNNAMES_JS="$out/knownnames.mjs" CALENDAR_JS="$out/calendar.mjs" REPLIES_JS="$out/replies.mjs" POLL_JS="$out/poll.mjs" RULES_JS="$out/rules.mjs" FORUM_JS="$out/forum.mjs" REPEAT_JS="$out/repeat.mjs" SEARCHFILTER_JS="$out/searchfilter.mjs" SPOILER_JS="$out/spoiler.mjs" NOTIFYRULES_JS="$out/notifyrules.mjs" HELDMESSAGES_JS="$out/heldmessages.mjs" SERVERCOPY_JS="$out/servercopy.mjs" LOCKEDFILES_JS="$out/lockedfiles.mjs" SOUNDFILE_JS="$out/soundfile.mjs" FORWARD_JS="$out/forward.mjs" PRIVATECHAT_JS="$out/privatechat.mjs" TALK_JS="$out/talk.mjs" NAMES_JS="$out/names.mjs" CALLS_JS="$out/calls.mjs" FRESHINFO_JS="$out/freshinfo.mjs" VOICEKEYS_JS="$out/voicekeys.mjs" POPUPSTACK_JS="$out/popupstack.mjs" REPLYTARGET_JS="$out/replytarget.mjs" RECOVERY_JS="$out/recovery.mjs" INVITE_JS="$out/invite.mjs" BUDDY_JS="$out/buddy.mjs" LAYOUT_JS="$out/layout.mjs" EDGESTRIP_JS="$out/edgestrip.mjs" DENSITY_JS="$out/density.mjs" QUICKREPLY_JS="$out/quickreply.mjs" LIMITER_JS="$out/limiter.mjs" NOTIFTEXT_JS="$out/notiftext.mjs" GARBLE_JS="$out/garble.mjs" VISIBLE_JS="$out/visible.mjs" AUTOPLAY_JS="$out/autoplay.mjs" PLAYERS_JS="$out/players.mjs" node --test tests/*.test.mjs
