# Copying a server's setup

> **File(s):** `crates/farder-server/src/setup.rs`, `client/src/components/ServerSetup.tsx`
> **Layer:** Server crate, frontend components
> **Last reviewed:** 2026-12-29

Server Settings, General, for the owner only. Protocol version 16 (`MIN_VERSION_FOR_SETUP`).

**In it:** roles, categories, channels (kind, topic, slow mode, forum), who may do what in them, what everybody may do, and the word filter, as
JSON (`Setup`). **Not in it:** people and who has which role, messages, keys, invites, webhooks, and what the server does by itself (`helpers.md`, `rules.md`: its texts and channels belong to one server). Encrypted channels are only counted:
their owner's app has to make those, and an ordinary channel with the same name would be a lie. The rooms of sessions are left out.

## Adding one (`AddSetup`)

- **Nothing there changes or goes.** What has the same name (for a channel: also in the same category, and both voice or both not) is kept.
  So adding the same setup twice adds nothing the second time.
- **`look: true`** does the same work and takes it back, so what the person is shown first is what happens.
- **Whose file is it?** It may come from anybody, so it gives no power to people who are here: what everybody may do, and rights in the new
  channels for everybody and for roles the server had already, are cut down to what an ordinary member has (`ORDINARY`). New roles keep their
  powers, because nobody has them yet, and the app names those that have any.
- What everybody may do only changes when the person leaves that box ticked.
- At most 1 MB, 200 roles, 100 categories, 500 channels. A higher `farder_setup` than 1 is refused; fields this server does not know are ignored.

Everybody gets `PermissionsChanged`, on which the app loads roles and channels again. The audit log says `setup_added` with the numbers.

The app takes a setup from a file, or straight from another connected server of the same owner.

Tests: `cargo test -p farder-server --lib setup`, selftest `forum` (last check).
