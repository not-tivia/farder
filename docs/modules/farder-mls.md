# farder-mls

> **File(s):** `crates/farder-mls/src/lib.rs`, `crates/farder-mls/src/credential.rs`, `crates/farder-mls/src/group.rs`, `crates/farder-mls/src/envelope.rs`, `crates/farder-mls/src/store.rs`
> **Layer:** Crypto crate (client-side only — the server NEVER links this crate)
> **Last reviewed:** 2026-07-28

## Purpose

Pure-Rust wrapper around **OpenMLS 0.9.2** for Farder's E2EE channel groups
(mesh rung 2, sub-project 1). It owns group lifecycle (create / join from
Welcome / add / remove / self-update), message sealing with a padding bucket
ladder, the device-subkey signer adapter, and sqlite storage with store-instance
binding + the no-resume rule. It deliberately does NOT define protocol events,
fold rules, ingest checks, or any server/client wiring — those are later
sub-projects that consume this crate's values.

**Status:** sub-1 COMPLETE — constants + credential binding (`credential.rs`)
+ group ops with commit chaining (`group.rs`) + message sealing with the
padding ladder (`envelope.rs`) + sqlite store with instance binding
(`store.rs`), per `docs/superpowers/plans/2026-07-27-mesh-rung2-sub1-mls-core.md`.

---

## Public interface

### `CIPHERSUITE: Ciphersuite`

The single ciphersuite every Farder group uses:
`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519` (RFC 9420's mandatory-to-implement
suite: X25519 HPKE, AES-128-GCM, SHA-256, Ed25519 signatures). Ed25519 matches
`farder-crypto`'s device subkeys, which will double as MLS leaf signature keys.

### `PADDING_BUCKETS: [usize; 5]` = `[256, 1024, 4096, 16384, 40960]`

Byte sizes of the padding ladder applied to the **plaintext envelope before
sealing**, so ciphertext length is not a plaintext-length oracle. An envelope
that would exceed the top 40 KiB bucket is refused, never truncated. (OpenMLS's
own `padding_size` is a modulus and stays 0; bucket padding is this crate's.)

### `MAX_PAST_EPOCHS: usize` = `3`

How many past epochs' decryption secrets a member retains for late-arriving
application messages (spec contract for group config).

### `MAX_PRESEAL_BYTES: usize` = `32768` / `MAX_CONTENT_CHARS: usize` = `8000`

Client-side pre-seal caps (spec "Size caps" row): content ≤ 8000 chars AND the
encoded envelope ≤ 32 KiB. The complementary 40 KiB *ciphertext* cap is
server-ingest's job (sub-3), not this crate's.

### `credential` module — leaf ↔ device-subkey binding

- `encode_credential_identity(identity: &PublicKey, device: &DeviceId) -> Vec<u8>`
  — the **normative** (spec M1) credential identity bytes:
  `"farder-mls-cred-v1" || u8(len(pubkey)) || pubkey || u32_be(len(device_id)) || device_id`.
  Bare concatenation is forbidden (`DeviceId` is a hex `String`, ambiguous
  unprefixed).
- `decode_credential_identity(bytes: &[u8]) -> Result<(PublicKey, DeviceId)>`
  — **strict** decode: wrong prefix, truncation, trailing bytes, or a pubkey
  length ≠ 32 are all errors.
- `DeviceSigner<'a>(pub &'a Keypair)` — `openmls_traits::signatures::Signer`
  adapter; the MLS leaf signs with the same Ed25519 device subkey that signs
  log events (`signature_scheme()` = ED25519).
- `credential_with_key(device: &Keypair, identity: &PublicKey) -> CredentialWithKey`
  — the leaf credential + device-subkey signature key pair used both for
  KeyPackages and for `MlsChannelGroup::create`.
- `generate_key_package(provider, device: &Keypair, identity: &PublicKey) -> Result<KeyPackageBundle>`
  — builds a KeyPackage under `CIPHERSUITE` whose leaf credential is the
  encoded `(identity, device_id)` and whose leaf signature key is the device
  subkey.
- `verify_leaf_binding(credential: &Credential, leaf_signature_key: &[u8], cert: &DeviceCert) -> Result<()>`
  — checks the *cryptographic* binding only: credential identity/device match
  the cert, leaf key == certified `device_pubkey`, and `cert.verify()` passes.
  Fold-status checks (membership, revocation, expiry) are sub-2's job — callers
  pass a cert they already trust per fold state.

### `group` module — channel group ops + commit chaining

One `MlsChannelGroup` per E2EE channel group, wrapping `MlsGroup` with the
spec's fixed configuration: `CIPHERSUITE`, ratchet-tree extension ON
(self-contained Welcomes), `max_past_epochs = 3`,
`PURE_PLAINTEXT_WIRE_FORMAT_POLICY` (handshake framing is public by
constraint), default sender-ratchet config, OpenMLS `padding_size(0)` (bucket
padding is this crate's own, Task 4).

Types (fields all public):

- `DeclaredMember { identity: PublicKey, device: DeviceId }` — the spec's
  `DeclaredAdd`/`DeclaredRemove` shape (the `key_package: EventRef` half of
  `DeclaredAdd` is log-layer data, sub-2).
- `ActualLeaf { member: DeclaredMember, credential: Credential, signature_key: Vec<u8> }`
  — a leaf as it **actually** sits in the tree: the claimed
  `{ identity, device }` plus the real credential and leaf signature key.
  This is what lets sub-2 run the spec's §Leaves rule
  (`verify_leaf_binding`) against real tree state — credential bytes alone
  can be cloned by an impostor onto attacker-owned keys, and OpenMLS accepts
  that (KeyPackages are self-signed; duplicate credential identities are
  legal).
- `CommitOutcome { commit_bytes, welcome_bytes: Option<_>, prev_epoch_authenticator: [u8;32], post_tree_hash: [u8;32], epoch: u64, adds, removes }`
  — exactly what sub-2's `MlsCommit` event carries. `prev_epoch_authenticator`
  is captured **before** merging, `post_tree_hash` after. **Epoch convention:**
  `epoch` is the epoch the commit was *authored in* (what the fold checks
  against `current_epoch`); merging moves the group to `epoch + 1`.
- `ProcessedCommit { actual_adds: Vec<ActualLeaf>, actual_removes: Vec<DeclaredMember>, post_tree_hash, epoch }`
  — the member-side view after processing someone else's commit (same epoch
  convention). `actual_adds` carries the added leaves in **actual** form so
  the caller can run `verify_leaf_binding` on each one.
- `JoinInfo { epoch, tree_hash }` — what a joiner's `MlsLeafConfirmed` (sub-2)
  cites; `epoch` is the joiner's *starting* epoch (authored epoch + 1) and
  `tree_hash` equals the adding commit's `post_tree_hash`.

Methods (all take `provider: &impl OpenMlsProvider`; mutators also
`signer: &DeviceSigner`):

- `create(provider, signer, credential_with_key, channel_group_id: &[u8]) -> Result<Self>`
- `load(provider, signer, channel_group_id: &[u8]) -> Result<Option<Self>>`
  — the store-resume path: loads a persisted group from the provider's
  storage (`Ok(None)` if the storage holds no such group). Needs the device
  signer to re-derive the cached tree hash via a signed `export_group_info`
  (see gotchas).
- `join_from_welcome(provider, welcome_bytes: &[u8]) -> Result<(Self, JoinInfo)>`
  — self-contained Welcome (ratchet-tree extension), no external tree needed.
- `add_members(provider, signer, key_packages: &[KeyPackage]) -> Result<CommitOutcome>`
- `remove_members(provider, signer, members: &[DeclaredMember]) -> Result<CommitOutcome>`
  — resolves leaf indices by credential and removes **every** leaf claiming a
  target `{ identity, device }` (duplicate credential identities are legal in
  MLS, so first-match resolution would ambiguously leave an impostor leaf
  behind); a target matching no leaf is an error.
- `self_update(provider, signer) -> Result<CommitOutcome>` — the rekey-cadence
  primitive: epoch +1, membership unchanged, authenticator rotates.
- `self_update_staged(provider, signer) -> Result<StagedOwnCommit>` — the
  same refresh, built and signed but NOT applied: the group stays in its epoch
  until `merge_staged_own_commit` (server accepted) or
  `discard_staged_own_commit` (server refused; a no-op when nothing is staged).
  `StagedOwnCommit { outcome: CommitOutcome, post_epoch_authenticator }`
  (`StagedSelfUpdate` is a type alias of it).
- `add_members_staged(provider, signer, key_packages) -> Result<StagedOwnCommit>`
  and `remove_members_staged(provider, signer, members) -> Result<StagedOwnCommit>`
  — the add / remove variants, same staging contract and same merge/discard/
  `has_staged_own_commit` API (remove resolves targets exactly like
  `remove_members`). For an add, `outcome.welcome_bytes` carries the Welcome:
  send it only after the commit is accepted and merged. `add_members` /
  `remove_members` (merge immediately) remain for `bootstrap_group` — the first
  commit of a new group has nothing to race.
  Pinned by unit tests (written against OpenMLS 0.8.1, passing on 0.9.2): while staged the group still seals
  and opens in its current epoch, applying another member's commit drops the
  staged one, the staged commit survives a reload (`has_staged_own_commit`,
  `staged_own_commit_epoch`), and every other own commit fails until it is
  resolved. `rekey_channel` uses this so a refused refresh cannot fork the device.
- `process_commit(provider, commit_bytes: &[u8]) -> Result<ProcessedCommit>`
  — OpenMLS-verifies + stages, reports **actual** adds/removes and post tree
  hash, then merges **unconditionally** (a lying commit is only detectable
  afterwards via `verify_declared_matches_actual`). Consumers holding the
  declared `MlsCommit` fields (sub-2) SHOULD use `process_commit_checked`.
- `process_commit_checked(provider, commit_bytes, declared_adds, declared_removes, declared_post_tree_hash) -> Result<ProcessedCommit>`
  — misuse-resistant variant: inspects the **staged** commit pre-merge and
  refuses to merge on any declared-vs-actual mismatch, discarding the staged
  commit — a lying commit is never merged; the group stays in its current
  epoch and the same bytes can still be merged later with an honest
  declaration. Same impostor caveat as `verify_declared_matches_actual`:
  callers must still run `verify_leaf_binding` on each `actual_adds` entry.
- Accessors: `epoch() -> u64`, `epoch_authenticator() -> [u8;32]`,
  `tree_hash() -> [u8;32]`, `leaves() -> Result<Vec<ActualLeaf>>` (the
  security-relevant view: real credential + signature key per leaf, for
  `verify_leaf_binding` against the standing tree), and
  `members() -> Result<Vec<DeclaredMember>>` (the *claimed* view only).
- `seal_message(provider, signer, envelope: &MessageEnvelope) -> Result<Vec<u8>>`
  — encode → `check_preseal_limits` → `pad_to_bucket` → encrypt as an MLS
  application message (`PrivateMessage`); returns serialized `MlsMessageOut`
  bytes. Oversize envelopes are refused, never truncated.
- `open_message(provider, bytes: &[u8]) -> Result<MessageEnvelope>` — decrypt
  via OpenMLS (`process_message`) → strict `unpad` → decode. Fails for
  tampered ciphertext, non-application messages, wrong groups, removed
  members (post-removal epochs), and joiners on pre-join epochs (forward
  secrecy — covered by observation tests). When the message's header epoch is
  OLDER than this device's group, the error contains `BEFORE_JOINED`
  ("sent before this device could read the channel"), which the client shows as
  a calm label rather than "couldn't decrypt" (`isSealedBeforeJoined` in
  `client/src/lib/types.ts`; keep the two strings in sync).

Free functions:

- `decode_key_package(provider, bytes: &[u8]) -> Result<KeyPackage>` — strict
  byte-level decode + OpenMLS validation + pinned-suite check + **farder
  credential gate** (the leaf credential must satisfy
  `decode_credential_identity`); how KeyPackages read from the log become
  addable. Garbage, truncation, tampering, wrong suites, and non-farder
  credentials are all errors — the credential gate fails closed at this
  boundary because an MLS-valid non-farder KeyPackage passed to `add_members`
  would only fail *after* OpenMLS stages (and persists) the commit.
  Belt-and-braces on that path: a failed own commit
  (`add_members`/`remove_members`/`self_update`) always clears the staged
  pending commit (memory + storage), so the group is never wedged in
  `PendingCommit` — state is unchanged and later mutators still work.
- `verify_declared_matches_actual(processed, declared_adds, declared_removes, declared_post_tree_hash) -> Result<()>`
  — the member-side lying-commit check (spec §Commit chaining):
  order-insensitive set equality on adds/removes plus tree-hash equality. The
  fold-side authenticator chain is sub-2's job. **Not sufficient on its
  own:** it compares declared `{ identity, device }` sets, which an impostor
  leaf with cloned credential bytes passes — callers must also run
  `verify_leaf_binding` on each `ProcessedCommit::actual_adds` entry against
  a log-valid `DeviceCert` (spec §Leaves rule).

### `envelope` module — sealed body + padding ladder

- `MessageEnvelope { content: String, attachment_keys: Vec<[u8;32]>, filenames: Vec<String>, mimes: Vec<String> }`
  — the exact plaintext structure sealed inside a `MessagePostedE2ee`
  ciphertext (spec §Wire formats). Per-file keys, real filenames, and real
  MIME types travel **inside** the seal only. On receipt, filenames/MIMEs are
  attacker-controlled — sanitization before write/render is the client's job
  (sub-6). `encode()`/`decode()` are canonical rmp-serde bytes.
- `pad_to_bucket(bytes: &[u8]) -> Result<Vec<u8>>` — `u32_be(len) || bytes ||
  0x00…` sized to the smallest `PADDING_BUCKETS` entry ≥ `len + 4`; errors
  (never truncates) above the top 40 KiB bucket.
- `unpad(padded: &[u8]) -> Result<Vec<u8>>` — strict: total length must be
  exactly a bucket size and the prefix must fit. The zero tail is not
  checked — padding sits inside the AEAD, so integrity comes from MLS.
- `check_preseal_limits(envelope, encoded_len) -> Result<()>` — the
  client-rule half of the spec's size caps: content ≤ `MAX_CONTENT_CHARS`
  AND encoded bytes ≤ `MAX_PRESEAL_BYTES`. The 40 KiB ciphertext cap is
  ingest's (sub-3).

### `store` module — sqlite provider with instance binding + no-resume

Spec §MLS store safety (rev 2, C6): the MLS store holds the sender-ratchet
generation counter, so two live instances sharing one store's contents would
encrypt at the same `(epoch, generation)` — identical AES-128-GCM key AND
nonce (catastrophic). Realistic triggers need no attacker: backup restore,
profile copy, VM snapshot rollback, cloud-synced home dir. Hence:

- `RmpCodec` — `openmls_sqlite_storage::Codec` via canonical rmp-serde bytes
  (same MessagePack convention as farder-crypto's `EventCore`). Errors are
  `RmpCodecError::{Encode, Decode, Crypto}`. **No longer the store's codec** —
  kept for plain encoding; the store uses `SealedRmpCodec`.
- `SealedRmpCodec` — the codec the store actually uses (sub-7a H2): rmp-serde,
  then AES-256-GCM. This file holds the group's ratchet secrets, and it used to
  be plain sqlite, so anyone with the file plus some ciphertext could read the
  channel. **Three things about it are load-bearing and easy to break:**
  - The key is **per store**, published to a thread-local by
    `OpenMlsProvider::storage(&self)` — the accessor every storage operation
    passes through — because `Codec`'s methods are static and cannot take one.
    A plain global would cross-seal two stores alive in one process.
  - The encryption is **deterministic** (SIV nonce derived from the plaintext),
    and must be: `openmls_sqlite_storage` encodes its lookup KEYS through this
    same codec straight into `WHERE key = ?`, so a random nonce makes every
    lookup miss and the store behave as if empty. The price is equality
    leakage, which is acceptable for random secrets and group ids.
  - An unarmed key falls back to a **per-process random** key, never plaintext,
    so tests need no test-only key. A store created under the fallback records
    that key's fingerprint and the next launch refuses loudly (`KeyMismatch`).
- `arm_store_key(key)` / `disarm_store_key()` — the client arms this at the
  identity chokepoint (`identity.rs`'s `store_key`), derived via
  `farder_history::derive_local_key(seed, b"farder-mls-store-v1")`. A path that
  sets the identity WITHOUT arming would create stores under the random fallback
  and be unable to resume them next launch.
- `FarderMlsStore` — sqlite-backed `OpenMlsProvider` (owns the rusqlite
  `Connection` inside a `SqliteStorageProvider<SealedRmpCodec, Connection>`, plus
  `RustCrypto` for crypto/rand). Every credential/group/envelope API takes it
  interchangeably with the in-memory test provider.
- `FarderMlsStore::create(db_path: &Path) -> Result<(Self, [u8; 16])>` —
  creates a brand-new store, generating a random 16-byte `store_instance_id`
  (OS RNG) persisted in a side table `farder_store_meta(instance_id BLOB NOT
  NULL)`. **Fails if `db_path` already exists** (creating over an existing
  file — including a poisoned store with stripped metadata — is exactly the
  silent-recreate hazard the no-resume rule forbids; use a fresh path).
- `store_instance_hash(&self) -> [u8; 32]` — SHA-256 of the raw id: the value
  sub-2 publishes in `MlsKeyPackagePublished` and carries on every
  `MlsCommit`/`MlsLeafConfirmed`. The raw id never leaves the store.
- `FarderMlsStore::resume(db_path, expected_instance_hash: &[u8; 32]) -> Result<Self, StoreResumeError>`
  — opens WITHOUT sqlite's create flag and verifies the instance binding
  **before any write** (including migrations). `StoreResumeError`:
  - `InstanceMismatch` — the persisted id doesn't hash to the expected value
    (cloned/restored/foreign store).
  - `MissingInstanceId` — no/ambiguous/malformed instance metadata
    (poisoned-store posture; also returned for zero or multiple meta rows or
    a wrong-sized blob).
  - `Io` — the store can't be read at all (missing file, corruption, ...).
  - `KeyMismatch` — the values were sealed under a different at-rest key, or the
    store predates at-rest encryption (no key fingerprint at all). Checked
    against the AMBIENT armed key, never the thread-local — comparing the
    thread-local would pit the store against itself and never fire. Terminal:
    re-provision, or recreate the channel for a pre-encryption store.

  **`InstanceMismatch`/`MissingInstanceId` are terminal for that store: the
  caller must self-`DeviceRevoked` and re-provision as a fresh device (sub-5
  behavior). This crate never silently re-creates or resumes.** Rule 3 of the
  spec (non-portable directory placement, backup exclusion, recovery-UI copy)
  is the client crate's job (sub-4), not this crate's.

---

## Dependency pinning (deliberate)

`openmls =0.9.2` (feature `0-8-1-storage-format`), `openmls_rust_crypto =0.6.0`,
`openmls_traits =0.6.0`, `openmls_sqlite_storage =0.3.0` are all `=`-pinned:
OpenMLS is pre-1.0 and each minor release has broken APIs. Do not bump these
casually — the wrapper surface was written against these exact versions.

**Storage format (2026-12-20, 0.8.1 -> 0.9.2).** Devices hold group state
written by openmls 0.8.1 through `SealedRmpCodec` (rmp-serde). openmls 0.9
renumbered the integer storage tags of some enum variants (openmls #2034;
`ProposalType`, `CredentialType`, `ExtensionType` and their GREASE/custom/
unknown variants) and its `0-8-1-storage-format` feature restores the 0.8.1
serde derive. That renumbering only matters to codecs that write variant
*indices* (bincode, postcard). rmp-serde, as `SealedRmpCodec` uses it
(`rmp_serde::to_vec`), writes variant *names*: measured 2026-12-20,
`ProposalType::SelfRemove`, `CredentialType::Other(0xf000)` and
`ExtensionType::Unknown(0xf000)` encode to identical bytes with the feature on
and off. So the tag change does not affect Farder's stores. The feature is
still enabled, so openmls serializes with exactly the 0.8.1 derive; if the
codec ever changes to an index-based format, revisit this before shipping. `tests/storage_compat_0_8_1.rs` resumes real stores and
in-flight wire bytes generated on 0.8.1 (`tests/fixtures/openmls-0.8.1/`, never
regenerate on a newer openmls) and checks they still open, process, settle and
keep working.

**openmls 0.9 own-echo results.** Processing this device's own sealed message
now returns `ProcessedMessageContent::OwnPrivateMessage` and its own pending
commit returns `OwnPendingCommit` (0.8.1 returned errors). `open_message` and
`process_commit` match both explicitly and still refuse them: own messages are
rendered from the local send record, own commits are settled via the chain.

## Integration map

- **farder-crypto** — supplies `Keypair`/`PublicKey`/`DeviceCert`/`device_id`;
  the MLS leaf will sign with the same Ed25519 device subkey that signs log
  events (judged safe: disjoint signed-byte domains).
- **`tests/fold_chain.rs`** — the sub-2 integration proof that this crate's real
  values satisfy farder-crypto's blind fold: real `CommitOutcome` +
  `epoch_authenticator()` become `MlsCommit` events, real KeyPackages become
  `MlsKeyPackagePublished` events, real `JoinInfo` becomes `MlsLeafConfirmed`,
  and `LogState` accepts the whole chain (and rejects a tampered
  `prev_epoch_authenticator`). See `docs/modules/crypto.md` §"Rung-2 purity +
  checkpoint composability".
- **`tests/ciphertext_cap.rs`** — the sub-3 measurement that pins
  `farder_crypto::event_log::MAX_E2EE_CIPHERTEXT_BYTES`. The server enforces a
  ciphertext cap it cannot compute (it never links this crate), so the cap is
  measured here rather than assumed: a real two-member group seals a real
  maximum-legal envelope (`MAX_CONTENT_CHARS` 4-byte characters, landing on the
  top `PADDING_BUCKETS` entry) through the real `seal_message` path, and the
  sealed bytes must both fit the cap and **exceed** the padding bucket — the
  second assertion is what keeps the constant's headroom justified. Measured
  2026-07-29: 41125 bytes for a 40960-byte bucket.
- **Workspace note:** `openmls_sqlite_storage 0.3` requires `rusqlite 0.37`;
  because cargo allows only one `links = "sqlite3"` native lib per graph, the
  whole workspace (`farder-node`, `farder-notify`, `farder-server`,
  `farder-history`, `farder-replica`, the root dev-dependency) is harmonized on
  rusqlite 0.37.

## Known gotchas

- OpenMLS (0.8.1 and still 0.9.2) gates `MlsGroup::tree_hash()`/`export_group_context()` behind
  its `test-utils` feature, so `MlsChannelGroup` **caches** the current tree
  hash, maintained via ungated paths (`StagedWelcome::group_context()`,
  `StagedCommit::group_context()`, and `export_group_info` at creation).
  `MlsChannelGroup::load` (the store-resume path) re-derives the cache via a
  signed `export_group_info` — which is why it takes the device signer.
- OpenMLS 0.8.1 had (0.9.2 no longer has; the containment stays as a backstop) `debug_assert!(false, "Ciphertext decryption failed")` on
  AEAD failure (`framing/private_message_in.rs`), which would make a
  tampered/undecryptable `PrivateMessage` **panic** inside `process_message`
  in debug builds (`cargo test`, `npm run tauri dev`) where release builds
  return a clean `Err`. Because these bytes are attacker-suppliable (sub-4
  feeds server input here), the panic is **contained inside this crate**:
  `open_message` and `process_commit` route through
  `group::process_message_contained`, which `catch_unwind`s and converts any
  panic to `Err` — consumers (sub-3/4) get the same clean `Err` in both build
  profiles and need no special handling. The tamper test asserts this
  contained-Err contract directly (no `catch_unwind` at the call site).
- Opening a sealed message **consumes** that generation's decryption key
  (forward secrecy): the same ciphertext cannot be opened twice by the same
  member, and a failed AEAD attempt also burns the key. Callers must not
  retry `open_message` on the same bytes expecting a different outcome.
- Everything here is synchronous plain-library code; async callers must use
  `spawn_blocking` (caller policy, not this crate's).
- The server must never grow a dependency on this crate — E2EE group keys are
  client-only by design.
