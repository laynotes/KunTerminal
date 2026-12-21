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
        assert_eq!(test_source(&key, None).unwrap_err(), INVALID_KEY);
        assert_eq!(
            test_source(&key, Some(&mirrors::builtin()[0])).unwrap_err(),
            INVALID_KEY
        );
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

#[tokio::test]
async fn interrupted_package_continues_on_a_mirror_and_reports_the_source() {
    use transport::{Access, Failure};
    let update = verified(&fixture("1.0.12"), "1.0.11").unwrap().unwrap();
    let cutoff = BODY.len() / 3;
    let mirrors = &[Mirror::custom("https://mirror.example.org/gh").unwrap()];
    let mut bytes = Vec::new();
    let events = std::cell::RefCell::new(Vec::new());
    let mut calls = 0;
    download_candidates(
        &update,
        &public(),
        &Sources::github_first(mirrors),
        &mut bytes,
        |event| events.borrow_mut().push(event),
        async |url, access, partial, report| {
            calls += 1;
            match calls {
                1 => {
                    assert_eq!(url, update.url);
                    assert!(partial.is_empty());
                    partial.extend_from_slice(&BODY[..cutoff]);
                    report(cutoff as u64);
                    Err(Failure::Retry("stream interrupted".into()))
                }
                2 => {
                    assert!(matches!(access, Access::GitHub));
                    assert_eq!(&partial[..], &BODY[..cutoff]);
                    Err(Failure::Retry("no progress".into()))
                }
                3 => {
                    assert_eq!(url, mirrors[0].url_for(&update.url));
                    assert_eq!(&partial[..], &BODY[..cutoff]);
                    partial.extend_from_slice(&BODY[cutoff..]);
                    report(update.size);
                    Ok(true)
                }
                _ => panic!("retried a completed package"),
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(bytes, BODY);
    assert_eq!(calls, 3);
    let events = events.into_inner();
    assert_eq!(
        events[2],
        DownloadProgress {
            source: "GitHub".into(),
            bytes: cutoff as u64,
            attempt: 2
        }
    );
    assert_eq!(
        events[3],
        DownloadProgress {
            source: mirrors[0].name.clone(),
            bytes: cutoff as u64,
            attempt: 1
        }
    );
    assert_eq!(events.last().unwrap().bytes, update.size);
}

#[tokio::test]
async fn rejected_range_keeps_the_prefix_for_the_next_source_and_slices_are_not_retries() {
    let update = verified(&fixture("1.0.12"), "1.0.11").unwrap().unwrap();
    let mirrors = &mirrors::builtin()[..1];
    let mut bytes = BODY[..3].to_vec();
    let mut calls = 0;
    download_candidates(
        &update,
        &public(),
        &Sources::github_first(mirrors),
        &mut bytes,
        |event| assert_eq!(event.attempt, 1),
        async |_, access, partial, _| {
            calls += 1;
            if matches!(access, transport::Access::GitHub) {
                return Err(transport::Failure::Restart("range rejected".into()));
            }
            let offset = partial.len();
            assert!(offset >= 3);
            partial.extend_from_slice(&BODY[offset..(offset + 10).min(BODY.len())]);
            Ok(true)
        },
    )
    .await
    .unwrap();
    assert_eq!(calls, 1 + (BODY.len() - 3).div_ceil(10));
    assert_eq!(bytes, BODY);
}

#[tokio::test]
async fn retry_keeps_only_a_matching_partial_package_and_stops_when_cancelled() {
    use transport::Failure;
    let update = verified(&fixture("1.0.12"), "1.0.11").unwrap().unwrap();
    let mut resume = DownloadResume::default();
    resume.prepare(&update);
    let mut calls = 0;
    let error = download_candidates(
        &update,
        &public(),
        &Sources::github_first(&[]),
        &mut resume.bytes,
        |_| {},
        async |_, _, partial, _| {
            calls += 1;
            partial.push(BODY[partial.len()]);
            Err(Failure::Retry("interrupted".into()))
        },
    )
    .await
    .unwrap_err();
    assert_eq!(calls, 3);
    assert_eq!(error, "interrupted");
    resume.prepare(&update);
    assert_eq!(resume.len(), 3);
    download_candidates(
        &update,
        &public(),
        &Sources::github_first(&[]),
        &mut resume.bytes,
        |_| {},
        async |_, _, partial, _| {
            assert_eq!(partial.len(), 3);
            partial.extend_from_slice(&BODY[3..]);
            Ok(true)
        },
    )
    .await
    .unwrap();
    assert_eq!(resume.bytes, BODY);
    resume.bytes.truncate(3);
    let mut replacement = update.clone();
    replacement.sha256 = "a".repeat(64);
    resume.prepare(&replacement);
    assert!(resume.is_empty());
    resume.bytes.extend_from_slice(&BODY[..3]);
    let dir = tempfile::tempdir().unwrap();
    let result = download_resumable(
        &replacement,
        &public(),
        dir.path(),
        &AtomicBool::new(true),
        &Sources::github_first(&[]),
        &mut resume,
        |_| panic!("reported progress after cancellation"),
    );
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(resume.is_empty());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[tokio::test]
async fn bad_prefix_or_rejected_range_gets_one_clean_attempt_before_publication() {
    use transport::Failure;
    let update = verified(&fixture("1.0.12"), "1.0.11").unwrap().unwrap();
    for reject in [false, true] {
        let mut bytes = b"bad".to_vec();
        let mut calls = 0;
        download_candidates(
            &update,
            &public(),
            &Sources::github_first(&[]),
            &mut bytes,
            |_| {},
            async |_, _, partial, _| {
                calls += 1;
                if calls == 1 && reject {
                    return Err(Failure::Restart("range rejected".into()));
                }
                if calls == 2 {
                    assert!(partial.is_empty());
                }
                partial.extend_from_slice(&BODY[partial.len()..]);
                Ok(true)
            },
        )
        .await
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(bytes, BODY);
    }
    let mut calls = 0;
    let mut bytes = Vec::new();
    let error = download_candidates(
        &update,
        &public(),
        &Sources::github_first(mirrors::builtin()),
        &mut bytes,
        |_| {},
        async |_, _, partial, _| {
            calls += 1;
            partial.resize(BODY.len(), 0);
            Ok(true)
        },
    )
    .await
    .unwrap_err();
    assert!(error.contains("SHA-256"));
    assert!(bytes.is_empty());
    assert_eq!(
        calls, 1,
        "a failed full GitHub package must not trigger fallback"
    );
}

#[tokio::test]
async fn mirror_first_check_respects_position_and_trust_of_each_source() {
    use transport::Failure;
    let sources = Sources::resolve(
        &[
            "gh-proxy-org".into(),
            "github".into(),
            "gh-proxy-com".into(),
        ],
        &[],
        &[],
    );
    let mut visited = Vec::new();
    let result = check_candidates(&sources, async |mirror| {
        let id = mirror.map_or("github", |m| m.id.as_ref());
        visited.push(id.to_owned());
        match id {
            "gh-proxy-org" => Err(Failure::Stop("invalid manifest signature".into())),
            "github" => Err(Failure::Retry("timeout".into())),
            "gh-proxy-com" => Ok(CheckedManifest::Verified(
                verified(&fixture("1.0.12"), "1.0.11").unwrap(),
            )),
            _ => panic!("unexpected source"),
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(visited, ["gh-proxy-org", "github", "gh-proxy-com"]);
    assert_eq!(result.version, "1.0.12");

    // A valid first mirror must not trigger an additional direct request.
    check_candidates(&sources, async |mirror| {
        assert_eq!(mirror.unwrap().id, "gh-proxy-org");
        Ok(CheckedManifest::Verified(None))
    })
    .await
    .unwrap();

    let error = check_candidates(&sources, async |mirror| match mirror {
        Some(m) if m.id == "gh-proxy-org" => Ok(CheckedManifest::Missing),
        None => Err(Failure::Stop("invalid signature from GitHub".into())),
        _ => panic!("must not bypass a direct verification failure"),
    })
    .await
    .unwrap_err();
    assert_eq!(error, "invalid signature from GitHub");
}

#[tokio::test]
async fn custom_mirror_can_start_a_resume_before_github() {
    let update = verified(&fixture("1.0.12"), "1.0.11").unwrap().unwrap();
    let sources = Sources::resolve(
        &["custom:https://first.example/gh".into(), "github".into()],
        &["https://first.example/gh".into()],
        &[],
    );
    let mut bytes = BODY[..3].to_vec();
    let events = std::cell::RefCell::new(Vec::new());
    download_candidates(
        &update,
        &public(),
        &sources,
        &mut bytes,
        |progress| events.borrow_mut().push((progress.source, progress.bytes)),
        async |url, access, partial, _| {
            assert_eq!(partial, &BODY[..3]);
            if matches!(access, transport::Access::Mirror(_)) {
                assert_eq!(url, format!("https://first.example/gh/{}", update.url));
                return Err(transport::Failure::Retry("unreachable".into()));
            }
            assert_eq!(url, update.url);
            partial.extend_from_slice(&BODY[3..]);
            Ok(true)
        },
    )
    .await
    .unwrap();
    assert_eq!(bytes, BODY);
    assert_eq!(
        events.into_inner(),
        [("first.example/gh".into(), 3), ("GitHub".into(), 3)]
    );
}
