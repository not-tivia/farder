//! Stores written by openmls 0.8.1 must keep working after an openmls upgrade.
//!
//! Every Farder device has MLS group state on disk, written through our
//! `SealedRmpCodec` (rmp-serde, sealed with the at-rest key). Any openmls
//! upgrade can change what it stores (0.9 renumbered enum storage tags, openmls
//! #2034; rmp-serde writes variant names so that one does not bite us, see
//! docs/modules/farder-mls.md "Storage format"). Every other test in this repo
//! builds fresh state, so none of them would notice if real devices' groups
//! stopped loading after an upgrade. This one would.
//!
//! `tests/fixtures/openmls-0.8.1/` holds two stores (the group owner and alice)
//! and the wire bytes that were "in flight" when they were saved, all produced by
//! the `generate_fixture` test below while the crate was pinned to
//! openmls 0.8.1. The fixture is checked in; do NOT regenerate it on a newer
//! openmls, or it stops testing the thing it exists for.
//!
//! What was in flight at save time:
//! - `owner_msg.bin`: sealed by the owner at epoch 1, not yet opened by alice.
//! - `alice_msg.bin`: sealed by alice at epoch 1, not yet opened by the owner.
//! - `owner_commit.bin`: the owner's self-update (epoch 1 -> 2), merged by the
//!   owner, not yet processed by alice.
//! - alice's store also holds a STAGED own commit (a self-update she had not
//!   merged), so the pending-commit storage path is covered too.
//! - `carol.db` holds only an UNUSED published KeyPackage (`carol_kp.bin`):
//!   the state most devices are in when they upgrade. Its private init/HPKE keys
//!   are found by a codec-serialized storage key, so a format change would show
//!   up as "not found", not as a decode error.

use std::path::{Path, PathBuf};

use farder_crypto::identity::Keypair;
use farder_mls::credential::{credential_with_key, generate_key_package, DeviceSigner};
use farder_mls::envelope::MessageEnvelope;
use farder_mls::group::{decode_key_package, MlsChannelGroup};
use farder_mls::store::{arm_store_key, FarderMlsStore};
use openmls::prelude::tls_codec::Serialize as TlsSerialize;

const GROUP_ID: &[u8] = b"server-1/channel-compat/generation-0";
const STORE_KEY: [u8; 32] = [0x5a; 32];
const OWNER_ID: [u8; 32] = [0x01; 32];
const OWNER_DEV: [u8; 32] = [0x02; 32];
const ALICE_ID: [u8; 32] = [0x03; 32];
const ALICE_DEV: [u8; 32] = [0x04; 32];
const CAROL_ID: [u8; 32] = [0x05; 32];
const CAROL_DEV: [u8; 32] = [0x06; 32];

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openmls-0.8.1")
}

fn envelope(text: &str) -> MessageEnvelope {
    MessageEnvelope {
        content: text.to_string(),
        attachment_keys: vec![],
        filenames: vec![],
        mimes: vec![],
    }
}

fn instance_hash(name: &str) -> [u8; 32] {
    let hex_str = std::fs::read_to_string(fixture_dir().join(format!("{name}.instance")))
        .expect("read instance hash");
    hex::decode(hex_str.trim())
        .expect("instance hash is hex")
        .try_into()
        .expect("instance hash is 32 bytes")
}

/// Copy a fixture store to a fresh temp path: resuming runs migrations, which
/// write, and the checked-in fixture must stay as 0.8.1 wrote it.
fn working_copy(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "farder-mls-compat-{}-{}",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let dst = dir.join(format!("{name}.db"));
    std::fs::copy(fixture_dir().join(format!("{name}.db")), &dst).expect("copy fixture store");
    dst
}

/// Writes the fixture. Run ONLY on openmls 0.8.1:
/// `cargo test -p farder-mls --test storage_compat_0_8_1 -- --ignored generate_fixture`
#[test]
#[ignore = "writes the checked-in fixture; only meaningful on openmls 0.8.1"]
fn generate_fixture() {
    arm_store_key(STORE_KEY);
    let dir = fixture_dir();
    std::fs::create_dir_all(&dir).expect("fixture dir");
    for f in ["owner.db", "alice.db", "carol.db"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let owner_id = Keypair::from_signing_key_bytes(&OWNER_ID);
    let owner_dev = Keypair::from_signing_key_bytes(&OWNER_DEV);
    let alice_id = Keypair::from_signing_key_bytes(&ALICE_ID);
    let alice_dev = Keypair::from_signing_key_bytes(&ALICE_DEV);

    let (owner_store, _) = FarderMlsStore::create(&dir.join("owner.db")).expect("owner store");
    let (alice_store, _) = FarderMlsStore::create(&dir.join("alice.db")).expect("alice store");

    let mut owner = MlsChannelGroup::create(
        &owner_store,
        &DeviceSigner(&owner_dev),
        credential_with_key(&owner_dev, &owner_id.public_key()),
        GROUP_ID,
    )
    .expect("create group");
    let bundle = generate_key_package(&alice_store, &alice_dev, &alice_id.public_key())
        .expect("alice key package");
    let kp_bytes = bundle.key_package().tls_serialize_detached().expect("kp bytes");
    let kp = decode_key_package(&owner_store, &kp_bytes).expect("decode kp");
    let added = owner
        .add_members(&owner_store, &DeviceSigner(&owner_dev), &[kp])
        .expect("add alice");
    let (mut alice, _) = MlsChannelGroup::join_from_welcome(
        &alice_store,
        added.welcome_bytes.as_deref().expect("welcome"),
    )
    .expect("alice joins");

    // A message both sides have already handled, so the stores hold used
    // secret-tree state, not just a fresh epoch.
    let m0 = owner
        .seal_message(&owner_store, &DeviceSigner(&owner_dev), &envelope("hello from 0.8.1"))
        .expect("seal m0");
    alice.open_message(&alice_store, &m0).expect("alice opens m0");

    // In flight at save time.
    let owner_msg = owner
        .seal_message(&owner_store, &DeviceSigner(&owner_dev), &envelope("owner, sent before the upgrade"))
        .expect("seal owner_msg");
    let alice_msg = alice
        .seal_message(&alice_store, &DeviceSigner(&alice_dev), &envelope("alice, sent before the upgrade"))
        .expect("seal alice_msg");
    let owner_commit = owner
        .self_update(&owner_store, &DeviceSigner(&owner_dev))
        .expect("owner self update");
    let staged = alice
        .self_update_staged(&alice_store, &DeviceSigner(&alice_dev))
        .expect("alice stages a self update");
    assert!(alice.has_staged_own_commit());

    // Carol: published a KeyPackage, never added.
    let carol_id = Keypair::from_signing_key_bytes(&CAROL_ID);
    let carol_dev = Keypair::from_signing_key_bytes(&CAROL_DEV);
    let (carol_store, _) = FarderMlsStore::create(&dir.join("carol.db")).expect("carol store");
    let carol_kp = generate_key_package(&carol_store, &carol_dev, &carol_id.public_key())
        .expect("carol key package")
        .key_package()
        .tls_serialize_detached()
        .expect("carol kp bytes");
    std::fs::write(dir.join("carol_kp.bin"), &carol_kp).unwrap();
    std::fs::write(dir.join("carol.instance"), hex::encode(carol_store.store_instance_hash())).unwrap();

    std::fs::write(dir.join("owner_msg.bin"), &owner_msg).unwrap();
    std::fs::write(dir.join("alice_msg.bin"), &alice_msg).unwrap();
    std::fs::write(dir.join("owner_commit.bin"), &owner_commit.commit_bytes).unwrap();
    std::fs::write(dir.join("owner.instance"), hex::encode(owner_store.store_instance_hash())).unwrap();
    std::fs::write(dir.join("alice.instance"), hex::encode(alice_store.store_instance_hash())).unwrap();
    std::fs::write(
        dir.join("expected.txt"),
        format!(
            "owner_epoch={}\nalice_epoch={}\nalice_staged_epoch={}\n",
            owner.epoch(),
            alice.epoch(),
            staged.outcome.epoch
        ),
    )
    .unwrap();
}

#[test]
fn stores_written_by_openmls_0_8_1_still_load_and_work() {
    arm_store_key(STORE_KEY);
    let dir = fixture_dir();
    let owner_dev = Keypair::from_signing_key_bytes(&OWNER_DEV);
    let alice_dev = Keypair::from_signing_key_bytes(&ALICE_DEV);

    let owner_store = FarderMlsStore::resume(&working_copy("owner"), &instance_hash("owner"))
        .expect("resume the 0.8.1 owner store");
    let alice_store = FarderMlsStore::resume(&working_copy("alice"), &instance_hash("alice"))
        .expect("resume the 0.8.1 alice store");

    let mut owner = MlsChannelGroup::load(&owner_store, &DeviceSigner(&owner_dev), GROUP_ID)
        .expect("load owner group")
        .expect("owner group exists");
    let mut alice = MlsChannelGroup::load(&alice_store, &DeviceSigner(&alice_dev), GROUP_ID)
        .expect("load alice group")
        .expect("alice group exists");
    assert_eq!(owner.epoch(), 2, "owner merged its own self-update before saving");
    assert_eq!(alice.epoch(), 1, "alice had not processed the owner's commit yet");
    assert_eq!(owner.members().expect("owner members").len(), 2);
    assert_eq!(alice.members().expect("alice members").len(), 2);

    // The staged own commit survived: settle it the way rekey.rs does when
    // someone else's commit won the race.
    assert!(alice.has_staged_own_commit(), "alice's staged commit was persisted");
    assert_eq!(alice.staged_own_commit_epoch(), Some(1), "authored at epoch 1");
    alice.discard_staged_own_commit(&alice_store).expect("discard staged commit");
    assert!(!alice.has_staged_own_commit());

    // Messages sealed by 0.8.1 before the upgrade open after it.
    let owner_msg = std::fs::read(dir.join("owner_msg.bin")).unwrap();
    let got = alice.open_message(&alice_store, &owner_msg).expect("alice opens the 0.8.1 message");
    assert_eq!(got.content, "owner, sent before the upgrade");
    let alice_msg = std::fs::read(dir.join("alice_msg.bin")).unwrap();
    let got = owner
        .open_message(&owner_store, &alice_msg)
        .expect("owner opens alice's epoch-1 message from past-epoch secrets");
    assert_eq!(got.content, "alice, sent before the upgrade");

    // A commit built by 0.8.1 processes after the upgrade, and both sides agree.
    let commit = std::fs::read(dir.join("owner_commit.bin")).unwrap();
    alice.process_commit(&alice_store, &commit).expect("alice processes the 0.8.1 commit");
    assert_eq!(alice.epoch(), owner.epoch());
    assert_eq!(alice.epoch_authenticator(), owner.epoch_authenticator());
    assert_eq!(alice.tree_hash(), owner.tree_hash());

    // And the group keeps working on the new version, in both directions,
    // including a fresh commit.
    let sealed = owner
        .seal_message(&owner_store, &DeviceSigner(&owner_dev), &envelope("after the upgrade"))
        .expect("owner seals");
    assert_eq!(alice.open_message(&alice_store, &sealed).expect("alice opens").content, "after the upgrade");
    let update = alice
        .self_update(&alice_store, &DeviceSigner(&alice_dev))
        .expect("alice self-updates on the new version");
    owner.process_commit(&owner_store, &update.commit_bytes).expect("owner processes it");
    assert_eq!(alice.epoch_authenticator(), owner.epoch_authenticator());
    let sealed = alice
        .seal_message(&alice_store, &DeviceSigner(&alice_dev), &envelope("and back"))
        .expect("alice seals");
    assert_eq!(owner.open_message(&owner_store, &sealed).expect("owner opens").content, "and back");

    // Carol's KeyPackage was published under 0.8.1 and never used: adding her
    // now needs her stored private keys to be found and read.
    let carol_store = FarderMlsStore::resume(&working_copy("carol"), &instance_hash("carol"))
        .expect("resume the 0.8.1 carol store");
    let carol_kp = decode_key_package(&owner_store, &std::fs::read(dir.join("carol_kp.bin")).unwrap())
        .expect("carol's 0.8.1 key package decodes");
    let added = owner
        .add_members(&owner_store, &DeviceSigner(&owner_dev), &[carol_kp])
        .expect("add carol");
    alice.process_commit(&alice_store, &added.commit_bytes).expect("alice applies the add");
    let (mut carol, _) = MlsChannelGroup::join_from_welcome(
        &carol_store,
        added.welcome_bytes.as_deref().expect("welcome for carol"),
    )
    .expect("carol joins with the private keys her 0.8.1 store kept");
    assert_eq!(carol.epoch_authenticator(), owner.epoch_authenticator());
    let sealed = owner
        .seal_message(&owner_store, &DeviceSigner(&owner_dev), &envelope("welcome carol"))
        .expect("owner seals for three");
    assert_eq!(carol.open_message(&carol_store, &sealed).expect("carol opens").content, "welcome carol");
    assert_eq!(alice.open_message(&alice_store, &sealed).expect("alice opens").content, "welcome carol");

    // The state written by the new version reloads too.
    drop(owner);
    let owner = MlsChannelGroup::load(&owner_store, &DeviceSigner(&owner_dev), GROUP_ID)
        .expect("reload owner group")
        .expect("owner group still exists");
    assert_eq!(owner.epoch(), alice.epoch());
}
