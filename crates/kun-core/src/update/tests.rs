use super::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};

const BODY: &[u8] = b"example update package";

fn sign(data: &[u8]) -> String {
    let key = SigningKey::from_bytes(&[7; 32]);
    STANDARD.encode(key.sign(data).to_bytes())
}

fn public() -> String {
    STANDARD.encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes())
}

fn fixture(version: &str) -> Value {
    let (target, format, ext) = platform().unwrap();
    json!({
        "version": version,
        "notes":"test",
        "pub_date":"2026-12-19T10:15:30.100Z",
        "platforms": {
            (target): {
                "url":format!("{RELEASES}/download/v{version}/KunTerminal-{version}{ext}"),
                "format":format, "size":BODY.len(), "signature": sign(BODY),
                "sha256":format!("{:x}",Sha256::digest(BODY)),
            }
        }
    })
}

fn verified(json: &Value, current: &str) -> Result<Option<Update>, String> {
    let bytes = serde_json::to_vec_pretty(json).unwrap();
    verify_manifest(&bytes, &format!("{}\n", sign(&bytes)), current, &public())
}

#[test]
fn localized_notes_prefer_english_and_fall_back_to_chinese() {
    let doc = fixture("1.0.10");
    let offer = verified(&doc, "1.0.9").unwrap().unwrap();
    assert_eq!(offer.localized_notes(false), "test");
    assert_eq!(offer.localized_notes(true), "test");

    let mut doc = fixture("1.0.10");
    doc["notes_en"] = json!("english notes");
    let offer = verified(&doc, "1.0.9").unwrap().unwrap();
    assert_eq!(offer.localized_notes(false), "test");
    assert_eq!(offer.localized_notes(true), "english notes");

    doc["notes_en"] = json!("   ");
    let offer = verified(&doc, "1.0.9").unwrap().unwrap();
    assert_eq!(offer.localized_notes(true), "test");
}

#[test]
fn mirror_fallback_errors_report_the_attempted_count() {
    assert_eq!(mirrors_failed("primary".into(), 0), "primary");
    assert_eq!(
        mirrors_failed("primary".into(), 3),
        "primary（已尝试 3 个加速镜像）"
    );
}

#[test]
fn invalid_or_weak_keys_fail_before_any_request() {
    let mut identity = [0; 32];
    identity[0] = 1;
    for key in [
        "".to_owned(),
        "not-a-key".into(),
        STANDARD.encode([0; 32]),
        STANDARD.encode(identity),
        STANDARD.encode([u8::MAX; 32]),
        STANDARD.encode([7; 31]),
    ] {
        assert!(!valid_public_key(&key));
        assert_eq!(check("1.0.3", &key).unwrap_err(), INVALID_KEY);
    }
    assert!(valid_public_key(&public()));
}

#[test]
fn exact_manifest_bytes_are_authenticated_even_for_older_updates() {
    let doc = fixture("1.0.2");
    let bytes = serde_json::to_vec(&doc).unwrap();
    let signature = sign(&bytes);
    assert!(
        verify_manifest(&bytes, &signature, "1.0.3", &public())
            .unwrap()
            .is_none()
    );
    let pretty = serde_json::to_vec_pretty(&doc).unwrap();
    assert!(verify_manifest(&pretty, &signature, "1.0.3", &public()).is_err());
    assert!(verify_manifest(&bytes, "", "1.0.3", &public()).is_err());
    assert!(
        verify_manifest(
            &vec![0; MANIFEST_LIMIT as usize + 1],
            &signature,
            "1.0.3",
            &public()
        )
        .is_err()
    );
}

#[test]
fn stable_releases_follow_semver_and_default_to_unknown_daemon() {
    let mut doc = fixture("1.0.10");
    let offer = verified(&doc, "1.0.9").unwrap().unwrap();
    assert_eq!(offer.daemon_protocol, 0);
    assert_eq!(offer.version, "1.0.10");
    doc["daemon_protocol"] = json!(2);
    assert_eq!(
        verified(&doc, "1.0.10-rc.1")
            .unwrap()
            .unwrap()
            .daemon_protocol,
        2
    );
    for installed in ["2.0.0", "1.0.10", "1.0.10+build42"] {
        assert!(verified(&doc, installed).unwrap().is_none());
    }
    assert!(verified(&fixture("1.0.11-beta.3"), "1.0.9").is_err());
    assert!(verified(&doc, "invalid").is_err());
    doc["platforms"] = json!({});
    assert!(verified(&doc, "1.0.9").is_err());
}

#[test]
fn authenticated_manifest_must_match_the_expected_release_and_platform() {
    let version = "1.0.3";
    let (platform, _, ext) = platform().unwrap();
    for (field, value) in [
        ("url", json!(format!("https://example.com/package{ext}"))),
        (
            "url",
            json!(format!("{RELEASES}/download/v1.0.2/test{ext}")),
        ),
        (
            "url",
            json!(format!("{RELEASES}/download/v1.0.3/../test{ext}")),
        ),
        (
            "url",
            json!(format!("{RELEASES}/download/v1.0.3/test%2fpackage{ext}")),
        ),
        (
            "url",
            json!(format!("{RELEASES}/download/v1.0.3/package.unknown")),
        ),
        ("size", json!(0)),
        ("size", json!(PACKAGE_LIMIT + 1)),
        ("format", json!("unknown")),
        ("sha256", json!("not-a-hash")),
        ("signature", json!("not-signed")),
    ] {
        let mut doc = fixture(version);
        doc["platforms"][platform][field] = value;
        assert!(verified(&doc, "1.0.0").is_err(), "{field}");
    }
}

#[test]
fn only_a_complete_authenticated_package_is_published_to_disk() {
    let key = public();
    let dir = tempfile::tempdir().unwrap();
    let cancelled = AtomicBool::new(false);
    let offer = verified(&fixture("1.0.3"), "1.0.2").unwrap().unwrap();
    let mut corrupt = BODY.to_owned();
    corrupt[0] ^= 1;
    let store =
        |update: &Update, bytes: &[u8]| store_verified(update, &key, bytes, dir.path(), &cancelled);
    assert!(store(&offer, &BODY[..BODY.len() - 1]).is_err());
    assert!(store(&offer, &corrupt).is_err());
    let mut wrong_signature = offer.clone();
    wrong_signature.sha256 = format!("{:x}", Sha256::digest(&corrupt));
    assert!(
        store(&wrong_signature, &corrupt)
            .unwrap_err()
            .contains("签名")
    );
    cancelled.store(true, Ordering::Relaxed);
    assert_eq!(
        download(&offer, &key, dir.path(), &cancelled, |_| panic!(
            "cancelled"
        ))
        .unwrap_err(),
        CANCELLED
    );
    assert_eq!(store(&offer, BODY).unwrap_err(), CANCELLED);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    cancelled.store(false, Ordering::Relaxed);
    let package = store(&offer, BODY).unwrap();
    assert_eq!(std::fs::read(&package).unwrap(), BODY);
    assert!(store(&offer, BODY).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
