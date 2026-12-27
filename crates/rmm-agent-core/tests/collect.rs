//! `Collect` commands: only a verified `inventory` collect fires the trigger.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use ed25519_dalek::{Signer as _, SigningKey};
use rmm_agent_core::blocks::PlatformBlocks;
use rmm_agent_core::commands::{self, Agent, handle};
use rmm_agent_core::patching::ScanTrigger;
use rmm_agent_core::store::{STORE_KEY_FILE, Store};
use rmm_proto::canonical::to_canonical_vec;
use rmm_recipe::result::{ActionResult, Outcome, RejectReason};
use rmm_trust::docs::{Command, CommandBody};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_COMMAND, signing_message,
};
use rmm_trust::keys::{Bytes, PublicKey, Sig64};
use rmm_trust::verify::{DocKind, FixedClock};

const NOW: u64 = 1_800_000_000;
const AGENT_ID: &str = "agent_0000000000000001";
const CLIENT_ID: &str = "client_0000000000000001";
const COMMAND_SEED: [u8; 32] = [0x33; 32];
const ROGUE_SEED: [u8; 32] = [0x44; 32];

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rmm-collect-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn store(dir: &Path) -> Store {
    let key = rmm_platform::keystore_named(dir, STORE_KEY_FILE);
    let store = Store::open(dir, key.as_ref()).expect("open store");
    store
        .trust_put(DocKind::Manifest, &fixture("manifest.env"))
        .expect("manifest");
    store
        .trust_put(DocKind::Revocations, &fixture("revocations.env"))
        .expect("revocations");
    store
}

fn agent() -> Agent {
    let hex = String::from_utf8(fixture("root.pub.hex")).expect("utf8");
    let (roots, threshold) = commands::parse_roots(hex.trim(), None).expect("root key");
    Agent::new(AGENT_ID, CLIENT_ID, [0x55; 32], roots, threshold)
}

fn collect_cmd(n: u8, kind: &str, expires_at: u64) -> Command {
    Command {
        cmd_id: Bytes(vec![n; 16]),
        agent_id: AGENT_ID.into(),
        client_id: CLIENT_ID.into(),
        issued_at: (NOW - 10).min(expires_at - 10),
        expires_at,
        policy_hash: Bytes(vec![0; 32]),
        body: CommandBody::Collect { kind: kind.into() },
    }
}

fn signed(cmd: &Command, seed: [u8; 32]) -> Vec<u8> {
    let payload = to_canonical_vec(cmd).expect("encode");
    let key = SigningKey::from_bytes(&seed);
    let public = PublicKey::from_bytes(&key.verifying_key().to_bytes()).expect("key");
    let sig = key.sign(&signing_message(TYPE_COMMAND, &payload));
    Envelope {
        v: ENVELOPE_VERSION,
        r#type: TYPE_COMMAND.into(),
        payload: Bytes(payload),
        sigs: vec![SigEntry {
            key_id: public.key_id(),
            alg: ALG_ED25519.into(),
            sig: Sig64(sig.to_bytes()),
        }],
    }
    .to_bytes()
    .expect("envelope")
}

fn run(agent: &Agent, store: &Store, env: &[u8]) -> ActionResult {
    let blocks = PlatformBlocks::for_agent(Path::new("."));
    handle(env, agent, store, &blocks, &FixedClock(NOW))
}

/// True when a scan request is pending (consumes it).
async fn fired(agent: &Agent) -> bool {
    tokio::time::timeout(Duration::from_millis(50), agent.inventory.notified())
        .await
        .is_ok()
}

fn assert_rejected(r: &ActionResult, reason: RejectReason) {
    assert_eq!(r.outcome, Outcome::Rejected);
    assert_eq!(r.reason, Some(reason));
}

#[tokio::test]
async fn valid_inventory_collect_fires_trigger() {
    let (tmp, agent) = (TempDir::new(), agent());
    let store = store(&tmp.0);
    let r = run(
        &agent,
        &store,
        &signed(&collect_cmd(1, "inventory", NOW + 590), COMMAND_SEED),
    );
    assert_eq!(r.outcome, Outcome::Succeeded);
    assert!(r.stages.is_empty());
    assert!(fired(&agent).await);
}

#[tokio::test]
async fn other_kind_is_rejected_without_trigger() {
    let (tmp, agent) = (TempDir::new(), agent());
    let store = store(&tmp.0);
    let r = run(
        &agent,
        &store,
        &signed(&collect_cmd(2, "processes", NOW + 590), COMMAND_SEED),
    );
    assert_rejected(&r, RejectReason::Validation);
    assert!(!fired(&agent).await);
}

#[tokio::test]
async fn updates_collect_needs_support_for_updates() {
    let (tmp, mut agent) = (TempDir::new(), agent());
    let store = store(&tmp.0);
    let cmd = |n| signed(&collect_cmd(n, "updates", NOW + 590), COMMAND_SEED);
    assert_rejected(&run(&agent, &store, &cmd(6)), RejectReason::Validation);

    agent.updates = Some(ScanTrigger::default());
    assert_eq!(run(&agent, &store, &cmd(7)).outcome, Outcome::Succeeded);
    let apps = signed(&collect_cmd(8, "updates_winget", NOW + 590), COMMAND_SEED);
    assert_eq!(run(&agent, &store, &apps).outcome, Outcome::Succeeded);
    assert!(!fired(&agent).await);
}

#[tokio::test]
async fn wrong_key_expired_and_replayed_do_not_fire() {
    let (tmp, agent) = (TempDir::new(), agent());
    let store = store(&tmp.0);

    let r = run(
        &agent,
        &store,
        &signed(&collect_cmd(3, "inventory", NOW + 590), ROGUE_SEED),
    );
    assert_rejected(&r, RejectReason::BadSignature);

    let r = run(
        &agent,
        &store,
        &signed(&collect_cmd(4, "inventory", NOW - 400), COMMAND_SEED),
    );
    assert_rejected(&r, RejectReason::Expired);
    assert!(!fired(&agent).await);

    let ok = signed(&collect_cmd(5, "inventory", NOW + 590), COMMAND_SEED);
    assert_eq!(run(&agent, &store, &ok).outcome, Outcome::Succeeded);
    assert!(fired(&agent).await);
    assert_rejected(&run(&agent, &store, &ok), RejectReason::Replay);
    assert!(!fired(&agent).await);
}
