use super::*;
use crate::ExternalMcpAccess;

#[test]
fn renamed_app_retains_projects_and_disabled_tools_in_existing_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let current = dir.path().join(DATABASE_NAME);
    let previous = dir.path().join("lyra.db");
    assert_eq!(database_path(dir.path()), current);
    let mut store = Store::open(&previous).unwrap();
    let state = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::AddProject {
                path: dir.path().to_string_lossy().into_owned(),
            },
        })
        .unwrap();
    store.connection.execute(
        "UPDATE app_state SET payload=json_set(json_remove(payload,'$.desktopTools.hanaloomTools'),'$.desktopTools.lyraTools',json('false')) WHERE id=1",
        [],
    ).unwrap();
    drop(store);
    assert_eq!(database_path(dir.path()), previous);
    let store = Store::open(&database_path(dir.path())).unwrap();
    let restored = store.snapshot().unwrap();
    assert_eq!(restored.projects, state.projects);
    assert!(!restored.desktop_tools.hanaloom_tools);
    assert!(!store.agent_network_enabled().unwrap());
    assert!(!current.exists());
    Store::open(&current).unwrap();
    assert_eq!(database_path(dir.path()), current);
}

#[test]
fn new_database_starts_with_an_empty_library_and_no_job_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_NAME);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.snapshot().unwrap(), Snapshot::default());
    assert_eq!(store.external_mcp_access().unwrap(), ExternalMcpAccess::Off);
    let count: u32 = store
        .connection
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name LIKE 'task_%'
         OR name LIKE 'swarm_%' OR name LIKE 'legacy_%' OR name='initial_image_refs'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(store.active_work_count().unwrap(), 0);
    drop(store);
    assert_eq!(
        Store::open(&path).unwrap().snapshot().unwrap(),
        Snapshot::default()
    );
}

#[test]
fn committed_reads_stay_consistent_while_writer_is_active() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_NAME);
    Store::open(&path)
        .unwrap()
        .connection
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    let mut writer = Store::open(&path).unwrap();
    writer.connection.busy_timeout(Duration::ZERO).unwrap();
    let readers = ReadStore::new(path);
    let before = writer.snapshot().unwrap();
    let failure = readers.read(|reader| {
        assert_eq!(reader.snapshot_if_changed(None)?, Some(before.clone()));
        writer.apply(Mutation {
            expected_revision: before.revision,
            command: Command::SetMaxConcurrentRuns { limit: 73 },
        })?;
        assert!(reader.snapshot_if_changed(Some(before.revision))?.is_none());
        assert_eq!(
            Store::dispatch_settings(&reader.connection)?,
            (100, before.revision)
        );
        Err::<(), _>(AppError::new("interrupted", "中断读取"))
    });
    assert_eq!(failure.unwrap_err().code, "interrupted");
    readers
        .read(|reader| {
            let updated = reader.snapshot_if_changed(Some(before.revision))?.unwrap();
            assert_eq!(updated.max_concurrent_runs.get(), 73);
            assert_eq!(
                Store::dispatch_settings(&reader.connection)?,
                (73, updated.revision)
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn cached_snapshot_never_leaks_a_rolled_back_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_NAME);
    let store = Store::open(&path).unwrap();
    let mut writer = Store::open(&path).unwrap();
    let before = store.dispatch_snapshot().unwrap();
    assert!(Arc::ptr_eq(&before, &store.dispatch_snapshot().unwrap()));
    store.connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    store.connection.execute(
        "UPDATE app_state SET payload=json_set(payload,'$.revision',?1,'$.maxConcurrentRuns',12)",
        [before.revision+1],
    ).unwrap();
    let pending = store.dispatch_snapshot().unwrap();
    assert_eq!(pending.max_concurrent_runs.get(), 12);
    store.connection.execute_batch("ROLLBACK").unwrap();
    let committed = writer
        .apply(Mutation {
            expected_revision: before.revision,
            command: Command::SetMaxConcurrentRuns { limit: 73 },
        })
        .unwrap();
    assert_eq!(pending.revision, committed.revision);
    let after = store.dispatch_snapshot().unwrap();
    assert_eq!(*after, committed);
    assert_eq!(before.max_concurrent_runs.get(), 100);
    assert!(Arc::ptr_eq(&after, &store.dispatch_snapshot().unwrap()));
}

#[test]
fn read_connection_reuses_only_the_revision_visible_to_its_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_NAME);
    let mut writer = Store::open(&path).unwrap();
    let reader = ReadStore::new(path);
    let first = reader.read(Store::dispatch_snapshot).unwrap();
    reader
        .read(|s| {
            assert!(Arc::ptr_eq(&first, &s.dispatch_snapshot()?));
            writer.apply(Mutation {
                expected_revision: first.revision,
                command: Command::SetMaxConcurrentRuns { limit: 26 },
            })?;
            assert!(Arc::ptr_eq(&first, &s.dispatch_snapshot()?));
            Ok(())
        })
        .unwrap();
    let next = reader.read(Store::dispatch_snapshot).unwrap();
    assert_eq!(next.revision, first.revision + 1);
    assert_eq!(next.max_concurrent_runs.get(), 26);
    assert!(Arc::ptr_eq(
        &next,
        &reader.read(Store::dispatch_snapshot).unwrap()
    ));
}

#[test]
fn external_permission_is_revoked_even_after_regrant_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_NAME);
    let mut store = Store::open(&path).unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store
            .external_collaboration_epoch(Some(epoch))
            .unwrap_err()
            .code,
        "mcp_access"
    );
    assert_eq!(store.external_collaboration_epoch(None).unwrap(), epoch + 2);
}
