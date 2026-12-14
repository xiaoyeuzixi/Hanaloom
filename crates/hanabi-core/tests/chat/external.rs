use super::*;

#[test]
fn external_control_obeys_local_access_and_cannot_reuse_a_revoked_request() {
    let (dir, mut store) = db();
    let path = dir.path().join("chat.db");
    assert_eq!(store.external_mcp_access().unwrap(), ExternalMcpAccess::Off);
    assert!(Store::check_external_mcp_start(&path, false).is_err());
    let missing = dir.path().join("missing.db");
    assert!(Store::check_external_mcp_start(&missing, false).is_err());
    assert!(!missing.exists());
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    Store::check_external_mcp_start(&path, false).unwrap();
    assert!(Store::check_external_mcp_start(&path, true).is_err());
    assert!(store.external_collaboration_epoch(None).is_err());
    let first = input();
    let run = store.begin_chat(first.clone(), "cli".into()).unwrap().run;
    store
        .finish_chat(&run.id, ChatStatus::Completed, "")
        .unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    let incoming = next(&store, &first, "外部补充");
    store
        .set_external_mcp_access(ExternalMcpAccess::Off)
        .unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let origin = |epoch| RunOrigin::External {
        author: "local-client",
        epoch,
        images: &[],
    };
    assert!(
        store
            .start_run(incoming.clone(), "cli".into(), None, origin(epoch))
            .is_err()
    );
    let epoch = store.external_collaboration_epoch(None).unwrap();
    let mut altered = incoming.clone();
    altered.session.members[0].permission = PermissionMode::Full;
    assert!(
        store
            .start_run(altered, "cli".into(), None, origin(epoch))
            .is_err()
    );
    let result = store
        .start_run(incoming.clone(), "cli".into(), None, origin(epoch))
        .unwrap();
    assert!(result.created);
    assert!(
        !store
            .start_run(incoming.clone(), "cli".into(), None, origin(epoch))
            .unwrap()
            .created
    );
    assert!(store.replay_chat(&incoming, RunOrigin::User).is_err());
    let page = store.chat_page(&run.session_id, None).unwrap();
    assert_eq!(page.entries.len(), 2);
    assert!(!page.entries[0].external && page.entries[1].external);
}

#[test]
fn incoming_images_remain_scoped_to_the_external_message() {
    let (_dir, mut store) = db();
    let first = input();
    let run = store.begin_chat(first.clone(), "cli".into()).unwrap().run;
    store
        .finish_chat(&run.id, ChatStatus::Completed, "")
        .unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    let mut incoming = next(&store, &first, "带图片");
    let png = include_bytes!("../../../../app/src-tauri/icons/icon.png");
    let images = [IncomingImage::new(
        Uuid::parse_str(&incoming.request_id).unwrap(),
        0,
        "原图.png".into(),
        png.to_vec(),
    )
    .unwrap()];
    let origin = RunOrigin::External {
        author: "fixture",
        epoch,
        images: &images,
    };
    assert!(
        store
            .start_run(incoming.clone(), "test".into(), None, origin)
            .is_err()
    );
    incoming.image_ids = IncomingImage::ids(&images).unwrap();
    let receipt = store
        .start_run(incoming.clone(), "test".into(), None, origin)
        .unwrap();
    assert!(
        store
            .chat_image_data(&run.id, &incoming.image_ids[0])
            .is_err()
    );
    assert_eq!(
        store
            .chat_image_data(&receipt.run.id, &incoming.image_ids[0])
            .unwrap()
            .bytes,
        png
    );
}
