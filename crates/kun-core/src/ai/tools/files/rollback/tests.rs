use super::*;
use kun_proto::SwitchStrategy;

const PATH: &str = "/srv/app.conf";
const OLD: &str = "port=80\ntoken=original-secret\n";
const NEW: &str = "port=81\ntoken=replacement-secret\n";

async fn publish(known_hosts: PathBuf) -> (ToolTarget, AiFileRollback) {
    let mut route = transport::rollback_fixture(&known_hosts, OLD).await;
    route.target.id = "fixture-id".into();
    let target = ToolTarget {
        route,
        known_hosts,
        switch: Some((
            switch_user::SwitchPlan::new(SwitchStrategy::Sudo, "deploy"),
            None,
        )),
    };
    let call = AiToolCall::WriteFile {
        remote_path: PATH.into(),
        content: NEW.into(),
        switch_action_id: Some("switch-deploy".into()),
        backup: true,
        overwrite: true,
        reason: "edit".into(),
    };
    let cancel = AtomicBool::new(false);
    let approved = preview(&target, &call, &cancel).await.unwrap();
    let result = execute(&target, &call, &cancel, Some(&approved))
        .await
        .unwrap();
    assert!(
        serde_json::to_value(&result)
            .unwrap()
            .get("rollback")
            .is_none()
    );
    let receipt = result.rollback.unwrap();
    assert_eq!(receipt.user(), "deploy");
    assert_eq!(receipt.connection_id(), "fixture-id");
    assert_ne!(receipt.backup_path(), "/srv/app.conf.bak");
    assert_eq!(
        receipt.read_call().switch_action_id(),
        Some("switch-deploy")
    );
    (target, receipt)
}

#[tokio::test]
async fn reviewed_rollback_restores_exact_bytes_and_backs_up_the_replaced_version() {
    let dir = tempfile::tempdir().unwrap();
    let (target, receipt) = publish(dir.path().join("known_hosts")).await;
    let cancel = AtomicBool::new(false);
    let approved = review(&target, receipt.clone(), &cancel).await.unwrap();
    assert!(approved.diff().contains("- port=81"));
    assert!(approved.diff().contains("+ port=80"));
    assert!(!approved.diff().contains("secret"));
    assert!(!format!("{receipt:?}").contains("secret"));
    let saved = apply(&target, &approved, &cancel).await.unwrap();
    assert_ne!(saved, receipt.backup_path());
    let channel = open(&target, &cancel).await.unwrap();
    for (p, expected) in [
        (PATH, OLD),
        (receipt.backup_path(), OLD),
        (&saved, NEW),
        ("/srv/app.conf.bak", "earlier backup"),
    ] {
        assert_eq!(channel.inspect(p).await.unwrap().unwrap().1, expected);
    }
    assert_eq!(
        apply(&target, &approved, &cancel).await.unwrap_err(),
        CHANGED
    );
}

#[tokio::test]
async fn rollback_fails_closed_on_cancellation_host_account_file_and_backup_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut target, receipt) = publish(dir.path().join("known_hosts")).await;
    let cancel = AtomicBool::new(false);
    let approved = review(&target, receipt.clone(), &cancel).await.unwrap();
    cancel.store(true, Ordering::Release);
    assert!(apply(&target, &approved, &cancel).await.is_err());
    cancel.store(false, Ordering::Release);
    target.route.target.port += 1;
    assert_eq!(
        apply(&target, &approved, &cancel).await.unwrap_err(),
        IDENTITY_CHANGED
    );
    target.route.target.port -= 1;
    target.switch.as_mut().unwrap().0.target = "root".into();
    assert_eq!(
        apply(&target, &approved, &cancel).await.unwrap_err(),
        IDENTITY_CHANGED
    );
    target.switch.as_mut().unwrap().0.target = "deploy".into();

    let channel = open(&target, &cancel).await.unwrap();
    channel
        .write_reviewed(
            receipt.backup_path(),
            &OLD.replace("80", "82"),
            Some(&approved.backup),
            || true,
        )
        .await
        .unwrap();
    assert_eq!(
        apply(&target, &approved, &cancel).await.unwrap_err(),
        BACKUP_CHANGED
    );
    assert_eq!(channel.inspect(PATH).await.unwrap().unwrap().1, NEW);
    channel
        .write_reviewed(
            PATH,
            &NEW.replace("81", "87"),
            Some(&approved.current),
            || true,
        )
        .await
        .unwrap();
    assert_eq!(
        review(&target, receipt, &cancel).await.unwrap_err(),
        CHANGED
    );
    assert_eq!(
        channel.inspect(PATH).await.unwrap().unwrap().1,
        NEW.replace("81", "87")
    );
}
