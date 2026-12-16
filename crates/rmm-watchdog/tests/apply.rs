//! Independent release verification and slot install, against the golden
//! fixtures from `cargo run -p xtask -- action-fixtures`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use rmm_trust::keys::PublicKey;
use rmm_watchdog::apply::{self, ApplyReject, Staged};
use rmm_watchdog::state::{Load, Slot, State};
use rmm_watchdog::{AGENT_FILE, hex, parse_roots};
use sha2::{Digest, Sha256};

/// Fixture time (see tests/fixtures/README.md).
const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;
const PLATFORM: &str = "linux-x86_64";

fn fixture(name: &str) -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn roots() -> Vec<PublicKey> {
    let hex = String::from_utf8(fixture("root.pub.hex")).expect("utf8");
    parse_roots(&hex, None).expect("roots").0
}

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rmm-wd-apply-{}-{}-{name}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bootstrap")).expect("mkdir");
        fs::write(dir.join("bootstrap").join(AGENT_FILE), BOOTSTRAP).expect("bootstrap");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                dir.join("bootstrap").join(AGENT_FILE),
                fs::Permissions::from_mode(0o755),
            )
            .expect("chmod");
        }
        Self(dir)
    }

    fn pending(&self) -> PathBuf {
        self.0.join(apply::PENDING_DIR)
    }

    /// Stage `release` with `artifact` (and the fixture manifest), READY last.
    fn stage(&self, release: &[u8], artifact: &[u8]) {
        let p = self.pending();
        fs::create_dir_all(&p).expect("mkdir pending");
        fs::write(p.join(apply::MANIFEST_FILE), fixture("manifest.env")).expect("manifest");
        fs::write(p.join(apply::REVOCATIONS_FILE), fixture("revocations.env"))
            .expect("revocations");
        fs::write(p.join(apply::RELEASE_FILE), release).expect("release");
        fs::write(p.join(apply::ARTIFACT_FILE), artifact).expect("artifact");
        fs::write(p.join(apply::READY_FILE), b"").expect("ready");
    }

    fn check(&self, state: &mut State) -> Result<Option<Staged>, ApplyReject> {
        self.check_at(state, NOW, &roots(), 1, PLATFORM)
    }

    fn check_at(
        &self,
        state: &mut State,
        now: u64,
        roots: &[PublicKey],
        threshold: u8,
        platform: &str,
    ) -> Result<Option<Staged>, ApplyReject> {
        apply::check_pending(&self.0, roots, threshold, platform, state, now)
    }

    /// Replace one staged file with a fixture.
    fn restage(&self, file: &str, fixture_name: &str) {
        fs::write(self.pending().join(file), fixture(fixture_name)).expect("restage");
    }

    /// Stage, check and assert the reject reason and that pending/ is gone.
    fn rejects(&self, state: &State, release: &[u8], artifact: &[u8], want: ApplyReject) {
        self.stage(release, artifact);
        assert_eq!(self.check(&mut state.clone()), Err(want));
        assert!(!self.pending().exists(), "{want}: pending/ must be deleted");
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const BOOTSTRAP: &[u8] = b"#!/bin/sh\necho 'rmm-agent 0.1.0'\n";

fn fresh() -> State {
    State::bootstrap("0.1.0".into())
}

fn good() -> Vec<u8> {
    fixture("agent-0.1.1.sh")
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

#[test]
fn nothing_staged_or_not_ready_is_left_alone() {
    let r = Root::new("noop");
    assert_eq!(r.check(&mut fresh()), Ok(None));
    r.stage(&fixture("release-0.1.1.env"), &good());
    fs::remove_file(r.pending().join(apply::READY_FILE)).expect("rm READY");
    assert_eq!(r.check(&mut fresh()), Ok(None));
    assert!(
        r.pending().join(apply::RELEASE_FILE).exists(),
        "kept while incomplete"
    );
}

#[test]
fn ready_without_release_is_no_pending() {
    let r = Root::new("nopending");
    r.stage(&fixture("release-0.1.1.env"), &good());
    fs::remove_file(r.pending().join(apply::RELEASE_FILE)).expect("rm");
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::NoPending));
    assert!(!r.pending().exists());

    r.stage(&fixture("release-0.1.1.env"), &good());
    fs::remove_file(r.pending().join(apply::ARTIFACT_FILE)).expect("rm");
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::NoPending));
    assert_eq!(ApplyReject::NoPending.reason(), "no_pending");
}

#[test]
fn manifest_must_chain_to_compiled_roots() {
    let r = Root::new("manifest");
    r.stage(&fixture("release-0.1.1.env"), &good());
    fs::write(r.pending().join(apply::MANIFEST_FILE), b"garbage").expect("write");
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::BadManifest));
    assert!(!r.pending().exists());

    // One root signature does not meet a compiled threshold of 2.
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert_eq!(
        r.check_at(&mut fresh(), NOW, &roots(), 2, PLATFORM),
        Err(ApplyReject::BadManifest)
    );
    // No compiled roots at all.
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert_eq!(
        r.check_at(&mut fresh(), NOW, &[], 0, PLATFORM),
        Err(ApplyReject::BadManifest)
    );
    assert_eq!(ApplyReject::BadManifest.reason(), "bad_manifest");
}

#[test]
fn wrong_role_and_tampered_envelopes_are_bad_release() {
    let r = Root::new("badrelease");
    r.rejects(
        &fresh(),
        &fixture("release-wrong-role.env"),
        &good(),
        ApplyReject::BadRelease,
    );
    let mut flipped = fixture("release-0.1.1.env");
    let at = flipped.len() - 70; // one bit inside the signature entry
    flipped[at] ^= 1;
    r.rejects(&fresh(), &flipped, &good(), ApplyReject::BadRelease);
    r.rejects(&fresh(), b"not cbor", &good(), ApplyReject::BadRelease);
    assert_eq!(ApplyReject::BadRelease.reason(), "bad_release");
}

#[test]
fn expired_release_is_rejected() {
    let r = Root::new("expired");
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert_eq!(
        r.check_at(&mut fresh(), NOW + 31 * DAY, &roots(), 1, PLATFORM),
        Err(ApplyReject::Expired)
    );
    assert!(!r.pending().exists());
    assert_eq!(ApplyReject::Expired.reason(), "expired");
}

#[test]
fn downgrade_and_equal_versions_are_rejected() {
    let r = Root::new("downgrade");
    // 0.1.0 equals the bootstrap version.
    r.rejects(
        &fresh(),
        &fixture("release-downgrade.env"),
        &good(),
        ApplyReject::Downgrade,
    );
    // Higher seq than the floor, lower version than the active one.
    let mut s = fresh();
    s.active = Slot::A;
    s.active_version = "0.1.1".into();
    s.release_seq_floor = 2;
    r.rejects(
        &s,
        &fixture("release-downgrade.env"),
        &good(),
        ApplyReject::Downgrade,
    );
    assert_eq!(ApplyReject::Downgrade.reason(), "downgrade");
}

#[test]
fn seq_at_or_below_floor_is_replayed() {
    let r = Root::new("replay");
    let mut s = fresh();
    s.release_seq_floor = 2;
    r.rejects(
        &s,
        &fixture("release-0.1.1.env"),
        &good(),
        ApplyReject::ReplayedSeq,
    );
    assert_eq!(ApplyReject::ReplayedSeq.reason(), "replayed_seq");
}

#[test]
fn missing_platform_is_rejected() {
    let r = Root::new("platform");
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert_eq!(
        r.check_at(&mut fresh(), NOW, &roots(), 1, "plan9-x86_64"),
        Err(ApplyReject::NoArtifactForPlatform)
    );
    assert_eq!(
        ApplyReject::NoArtifactForPlatform.reason(),
        "no_artifact_for_platform"
    );
}

#[test]
fn artifact_size_and_hash_must_match() {
    let r = Root::new("hash");
    let mut longer = good();
    longer.push(b'\n');
    r.rejects(
        &fresh(),
        &fixture("release-0.1.1.env"),
        &longer,
        ApplyReject::SizeMismatch,
    );
    let mut flipped = good();
    flipped[0] ^= 1;
    r.rejects(
        &fresh(),
        &fixture("release-0.1.1.env"),
        &flipped,
        ApplyReject::HashMismatch,
    );
    // A validly signed release whose hash does not match the file.
    r.rejects(
        &fresh(),
        &fixture("release-tampered-hash.env"),
        &good(),
        ApplyReject::HashMismatch,
    );
    assert_eq!(ApplyReject::SizeMismatch.reason(), "size_mismatch");
    assert_eq!(ApplyReject::HashMismatch.reason(), "hash_mismatch");
}

#[test]
fn known_bad_hash_is_rejected() {
    let r = Root::new("knownbad");
    let mut s = fresh();
    s.bad_hashes.push(hex(&sha(&good())));
    r.rejects(
        &s,
        &fixture("release-0.1.1.env"),
        &good(),
        ApplyReject::KnownBad,
    );
    assert_eq!(ApplyReject::KnownBad.reason(), "known_bad");
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out: Vec<_> = fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| {
            let p = e.expect("entry").path();
            let b = fs::read(&p).expect("read");
            (p, b)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn valid_release_installs_into_inactive_slot_as_trial() {
    let r = Root::new("install");
    let before = snapshot(&r.0.join("bootstrap"));
    let mut state = fresh();
    r.stage(&fixture("release-0.1.1.env"), &good());
    let staged = r.check(&mut state).expect("verify").expect("staged");
    assert_eq!(
        staged,
        Staged {
            version: "0.1.1".into(),
            sha256: sha(&good()),
            size: good().len() as u64,
            release_seq: 2,
        }
    );

    let slot = apply::install(&r.0, &mut state, &staged, NOW).expect("install");
    assert_eq!(slot, Slot::A);
    let bin = Slot::A.binary(&r.0);
    assert_eq!(fs::read(&bin).expect("slot binary"), good());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&bin).expect("meta").permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "slot binary is executable");
    }
    assert!(!Slot::A.dir(&r.0).join(format!("{AGENT_FILE}.tmp")).exists());
    assert!(!r.pending().exists(), "pending/ consumed");

    let trial = state.trial.clone().expect("trial set");
    assert_eq!(
        (trial.slot, trial.version.as_str(), trial.started_at),
        (Slot::A, "0.1.1", NOW)
    );
    assert_eq!(trial.sha256, hex(&sha(&good())));
    assert_eq!(
        (state.active, state.release_seq_floor),
        (Slot::Bootstrap, 2)
    );
    assert_eq!(
        State::load(&r.0).expect("load"),
        (state.clone(), Load::Loaded),
        "trial is durable"
    );
    assert_eq!(
        snapshot(&r.0.join("bootstrap")),
        before,
        "bootstrap untouched"
    );

    // With slot a active, the next release goes to b.
    let mut s = state.clone();
    s.active = Slot::A;
    s.trial = None;
    s.release_seq_floor = 1;
    s.active_version = "0.1.0".into();
    r.stage(&fixture("release-0.1.1.env"), &good());
    let staged = r.check(&mut s).expect("verify").expect("staged");
    assert_eq!(
        apply::install(&r.0, &mut s, &staged, NOW).expect("install"),
        Slot::B
    );
    assert_eq!(fs::read(Slot::B.binary(&r.0)).expect("slot b"), good());
    assert_eq!(
        snapshot(&r.0.join("bootstrap")),
        before,
        "bootstrap untouched"
    );
}

#[test]
fn install_refuses_an_artifact_swapped_after_verification() {
    let r = Root::new("swap");
    let mut state = fresh();
    r.stage(&fixture("release-0.1.1.env"), &good());
    let staged = r.check(&mut state).expect("verify").expect("staged");
    let mut flipped = good();
    flipped[0] ^= 1;
    fs::write(r.pending().join(apply::ARTIFACT_FILE), flipped).expect("swap");
    assert!(apply::install(&r.0, &mut state, &staged, NOW).is_err());
    assert!(!Slot::A.binary(&r.0).exists());
    assert!(state.trial.is_none());
    assert!(!r.pending().exists());
}

#[test]
fn state_round_trips_and_corrupt_state_falls_back_to_bootstrap() {
    let r = Root::new("state");
    let mut s = fresh();
    s.active = Slot::B;
    s.previous = Some(Slot::A);
    s.release_seq_floor = 9;
    s.bad_hashes.push("ab".repeat(32));
    s.save(&r.0).expect("save");
    assert_eq!(State::load(&r.0).expect("load"), (s.clone(), Load::Loaded));
    assert!(!r.0.join("state.json.tmp").exists());

    // A corrupt state.json falls back to the backup, floors included.
    fs::write(r.0.join("state.json"), b"{ not json").expect("corrupt");
    assert_eq!(State::load(&r.0).expect("load"), (s.clone(), Load::Loaded));

    // Neither parses: bootstrap state, reported as corrupt, files untouched.
    fs::write(r.0.join("state.json.bak"), b"{ not json").expect("corrupt");
    let (fallback, how) = State::load(&r.0).expect("load");
    assert_eq!(how, Load::Corrupt);
    assert_eq!(fallback.active, Slot::Bootstrap);
    assert!(fallback.trial.is_none());
    assert_eq!(
        fs::read(r.0.join("state.json")).expect("read"),
        b"{ not json"
    );

    // A lone corrupt backup also freezes; an old-format file loads with floors 0.
    fs::remove_file(r.0.join("state.json")).expect("rm");
    assert_eq!(State::load(&r.0).expect("load").1, Load::Corrupt);
    fs::remove_file(r.0.join("state.json.bak")).expect("rm");
    fs::write(
        r.0.join("state.json"),
        br#"{"active":"a","active_version":"0.1.1","previous":null,"release_seq_floor":2,"bad_hashes":[],"trial":null}"#,
    )
    .expect("old format");
    let (old, how) = State::load(&r.0).expect("load");
    assert_eq!(how, Load::Loaded);
    assert_eq!(
        (
            old.release_seq_floor,
            old.manifest_seq_floor,
            old.revocations_seq_floor
        ),
        (2, 0, 0)
    );
}

#[cfg(unix)]
#[test]
fn missing_state_uses_bootstrap_version() {
    let r = Root::new("bootver");
    assert_eq!(State::load(&r.0).expect("load"), (fresh(), Load::Fresh));
    fs::remove_file(r.0.join("bootstrap").join(AGENT_FILE)).expect("rm");
    assert_eq!(
        State::load(&r.0).expect("load").0.active_version,
        rmm_watchdog::state::UNKNOWN_VERSION
    );
}

#[test]
fn stale_manifest_is_rejected_even_with_a_valid_release() {
    let r = Root::new("stalemanifest");
    let mut s = fresh();
    s.manifest_seq_floor = 3;
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert_eq!(r.check(&mut s), Err(ApplyReject::StaleManifest));
    assert!(!r.pending().exists());
    assert_eq!(s.manifest_seq_floor, 3, "floor never drops");

    // The old manifest still verifies against the roots, so only the floor stops it.
    let mut s = fresh();
    s.manifest_seq_floor = 2;
    r.stage(&fixture("release-0.1.1.env"), &good());
    r.restage(apply::MANIFEST_FILE, "manifest-old.env");
    assert_eq!(r.check(&mut s), Err(ApplyReject::StaleManifest));
    assert_eq!(ApplyReject::StaleManifest.reason(), "stale_manifest");
}

#[test]
fn release_signed_by_a_key_the_new_manifest_revokes_is_rejected() {
    let r = Root::new("revokedkey");
    // Under the old manifest the release verifies, so the floor is what blocks it.
    r.stage(&fixture("release-revoked-key.env"), &good());
    r.restage(apply::MANIFEST_FILE, "manifest-old.env");
    assert!(r.check(&mut fresh()).is_ok());
    let mut s = fresh();
    s.manifest_seq_floor = 2;
    r.stage(&fixture("release-revoked-key.env"), &good());
    r.restage(apply::MANIFEST_FILE, "manifest-old.env");
    assert_eq!(r.check(&mut s), Err(ApplyReject::StaleManifest));
    // Under the current manifest the key is revoked.
    r.rejects(
        &fresh(),
        &fixture("release-revoked-key.env"),
        &good(),
        ApplyReject::BadRelease,
    );
}

#[test]
fn equal_manifest_seq_is_accepted_and_floors_rise_and_persist() {
    let r = Root::new("floors");
    let mut s = fresh();
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert!(r.check(&mut s).expect("verify").is_some());
    assert_eq!((s.manifest_seq_floor, s.revocations_seq_floor), (2, 2));
    // Saved at once: still there after a power loss before install.
    let (loaded, how) = State::load(&r.0).expect("load");
    assert_eq!(how, Load::Loaded);
    assert_eq!(
        (loaded.manifest_seq_floor, loaded.revocations_seq_floor),
        (2, 2)
    );
    assert_eq!(loaded.release_seq_floor, 0);

    // Same manifest and revocation seq as the floors: accepted.
    r.stage(&fixture("release-0.1.1.env"), &good());
    assert!(r.check(&mut s).expect("verify").is_some());
    assert_eq!((s.manifest_seq_floor, s.revocations_seq_floor), (2, 2));

    // A floor raised by a release that is then rejected stays raised.
    let mut s = fresh();
    r.rejects(
        &s,
        &fixture("release-downgrade.env"),
        &good(),
        ApplyReject::Downgrade,
    );
    r.stage(&fixture("release-downgrade.env"), &good());
    assert_eq!(r.check(&mut s), Err(ApplyReject::Downgrade));
    assert_eq!(State::load(&r.0).expect("load").0.manifest_seq_floor, 2);
}

#[test]
fn bad_revocation_lists_are_rejected() {
    let r = Root::new("badrevocations");
    let stage_with = |name: Option<&str>| {
        r.stage(&fixture("release-0.1.1.env"), &good());
        match name {
            Some(n) => r.restage(apply::REVOCATIONS_FILE, n),
            None => fs::remove_file(r.pending().join(apply::REVOCATIONS_FILE)).expect("rm"),
        }
    };
    // Missing, expired, garbage.
    stage_with(None);
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::BadRevocations));
    stage_with(Some("revocations-expired.env"));
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::BadRevocations));
    stage_with(Some("release-0.1.1.env"));
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::BadRevocations));
    // Below the floor, and the floor does not move.
    let mut s = fresh();
    s.revocations_seq_floor = 2;
    stage_with(Some("revocations-old.env"));
    assert_eq!(r.check(&mut s), Err(ApplyReject::BadRevocations));
    assert_eq!(s.revocations_seq_floor, 2);
    // A list whose signature does not verify under the staged manifest.
    let mut bad = fixture("revocations.env");
    let at = bad.len() - 70;
    bad[at] ^= 1;
    r.stage(&fixture("release-0.1.1.env"), &good());
    fs::write(r.pending().join(apply::REVOCATIONS_FILE), bad).expect("write");
    assert_eq!(r.check(&mut fresh()), Err(ApplyReject::BadRevocations));
    assert_eq!(ApplyReject::BadRevocations.reason(), "bad_revocations");
}

#[test]
fn revoked_envelope_or_artifact_is_rejected() {
    let r = Root::new("revoked");
    for list in ["revocations-artifact.env", "revocations-envelope.env"] {
        r.stage(&fixture("release-0.1.1.env"), &good());
        r.restage(apply::REVOCATIONS_FILE, list);
        let mut s = fresh();
        assert_eq!(r.check(&mut s), Err(ApplyReject::Revoked), "{list}");
        assert!(!r.pending().exists());
        assert_eq!(s.revocations_seq_floor, 3, "{list}: floor still raised");
    }
    // An unrelated release is not affected by the artifact-less list.
    r.stage(&fixture("release-silent.env"), &fixture("agent-silent.sh"));
    r.restage(apply::REVOCATIONS_FILE, "revocations-envelope.env");
    assert!(r.check(&mut fresh()).expect("verify").is_some());
    assert_eq!(ApplyReject::Revoked.reason(), "revoked");
    assert_eq!(ApplyReject::StateCorrupt.reason(), "state_corrupt");
}
