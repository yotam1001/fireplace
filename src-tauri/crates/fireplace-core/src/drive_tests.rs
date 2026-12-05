//! Drive provider tests. Everything here runs against `FakeDrive`; none of it has
//! talked to real Google servers.

use super::*;
use crate::backup::tests::{dirs_for, game, t, write};
use crate::backup::{create_backup, delete_backup, flush_queue, list_backups, restore_backup, BackupContext};
use crate::backup::QueueReason;
use crate::fake_drive::{FakeDrive, CLIENT_ID, CLIENT_SECRET};
use crate::model::BackupState;
use crate::oauth::{MemorySecretStore, SecretStore, SECRET_CLIENT_SECRET, SECRET_REFRESH_TOKEN};
use crate::paths::KnownDirs;
use crate::fake_drive::FakeFile;
use crate::provider::{is_backup_file_name, PendingQueue};
use crate::snapshot::is_blob_name;
use std::fs;
use std::path::PathBuf;

struct Rig {
    _tmp: tempfile::TempDir,
    fake: Arc<FakeDrive>,
    provider: DriveProvider,
    saves: PathBuf,
    work: PathBuf,
    queue: PendingQueue,
    known: KnownDirs,
}

/// Enough incompressible data for the zip to span several 256 KiB chunks.
const WORLD_BYTES: usize = 1_200_000;

fn connected_provider(fake: &Arc<FakeDrive>) -> DriveProvider {
    let secrets = Arc::new(MemorySecretStore::default());
    secrets.set(SECRET_CLIENT_SECRET, CLIENT_SECRET).unwrap();
    secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
    let auth = Arc::new(DriveAuth::new(fake.clone(), secrets, CLIENT_ID));
    // The smallest chunk Drive accepts, and no real waiting between retries.
    DriveProvider::new(fake.clone(), auth, "GameSaves").unwrap().with_upload_tuning(CHUNK_UNIT, Duration::ZERO).with_sleeper(|_| {})
}

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let saves = home.join("AppData\\Roaming\\Studio\\Test Game");
    write(&saves.join("slot1.sav"), b"level 1");
    let mut noise = vec![0u8; WORLD_BYTES];
    getrandom::fill(&mut noise).unwrap();
    write(&saves.join("world.bin"), &noise);
    let fake = Arc::new(FakeDrive::new());
    Rig {
        provider: connected_provider(&fake),
        fake,
        work: tmp.path().join("work"),
        queue: PendingQueue::new(tmp.path().join("queue")),
        known: dirs_for(&home),
        saves,
        _tmp: tmp,
    }
}

/// Backup files (zips and snapshot manifests) the fake holds, trashed or not.
fn backup_files(r: &Rig) -> Vec<FakeFile> {
    r.fake.files().into_iter().filter(|f| is_backup_file_name(&f.name)).collect()
}

/// Content blobs the fake holds, trashed or not.
fn blob_files(r: &Rig) -> Vec<FakeFile> {
    r.fake.files().into_iter().filter(|f| is_blob_name(&f.name)).collect()
}

/// Upload chunks the client must have sent for every file the fake holds.
fn chunks_for_all(r: &Rig, chunk: usize) -> usize {
    r.fake.files().iter().filter(|f| !f.mime.contains("folder")).map(|f| f.content.len().div_ceil(chunk)).sum()
}

impl Rig {
    fn ctx(&self, retention: usize) -> BackupContext<'_> {
        BackupContext { provider: &self.provider, queue: Some(&self.queue), known: &self.known, work_dir: &self.work, retention, progress: None, caches: None, views: None, machine: None, destination: None }
    }
}

#[test]
fn query_values_are_escaped() {
    assert_eq!(escape_query_value("Baldur's Gate"), "Baldur\\'s Gate");
    assert_eq!(escape_query_value("a\\b"), "a\\\\b");
    assert_eq!(escape_query_value("x' or name contains '"), "x\\' or name contains \\'");
}

#[test]
fn backup_lands_in_gamesaves_game_folder_with_listing_metadata() {
    let r = rig();
    let g = game(&[&r.saves]);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert!(out.message.contains("Google Drive"));
    let backup = out.backup.unwrap();
    assert_eq!(r.fake.path_of(&backup.id), format!("GameSaves/Test Game/{}", backup.file_name));

    let file = r.fake.files().into_iter().find(|f| f.id == backup.id).unwrap();
    assert_eq!(file.mime, "application/json");
    assert_eq!(file.app_properties["hash"], serde_json::json!(backup.hash));
    assert_eq!(file.app_properties["kind"], "manual");
    assert_eq!(file.app_properties["fileCount"], "2");
    assert!(file.app_properties.get("format").is_none(), "the name says it is a snapshot");
    // The file contents live in blobs beside it, one per distinct content.
    let blobs = blob_files(&r);
    assert_eq!(blobs.len(), 2);
    for b in &blobs {
        assert_eq!(r.fake.path_of(&b.id), format!("GameSaves/Test Game/blobs/{}", b.name));
    }
    assert_eq!(blobs.iter().map(|b| b.content.len() as u64).sum::<u64>(), backup.size_bytes);
    assert_eq!(backup.added_bytes, backup.size_bytes);

    // Listing rebuilds the same summary from Drive metadata alone (no download).
    r.fake.clear_log();
    let (list, err) = list_backups(&r.ctx(10), &g);
    assert!(err.is_none());
    assert_eq!(list, vec![backup]);
    assert_eq!(r.fake.count("GET", "alt=media"), 0);
}

#[test]
fn upload_is_resumable_and_chunked() {
    let r = rig();
    let g = game(&[&r.saves]);
    // Every file resumably, however small (normally only files of 5 MB and more).
    let provider = connected_provider(&r.fake).with_multipart_limit(0);
    let ctx = BackupContext { provider: &provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    let world = blob_files(&r).into_iter().map(|b| b.content.len()).max().unwrap();
    assert!(world.div_ceil(CHUNK_UNIT) >= 5, "test data should need several chunks");
    // Two blobs and the manifest, each in a session of its own.
    assert_eq!(r.fake.count("POST", "uploadType=resumable"), 3);
    assert_eq!(r.fake.count("PUT", "upload_id="), chunks_for_all(&r, CHUNK_UNIT));
    // The session was opened with the metadata and size up front.
    let log = r.fake.log();
    let start = log.iter().position(|(m, u)| m == "POST" && u.contains("uploadType=resumable")).unwrap();
    assert!(log[start + 1].1.contains("upload_id="), "chunks follow the session start");
}

#[test]
fn folders_are_found_not_duplicated() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    write(&r.saves.join("slot1.sav"), b"level 2");
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap();
    // A fresh provider (as after an app restart) has no cached ids and must look them up.
    let again = connected_provider(&r.fake);
    write(&r.saves.join("slot1.sav"), b"level 3");
    let ctx = BackupContext { provider: &again, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap();

    assert_eq!(r.fake.live_files_named("GameSaves").len(), 1);
    assert_eq!(r.fake.live_files_named("Test Game").len(), 1);
    assert_eq!(r.fake.live_files_named("blobs").len(), 1);
    assert_eq!(r.fake.count("POST", "/drive/v3/files?fields=id"), 3, "root, game and blob folders created exactly once");
    assert_eq!(again.list("Test Game").unwrap().len(), 3);
}

#[test]
fn listing_a_game_never_backed_up_creates_nothing() {
    let r = rig();
    assert!(r.provider.list("Never Played").unwrap().is_empty());
    assert!(r.fake.files().is_empty());
    assert_eq!(r.fake.count("POST", ""), 1, "only the token refresh is a POST");
}

#[test]
fn unchanged_saves_are_skipped_against_drive() {
    let r = rig();
    let g = game(&[&r.saves]);
    assert_eq!(create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().state, BackupState::Ok);
    r.fake.clear_log();
    let again = create_backup(&r.ctx(10), &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(again.state, BackupState::Skipped);
    assert_eq!(r.fake.count("POST", "uploadType=resumable"), 0);
    assert_eq!(r.provider.list("Test Game").unwrap().len(), 1);
}

#[test]
fn retention_trashes_the_oldest_on_drive() {
    let r = rig();
    let g = game(&[&r.saves]);
    for i in 0..5 {
        write(&r.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        assert_eq!(create_backup(&r.ctx(3), &g, BackupKind::Auto, t(i)).unwrap().state, BackupState::Ok);
    }
    let (list, _) = list_backups(&r.ctx(3), &g);
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].created_at, crate::library::iso(t(4)));
    let backups = backup_files(&r);
    assert_eq!(backups.len(), 5);
    assert_eq!(backups.iter().filter(|f| f.trashed).count(), 2, "pruned backups go to Drive's trash");
    // Their "level 0" and "level 1" blobs followed them; world.bin, shared by all, stayed.
    let blobs = blob_files(&r);
    assert_eq!(blobs.len(), 6);
    assert_eq!(blobs.iter().filter(|f| f.trashed).count(), 2);
    assert_eq!(r.fake.count("PATCH", "/drive/v3/files/"), 4);
}

#[test]
fn restore_downloads_from_drive_and_takes_a_safety_backup() {
    let r = rig();
    let g = game(&[&r.saves]);
    let first = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let world = fs::read(r.saves.join("world.bin")).unwrap();

    write(&r.saves.join("slot1.sav"), b"overwritten");
    write(&r.saves.join("world.bin"), b"gone");
    let out = restore_backup(&r.ctx(10), &g, &first.id, t(5)).unwrap();
    assert_eq!(out.files_written, 2);
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(r.saves.join("world.bin")).unwrap(), world);
    assert_eq!(r.fake.count("GET", &format!("/drive/v3/files/{}?alt=media", first.id)), 1);

    let safety = out.safety_backup.unwrap();
    assert_eq!(safety.kind, BackupKind::Safety);
    assert!(!safety.pending);
    assert!(r.fake.path_of(&safety.id).starts_with("GameSaves/Test Game/"));
    assert!(!r.work.exists() || fs::read_dir(&r.work).unwrap().next().is_none(), "downloaded zip is cleaned up");

    // Ids that Drive does not list for this game are refused before any download.
    assert!(restore_backup(&r.ctx(10), &g, "someOtherFileId", t(6)).is_err());
    let folder_id = r.fake.live_files_named("GameSaves")[0].id.clone();
    assert!(restore_backup(&r.ctx(10), &g, &folder_id, t(6)).is_err());
}

#[test]
fn delete_trashes_only_listed_backups() {
    let r = rig();
    let g = game(&[&r.saves]);
    let b = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let folder_id = r.fake.live_files_named("Test Game")[0].id.clone();
    assert!(delete_backup(&r.ctx(10), &g, &folder_id).is_err(), "a folder id is not a backup");
    assert!(delete_backup(&r.ctx(10), &g, "../x").is_err());
    delete_backup(&r.ctx(10), &g, &b.id).unwrap();
    assert!(r.provider.list("Test Game").unwrap().is_empty());
    assert_eq!(r.fake.live_files_named("Test Game").len(), 1, "the folder itself is untouched");
}

#[test]
fn list_follows_pagination() {
    let r = rig();
    let g = game(&[&r.saves]);
    for i in 0..5 {
        write(&r.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        create_backup(&r.ctx(10), &g, BackupKind::Auto, t(i)).unwrap();
    }
    r.fake.set_page_size(2);
    r.fake.clear_log();
    assert_eq!(r.provider.list("Test Game").unwrap().len(), 5);
    assert_eq!(r.fake.count("GET", "pageToken="), 2);
}

#[test]
fn expired_access_token_is_refreshed_transparently() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    let refreshes = r.fake.token_calls();
    r.fake.expire_access_tokens();
    assert_eq!(r.provider.list("Test Game").unwrap().len(), 1);
    assert_eq!(r.fake.token_calls(), refreshes + 1, "one 401, one refresh, one retry");
}

#[test]
fn revoked_access_queues_the_backup_and_says_reconnect() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();

    r.fake.revoke_grant();
    write(&r.saves.join("slot1.sav"), b"level 2");
    let out = create_backup(&r.ctx(10), &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(out.message.contains("Reconnect Google Drive"), "{}", out.message);
    assert_eq!(r.queue.count(), 1);
    assert!(matches!(r.provider.list("Test Game"), Err(Error::Auth(_))));
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining), (0, 1));
    assert!(report.error.unwrap().contains("Reconnect"));

    // The user reconnects; the queued backup goes up on the next flush.
    r.fake.restore_grant();
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining, report.error), (1, 0, None));
    let (list, _) = list_backups(&r.ctx(10), &g);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, BackupKind::Auto);
    assert_eq!(list[0].created_at, crate::library::iso(t(1)), "original backup time is preserved");
}

#[test]
fn offline_at_game_exit_queues_then_uploads_when_back_online() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.set_offline(true);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Auto, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(out.message.contains("Could not reach Google Drive"), "{}", out.message);
    let queued = out.backup.unwrap();
    assert!(queued.pending);
    assert!(r.fake.files().is_empty());

    let (list, err) = list_backups(&r.ctx(10), &g);
    assert_eq!(list.len(), 1);
    assert!(matches!(err, Some(Error::Network(_))));

    r.fake.set_offline(false);
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining, report.error), (1, 0, None));
    let (list, err) = list_backups(&r.ctx(10), &g);
    assert!(err.is_none());
    assert_eq!(list.len(), 1);
    assert!(!list[0].pending);
    assert_eq!(list[0].file_name, queued.file_name);
    assert_eq!(list[0].hash, queued.hash);
}

#[test]
fn connection_lost_mid_upload_queues_and_a_later_flush_uploads_once() {
    let r = rig();
    let g = game(&[&r.saves]);
    // Every chunk attempt and every status query fails: the upload gives up.
    r.fake.drop_connection("PUT", "upload_id=", 100);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Auto, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(backup_files(&r).is_empty());
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining), (0, 1), "still failing: the queue survives");

    r.fake.clear_faults();
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining, report.error), (1, 0, None));
    assert_eq!(backup_files(&r).iter().filter(|f| !f.trashed).count(), 1);
    assert_eq!(blob_files(&r).len(), 2, "no blob was stored twice");
    // Flushing again is a no-op.
    assert_eq!(flush_queue(&r.provider, &r.queue, 10), crate::backup::FlushReport::default());
}

#[test]
fn a_server_error_mid_upload_is_retried() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.fail("PUT", "upload_id=", 503, 1);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let backup = out.backup.unwrap();
    assert_eq!(blob_files(&r).iter().map(|b| b.content.len() as u64).sum::<u64>(), backup.size_bytes);

    // Restoring proves the reassembled bytes are complete and intact.
    write(&r.saves.join("slot1.sav"), b"changed");
    restore_backup(&r.ctx(10), &g, &backup.id, t(1)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn a_lost_response_does_not_resend_bytes_drive_already_has() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.lose_response("PUT", "upload_id=", 2);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    // FakeDrive rejects any chunk that does not start exactly at its current offset,
    // so success here means the client asked for the offset and continued from it.
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let backup = out.backup.unwrap();
    write(&r.saves.join("world.bin"), b"x");
    restore_backup(&r.ctx(10), &g, &backup.id, t(1)).unwrap();
    assert_eq!(fs::read(r.saves.join("world.bin")).unwrap().len(), WORLD_BYTES);
}

#[test]
fn losing_the_final_response_still_completes_the_upload_once() {
    let r = rig();
    // A file that fits in one chunk, so the lost response is the final one.
    fs::remove_file(r.saves.join("world.bin")).unwrap();
    let g = game(&[&r.saves]);
    r.fake.lose_response("PUT", "upload_id=", 1);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert_eq!(backup_files(&r).len(), 1);
    assert_eq!(blob_files(&r).len(), 1, "the blob whose answer was lost was not stored twice");
}

#[test]
fn drive_errors_become_readable_messages() {
    let r = rig();
    let g = game(&[&r.saves]);
    let quota = serde_json::json!({ "error": { "code": 403, "message": "The user's Drive storage quota has been exceeded.",
        "errors": [{ "reason": "storageQuotaExceeded" }] } });
    r.fake.fail_with("POST", "uploadType=resumable", 403, 1, quota);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(out.message.contains("storage is full"), "{}", out.message);
    assert_eq!(out.queue_reason, Some(QueueReason::StorageFull));

    let disabled = serde_json::json!({ "error": { "code": 403, "message": "Google Drive API has not been used in project 1 before or it is disabled.",
        "errors": [{ "reason": "accessNotConfigured" }] } });
    r.fake.fail_with("GET", "/drive/v3/files", 403, 1, disabled);
    let err = r.provider.list("Test Game").unwrap_err();
    assert!(matches!(&err, Error::Remote { status: 403, message }
        if message.contains("not enabled") && message.contains("project 1 ") && message.contains("?project=1,")), "{err:?}");

    // A server error that does not go away is reported once the retries run out.
    r.fake.fail("GET", "/drive/v3/files", 500, 50);
    assert!(matches!(r.provider.list("Test Game"), Err(Error::Remote { status: 500, .. })));
}

#[test]
fn not_connected_makes_no_request_and_the_backup_waits_on_this_pc() {
    let r = rig();
    let fake = Arc::new(FakeDrive::new());
    let auth = Arc::new(DriveAuth::new(fake.clone(), Arc::new(MemorySecretStore::default()), CLIENT_ID));
    let provider = DriveProvider::new(fake.clone(), auth, "GameSaves").unwrap();
    let ctx = BackupContext { provider: &provider, queue: Some(&r.queue), known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    let out = create_backup(&ctx, &game(&[&r.saves]), BackupKind::Auto, t(0)).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::NotSetUp)));
    assert!(out.message.starts_with("Waiting for Google Drive"), "{}", out.message);
    assert_eq!(r.queue.count(), 1, "the saves are protected locally in the meantime");
    assert!(fake.log().is_empty(), "no request is made without a sign-in");

    // Without a queue there is nowhere to keep it, so the error surfaces.
    let ctx = BackupContext { provider: &provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    assert!(matches!(create_backup(&ctx, &game(&[&r.saves]), BackupKind::Auto, t(1)), Err(Error::NotConnected)));
}

#[test]
fn account_email_and_ids_are_validated() {
    let r = rig();
    assert_eq!(r.provider.account_email().unwrap(), "ann@example.com");
    let dest = r.work.join("x.zip");
    assert!(matches!(r.provider.download("Test Game", "../../etc", &dest), Err(Error::Validation(_))));
    assert!(matches!(r.provider.remove("Test Game", "id with spaces"), Err(Error::Validation(_))));
    assert!(matches!(r.provider.list("../escape"), Err(Error::Validation(_))));
    let secrets = Arc::new(MemorySecretStore::default());
    let auth = Arc::new(DriveAuth::new(r.fake.clone(), secrets, "c"));
    assert!(DriveProvider::new(r.fake.clone(), auth, "bad/name").is_err());
}

#[test]
fn bearer_token_is_sent_only_to_google_api_hosts() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    for (_, url) in r.fake.log() {
        let host = url::Url::parse(&url).unwrap().host_str().unwrap().to_string();
        assert!(host == "www.googleapis.com" || host == "oauth2.googleapis.com", "{url}");
    }
    assert!(is_google_api_url("https://www.googleapis.com/x") && is_google_api_url("https://googleapis.com/x"));
    for other in [
        "https://www.googleapis.com:8443/x",
        "https://user:pw@www.googleapis.com/x",
        "https://www.googleapis.com@evil.example/x",
        "http://www.googleapis.com/x",
        "https://googleapis.com.evil.example/x",
        "https://evilgoogleapis.com/x",
        "https://doc-0s-9k-docs.googleusercontent.com/x",
        "not a url",
    ] {
        assert!(!is_google_api_url(other), "{other}");
    }
}

fn folder_id(r: &Rig, name: &str) -> String {
    r.fake.live_files_named(name)[0].id.clone()
}

fn zip_count(r: &Rig) -> usize {
    backup_files(r).len()
}

#[test]
fn a_game_folder_trashed_in_drive_is_replaced_not_uploaded_into() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    let old_folder = folder_id(&r, "Test Game");

    // The user drags the game's folder to the trash in Drive's web UI. Drive still
    // answers for it: the listing is simply empty, and an upload would "succeed".
    r.fake.trash(&old_folder);
    let (list, err) = list_backups(&r.ctx(10), &g);
    assert!(err.is_none() && list.is_empty());
    assert!(r.fake.live_files_named("Test Game").is_empty(), "listing alone creates nothing");

    write(&r.saves.join("slot1.sav"), b"level 2");
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let backup = out.backup.unwrap();
    assert!(!r.fake.is_in_trash(&backup.id), "the new backup must not land in the trash");
    let new_folder = folder_id(&r, "Test Game");
    assert_ne!(new_folder, old_folder);
    assert_eq!(r.fake.path_of(&backup.id), format!("GameSaves/Test Game/{}", backup.file_name));
    assert_eq!(r.provider.list("Test Game").unwrap().len(), 1);
    assert_eq!(r.fake.live_files_named("GameSaves").len(), 1, "the root was fine and is reused");
}

#[test]
fn a_trashed_or_deleted_root_folder_is_recreated() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    let old_root = folder_id(&r, "GameSaves");
    r.fake.trash(&old_root);

    // Everything under a trashed folder is trashed with it.
    assert!(r.provider.list("Test Game").unwrap().is_empty());
    write(&r.saves.join("slot1.sav"), b"level 2");
    let backup = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    assert!(!r.fake.is_in_trash(&backup.id));
    assert_ne!(folder_id(&r, "GameSaves"), old_root);
    assert_eq!(r.provider.list("Test Game").unwrap().len(), 1);

    // A second game, first used after the root went away, also gets the new root.
    let mut other = game(&[&r.saves]);
    other.backup_key = "Other Game".into();
    let again = connected_provider(&r.fake);
    let ctx = BackupContext { provider: &again, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    create_backup(&ctx, &g, BackupKind::Safety, t(2)).unwrap();
    r.fake.trash(&folder_id(&r, "GameSaves"));
    let b = create_backup(&ctx, &other, BackupKind::Manual, t(3)).unwrap().backup.unwrap();
    assert!(!r.fake.is_in_trash(&b.id));
    assert_eq!(r.fake.live_files_named("GameSaves").len(), 1);
}

#[test]
fn simultaneous_first_uploads_do_not_create_duplicate_folders() {
    let r = rig();
    let provider = Arc::new(connected_provider(&r.fake));
    let zip = r.work.join("x.zip");
    write(&zip, b"not really a zip, the fake does not care");
    let meta = BackupMeta { created_at: crate::library::iso(t(0)), kind: BackupKind::Auto, hash: "h".into(), file_count: 1, total_bytes: 1, ..Default::default() };
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let (provider, zip, meta) = (provider.clone(), zip.clone(), meta.clone());
            let key = if i % 2 == 0 { "Test Game" } else { "Other Game" };
            std::thread::spawn(move || provider.upload(key, &format!("20260301T1200{i:02}Z_auto_ab12cd34.zip"), &zip, &meta).unwrap())
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(r.fake.live_files_named("GameSaves").len(), 1);
    assert_eq!(r.fake.live_files_named("Test Game").len(), 1);
    assert_eq!(r.fake.live_files_named("Other Game").len(), 1);
    assert_eq!(provider.list("Test Game").unwrap().len(), 4, "no backup is stranded in a duplicate folder");
    assert_eq!(provider.list("Other Game").unwrap().len(), 4);
}

fn rate_limited(reason: &str) -> serde_json::Value {
    serde_json::json!({ "error": { "code": 403, "message": "Rate Limit Exceeded", "errors": [{ "reason": reason }] } })
}

#[test]
fn temporary_failures_are_retried_with_backoff_and_retry_after() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();

    let waits = Arc::new(Mutex::new(Vec::<Duration>::new()));
    let seen = waits.clone();
    let provider = connected_provider(&r.fake)
        .with_upload_tuning(CHUNK_UNIT, Duration::from_millis(100))
        .with_sleeper(move |d| seen.lock().unwrap().push(d));

    // 503, then 429 with Retry-After, then Drive's 403 rate limit: three retries, then success.
    r.fake.fail("GET", "trashed+%3D+false", 503, 1);
    r.fake.fail_with_headers("GET", "trashed+%3D+false", 429, 1, serde_json::Value::Null, &[("Retry-After", "7")]);
    r.fake.fail_with("GET", "trashed+%3D+false", 403, 1, rate_limited("userRateLimitExceeded"));
    assert_eq!(provider.list("Test Game").unwrap().len(), 1);
    let w = waits.lock().unwrap().clone();
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(w[0] >= Duration::from_millis(100) && w[0] <= Duration::from_millis(150), "base delay plus jitter: {w:?}");
    assert_eq!(w[1], Duration::from_secs(7), "Retry-After is honoured: {w:?}");
    assert!(w[2] >= Duration::from_millis(400) && w[2] <= Duration::from_millis(600), "exponential: {w:?}");

    // Bounded: a failure that never clears is given up on after a few attempts.
    waits.lock().unwrap().clear();
    r.fake.clear_log();
    r.fake.fail("GET", "trashed+%3D+false", 503, 1000);
    assert!(matches!(provider.list("Test Game"), Err(Error::Remote { status: 503, .. })));
    assert_eq!(waits.lock().unwrap().len(), 4);
    assert_eq!(r.fake.count("GET", "trashed+%3D+false"), 5);
    r.fake.clear_faults();

    // Errors that will not fix themselves are not retried.
    waits.lock().unwrap().clear();
    r.fake.fail_with("GET", "trashed+%3D+false", 403, 1, rate_limited("insufficientFilePermissions"));
    assert!(matches!(provider.list("Test Game"), Err(Error::Remote { status: 403, .. })));
    // "Not found" makes the folders be looked up again, and the call is made once more.
    r.fake.fail("GET", "trashed+%3D+false", 404, 2);
    assert!(provider.list("Test Game").is_err());
    assert!(waits.lock().unwrap().is_empty());
}

#[test]
fn creating_a_folder_is_never_blindly_repeated() {
    let r = rig();
    let g = game(&[&r.saves]);
    // The create may or may not have happened: sending it again could leave two folders.
    r.fake.fail("POST", "/drive/v3/files?fields=id", 503, 1);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued, "{}", out.message);
    assert_eq!(r.fake.count("POST", "/drive/v3/files?fields=id"), 1);
    // The queued backup goes up on the next round, which looks the folder up first.
    let report = flush_queue(&r.provider, &r.queue, 10);
    assert_eq!((report.uploaded, report.remaining), (1, 0));
    assert_eq!(r.fake.live_files_named("GameSaves").len(), 1);
}

#[test]
fn a_rate_limited_chunk_waits_and_resumes() {
    let r = rig();
    let g = game(&[&r.saves]);
    let waits = Arc::new(Mutex::new(Vec::<Duration>::new()));
    let seen = waits.clone();
    let provider = connected_provider(&r.fake).with_sleeper(move |d| seen.lock().unwrap().push(d));
    let ctx = BackupContext { provider: &provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    r.fake.fail_with_headers("PUT", "upload_id=", 403, 1, rate_limited("rateLimitExceeded"), &[("Retry-After", "3")]);
    let out = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert_eq!(waits.lock().unwrap().clone(), vec![Duration::from_secs(3)]);
    assert_eq!(zip_count(&r), 1);
}

#[test]
fn a_download_redirect_to_a_content_host_is_followed_without_the_token() {
    let r = rig();
    let g = game(&[&r.saves]);
    let first = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    r.fake.redirect_downloads(true);
    write(&r.saves.join("slot1.sav"), b"changed");
    restore_backup(&r.ctx(10), &g, &first.id, t(1)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
    // The manifest and the changed file's blob; world.bin is unchanged and stays.
    assert_eq!(r.fake.count("GET", "googleusercontent.com"), 2);
    assert!(r.fake.bearer_leaks().is_empty(), "the sign-in token went to a non-API host: {:?}", r.fake.bearer_leaks());
}

#[test]
fn an_upload_session_on_a_foreign_host_is_refused() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.set_upload_location_host("uploads.evil.example");
    let ctx = BackupContext { provider: &r.provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    let err = create_backup(&ctx, &g, BackupKind::Manual, t(0));
    assert!(matches!(&err, Err(Error::Remote { message, .. }) if message.contains("unexpected address")), "{err:?}");
    assert!(r.fake.log().iter().all(|(_, url)| !url.contains("evil.example")), "nothing may be sent there");
    assert!(r.fake.bearer_leaks().is_empty());
}

#[test]
fn an_upload_confirmed_by_id_alone_still_counts() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.omit_upload_name(true);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let backup = out.backup.unwrap();
    assert!(backup.file_name.ends_with(".snapshot.json") && !backup.pending);
    assert_eq!(r.fake.path_of(&backup.id), format!("GameSaves/Test Game/{}", backup.file_name));
    assert_eq!(r.queue.count(), 0);
}

#[test]
fn chunks_are_always_a_multiple_of_256_kib() {
    let r = rig();
    let g = game(&[&r.saves]);
    // An odd size is rounded to what Drive accepts; the fake rejects anything else.
    let provider = connected_provider(&r.fake).with_upload_tuning(300_000, Duration::ZERO).with_multipart_limit(0);
    let ctx = BackupContext { provider: &provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(r.fake.count("PUT", "upload_id="), chunks_for_all(&r, CHUNK_UNIT));
}

#[test]
fn a_full_drive_found_while_resuming_is_reported_as_full_not_retried() {
    let r = rig();
    let g = game(&[&r.saves]);
    let quota = serde_json::json!({ "error": { "code": 403, "message": "The user's Drive storage quota has been exceeded.",
        "errors": [{ "reason": "storageQuotaExceeded" }] } });
    // The first chunk hits a passing server error; asking where the upload got to
    // then reveals that the Drive is full.
    r.fake.fail("PUT", "upload_id=", 503, 1);
    r.fake.fail_with("PUT", "upload_id=", 403, 50, quota);
    r.fake.clear_log();
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::StorageFull)), "{}", out.message);
    assert!(out.message.contains("storage is full"), "the real reason, not the earlier 503: {}", out.message);
    assert_eq!(r.fake.count("PUT", "upload_id="), 2, "one chunk, one status query, no blind retries of a full Drive");

    // Without a queue the same error surfaces as it is.
    r.fake.clear_faults();
    r.fake.fail("PUT", "upload_id=", 503, 1);
    r.fake.fail_with("PUT", "upload_id=", 403, 50, serde_json::json!({ "error": { "errors": [{ "reason": "storageQuotaExceeded" }] } }));
    let ctx = BackupContext { provider: &r.provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    write(&r.saves.join("slot1.sav"), b"level 2");
    let err = create_backup(&ctx, &g, BackupKind::Manual, t(1));
    assert!(matches!(&err, Err(Error::Remote { status: 403, message }) if message == STORAGE_FULL), "{err:?}");
}

#[test]
fn a_rate_limited_status_query_keeps_waiting_and_reports_the_latest_reason() {
    let r = rig();
    let g = game(&[&r.saves]);
    // Chunk: 503. Every status query after it: rate limited, until the retries run out.
    r.fake.fail("PUT", "upload_id=", 503, 1);
    r.fake.fail_with("PUT", "upload_id=", 403, 50, rate_limited("userRateLimitExceeded"));
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(out.message.contains("rate-limiting"), "the newest problem is the one reported: {}", out.message);
}

#[test]
fn a_308_claiming_everything_is_stored_is_an_error_not_an_empty_chunk() {
    let r = rig();
    let g = game(&[&r.saves]);
    r.fake.claim_all_stored_once();
    let ctx = BackupContext { provider: &r.provider, queue: None, known: &r.known, work_dir: &r.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    let err = create_backup(&ctx, &g, BackupKind::Manual, t(0));
    assert!(matches!(&err, Err(Error::Remote { status: 308, .. })), "{err:?}");
    assert!(r.fake.log().iter().all(|(_, url)| !url.is_empty()));
    assert_eq!(r.fake.bad_ranges(), 0, "no chunk with an impossible Content-Range was sent");
}

// ---- incremental backups on Drive -------------------------------------------------

/// Bytes sent in upload chunks since the log was last cleared, counted from the files
/// that exist now (each uploaded once).
fn uploaded_since(r: &Rig, before: &[FakeFile]) -> Vec<FakeFile> {
    r.fake.files().into_iter().filter(|f| !f.mime.contains("folder") && !before.iter().any(|b| b.id == f.id)).collect()
}

#[test]
fn a_second_backup_sends_only_the_changed_file_and_its_manifest() {
    let r = rig();
    let g = game(&[&r.saves]);
    let first = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let before = r.fake.files();
    r.fake.clear_log();

    write(&r.saves.join("slot1.sav"), b"level 2");
    let second = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    let new = uploaded_since(&r, &before);
    assert_eq!(new.len(), 2, "one blob and one manifest: {:?}", new.iter().map(|f| &f.name).collect::<Vec<_>>());
    // The small blob in one request, the manifest resumably.
    assert_eq!(r.fake.count("POST", "uploadType=multipart"), 1);
    assert_eq!(r.fake.count("POST", "uploadType=resumable"), 1);
    let sent: usize = new.iter().map(|f| f.content.len()).sum();
    assert!(sent < 10_000, "the 1.2 MB world file was not sent again: {sent} bytes");
    assert!(second.added_bytes < 100, "{}", second.added_bytes);
    assert!(second.size_bytes > WORLD_BYTES as u64, "restoring it still brings back everything");
    assert_eq!(first.added_bytes, first.size_bytes);

    // Both restore from Drive.
    restore_backup(&r.ctx(10), &g, &first.id, t(2)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
    let list = list_backups(&r.ctx(10), &g).0;
    let second = list.iter().find(|b| b.hash == second.hash).unwrap();
    restore_backup(&r.ctx(10), &g, &second.id, t(3)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 2");
    assert_eq!(fs::read(r.saves.join("world.bin")).unwrap().len(), WORLD_BYTES);
}

#[test]
fn blobs_are_listed_in_pages_not_one_request_per_file() {
    let r = rig();
    for i in 0..7 {
        write(&r.saves.join(format!("slot{i}.sav")), format!("slot {i}").as_bytes());
    }
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    r.fake.set_page_size(3);
    r.fake.clear_log();
    let blobs = r.provider.list_blobs("Test Game").unwrap();
    assert_eq!(blobs.len(), 8, "slot0 to slot6, and world.bin: {blobs:?}");
    assert_eq!(r.fake.count("GET", "alt=media"), 0, "nothing is downloaded to list");
    let listing_pages = r.fake.log().iter().filter(|(m, u)| m == "GET" && u.contains("/drive/v3/files?") && u.contains("in+parents") && u.contains("nextPageToken")).count();
    assert_eq!(listing_pages, 3, "8 blobs in pages of 3");
    for b in &blobs {
        assert!(is_blob_name(&b.hash) && b.size > 0);
    }
}

#[test]
fn an_old_zip_backup_on_drive_still_lists_restores_and_deletes() {
    let r = rig();
    let g = game(&[&r.saves]);
    let zip = crate::backup::tests::legacy_zip_for(&r.known, &r.work, &r.provider, &g, t(0));
    assert_eq!(r.fake.files().into_iter().find(|f| f.id == zip.id).unwrap().mime, "application/zip");

    write(&r.saves.join("slot1.sav"), b"level 2");
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap();
    let list = list_backups(&r.ctx(10), &g).0;
    assert_eq!(list.len(), 2);
    let old = list.iter().find(|b| b.id == zip.id).unwrap();
    assert_eq!((old.format, old.size_bytes, old.added_bytes), (crate::model::BackupFormat::Zip, zip.size_bytes, zip.size_bytes));

    restore_backup(&r.ctx(10), &g, &zip.id, t(2)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(r.saves.join("world.bin")).unwrap().len(), WORLD_BYTES);

    let blobs_before = blob_files(&r).iter().filter(|b| !b.trashed).count();
    delete_backup(&r.ctx(10), &g, &zip.id).unwrap();
    assert!(r.fake.is_in_trash(&zip.id));
    assert_eq!(blob_files(&r).iter().filter(|b| !b.trashed).count(), blobs_before, "deleting a zip touches no blob");
}

#[test]
fn deleting_on_drive_trashes_only_the_blobs_no_backup_needs() {
    let r = rig();
    let g = game(&[&r.saves]);
    let first = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&r.saves.join("slot1.sav"), b"level 2");
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap();
    delete_backup(&r.ctx(10), &g, &first.id).unwrap();
    let blobs = blob_files(&r);
    assert_eq!(blobs.len(), 3);
    let trashed: Vec<&FakeFile> = blobs.iter().filter(|b| b.trashed).collect();
    assert_eq!(trashed.len(), 1, "only 'level 1' went");
    assert!(trashed[0].content.len() < 100);

    // The remaining backup restores in full.
    let left = list_backups(&r.ctx(10), &g).0;
    write(&r.saves.join("world.bin"), b"x");
    restore_backup(&r.ctx(10), &g, &left[0].id, t(2)).unwrap();
    assert_eq!(fs::read(r.saves.join("world.bin")).unwrap().len(), WORLD_BYTES);
}

#[test]
fn a_blob_deleted_in_drive_makes_restore_refuse_plainly() {
    let r = rig();
    let g = game(&[&r.saves]);
    let first = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let small = blob_files(&r).into_iter().min_by_key(|b| b.content.len()).unwrap();
    r.fake.trash(&small.id);
    write(&r.saves.join("slot1.sav"), b"mine");
    let err = restore_backup(&r.ctx(10), &g, &first.id, t(1));
    assert!(
        matches!(&err, Err(Error::Archive(m)) if m.contains("missing from Google Drive") && m.contains("Nothing was changed")),
        "{err:?}"
    );
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"mine");
}

// ---- fewer requests -----------------------------------------------------------------

#[test]
fn small_blobs_go_up_in_one_request_and_come_back_intact() {
    let r = rig();
    let g = game(&[&r.saves]);
    let out = create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    // Both blobs (the 1.2 MB one included) are under 5 MB: one POST each, no session.
    assert_eq!(r.fake.count("POST", "uploadType=multipart"), 2);
    assert_eq!(r.fake.count("PUT", "upload_id="), 1, "only the manifest goes up resumably");
    for b in blob_files(&r) {
        assert_eq!(b.app_properties["blob"], "1");
        let path = r.work.join("check-blob");
        fs::create_dir_all(&r.work).unwrap();
        fs::write(&path, &b.content).unwrap();
        crate::snapshot::verify_blob(&path, &b.name).unwrap();
    }
    write(&r.saves.join("slot1.sav"), b"changed");
    restore_backup(&r.ctx(10), &g, &out.backup.unwrap().id, t(1)).unwrap();
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn remembered_folders_are_not_checked_before_every_read_but_always_before_a_write() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    r.fake.clear_log();
    r.provider.list("Test Game").unwrap();
    r.provider.list_blobs("Test Game").unwrap();
    assert_eq!(r.fake.count("GET", "fields=id%2Ctrashed"), 0, "no folder check for reads: {:?}", r.fake.log());
    assert_eq!(r.fake.log().len(), 2, "one listing each");

    write(&r.saves.join("slot1.sav"), b"level 2");
    r.fake.clear_log();
    assert_eq!(create_backup(&r.ctx(10), &g, BackupKind::Manual, t(1)).unwrap().state, BackupState::Ok);
    // The blob folder before the blobs, the game folder before the manifest.
    assert_eq!(r.fake.count("GET", "fields=id%2Ctrashed"), 2, "{:?}", r.fake.log());
    // Every API call asks for compact answers.
    assert!(r.fake.log().iter().filter(|(_, u)| u.starts_with(API_BASE)).all(|(_, u)| u.contains("prettyPrint=false")));
}

#[test]
fn blobs_are_never_sent_to_another_folder_than_the_one_a_backup_counted_on() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    // A backup lists what is stored and counts on those blobs...
    assert_eq!(r.provider.list_blobs("Test Game").unwrap().len(), 2);
    // ...and then the blob folder goes to the trash before its new blob is sent.
    r.fake.trash(&folder_id(&r, "blobs"));
    let blob_dir = r.work.join("new-blobs");
    write(&r.saves.join("slot1.sav"), b"level 2");
    let w = crate::snapshot::write_blob(&r.saves.join("slot1.sav"), &blob_dir, &mut |_| {}).unwrap().unwrap();
    let before = r.fake.files().len();
    let err = r.provider.upload_blobs("Test Game", &[(w.hash.clone(), blob_dir.join(&w.hash))], &|_, _| {});
    assert!(matches!(&err, Err(e) if e.is_destination_failure() && !e.is_destination_wide()), "{err:?}");
    // A replacement folder may have been made, but nothing was put in it on that basis.
    assert!(r.fake.files().iter().skip(before).all(|f| f.mime.contains("folder")), "no blob was uploaded");
    // Listed again, the new (empty) folder is what counts, and the upload goes ahead.
    assert!(r.provider.list_blobs("Test Game").unwrap().is_empty());
    r.provider.upload_blobs("Test Game", &[(w.hash.clone(), blob_dir.join(&w.hash))], &|_, _| {}).unwrap();
}

#[test]
fn pins_labels_and_the_pc_travel_with_the_backup_in_drive() {
    let r = rig();
    let pc = crate::model::MachineTag { id: "aaaa-1111".into(), name: "Desk PC".into() };
    let ctx = BackupContext { machine: Some(&pc), ..r.ctx(2) };
    let g = game(&[&r.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    assert_eq!(first.machine.as_ref().map(|m| m.name.as_str()), Some("Desk PC"));
    crate::backup::set_backup_note(&ctx, &g, &first.id, true, "Before the boss").unwrap();
    let props = &r.fake.files().into_iter().find(|f| f.id == first.id).unwrap().app_properties;
    assert_eq!(props["pinned"], "1");
    assert_eq!(props["label"], "Before the boss");
    assert!(props.get("pc").is_none(), "the PC is in the backup's list of files, not in every listing");
    for i in 1..=3 {
        write(&r.saves.join("slot1.sav"), format!("level {}", i + 1).as_bytes());
        create_backup(&ctx, &g, BackupKind::Manual, t(i)).unwrap();
    }
    let (list, err) = list_backups(&ctx, &g);
    assert!(err.is_none());
    assert_eq!(list.len(), 3, "two by retention and the pinned one");
    let pinned = list.iter().find(|b| b.id == first.id).unwrap();
    assert!(pinned.pinned && pinned.label == "Before the boss");
    let changes = crate::backup::backup_changes(&ctx, &g, 10);
    assert_eq!(changes.iter().find(|c| c.id == first.id).unwrap().machine.as_ref().unwrap().id, "aaaa-1111");
    // Unpinning removes the properties again.
    crate::backup::set_backup_note(&ctx, &g, &first.id, false, "").unwrap();
    let props = &r.fake.files().into_iter().find(|f| f.id == first.id).unwrap().app_properties;
    assert!(props.get("pinned").is_none() && props.get("label").is_none());
}

#[test]
fn the_game_folders_in_drive_are_listed_for_a_new_pc() {
    let r = rig();
    assert!(r.provider.list_game_keys().unwrap().is_empty(), "nothing there yet, and nothing is created");
    assert!(r.fake.files().is_empty());
    let ctx = r.ctx(10);
    let g = game(&[&r.saves]);
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    let mut other = g.clone();
    other.backup_key = "Other Game".into();
    create_backup(&ctx, &other, BackupKind::Manual, t(1)).unwrap();
    assert_eq!(r.provider.list_game_keys().unwrap(), ["Other Game", "Test Game"]);
    let found = crate::backup::restorable_games(&ctx, &["test game".into()], 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].backup_key, "Other Game");
    assert_eq!(found[0].folders[0].stored, r"%APPDATA%\Studio\Test Game");
}

#[test]
fn a_backup_with_no_new_blobs_still_checks_the_blob_folder_it_counted_on() {
    let r = rig();
    let g = game(&[&r.saves]);
    create_backup(&r.ctx(10), &g, BackupKind::Manual, t(0)).unwrap();
    // A listing shows the blobs a new backup will count on...
    assert!(!r.provider.list_blobs("Test Game").unwrap().is_empty());
    // ...then the game's folder goes to the trash, the blobs with it. A backup that adds
    // no blob of its own must still not be stored as if they were there.
    r.fake.trash(&folder_id(&r, "Test Game"));
    let sent = r.provider.upload_blobs("Test Game", &[], &|_, _| {});
    assert!(matches!(&sent, Err(Error::Remote { status: 409, .. })), "{sent:?}");
    // With nothing listed (so nothing counted on), nothing is checked or created.
    assert!(r.provider.list_blobs("Other Game").unwrap().is_empty());
    assert!(r.provider.upload_blobs("Other Game", &[], &|_, _| {}).unwrap().is_empty());
}

#[test]
fn which_pc_made_a_backup_is_listed_for_retention() {
    let r = rig();
    let g = game(&[&r.saves]);
    let pc = crate::model::MachineTag { id: "abcd1234abcd1234".into(), name: "Desk PC".into() };
    let ctx = BackupContext { machine: Some(&pc), ..r.ctx(10) };
    let backup = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let file = r.fake.files().into_iter().find(|f| f.id == backup.id).unwrap();
    assert_eq!(file.app_properties["machine"], "abcd1234abcd1234", "the id only; the name stays in the list of files");
    let listed = r.provider.list("Test Game").unwrap();
    assert_eq!(listed[0].meta.machine.as_ref().map(|m| m.id.as_str()), Some("abcd1234abcd1234"));
}

#[test]
fn another_pcs_name_comes_from_its_list_of_files_and_is_then_shown_without_fetching() {
    let r = rig();
    let g = game(&[&r.saves]);
    let pc_a = crate::model::MachineTag { id: "aaaa-1111".into(), name: "Desk PC".into() };
    let pc_b = crate::model::MachineTag { id: "bbbb-2222".into(), name: "Laptop".into() };
    // Made on the desk PC, after the laptop's saves last changed.
    let made = chrono::Utc::now() + chrono::Duration::hours(1);
    create_backup(&BackupContext { machine: Some(&pc_a), ..r.ctx(10) }, &g, BackupKind::Manual, made).unwrap();
    write(&r.saves.join("slot1.sav"), b"the laptop's older save");
    let set_back = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::OpenOptions::new().write(true).open(r.saves.join("slot1.sav")).unwrap().set_modified(set_back).unwrap();
    let listed = r.provider.list("Test Game").unwrap();
    assert_eq!(listed[0].meta.machine.as_ref().map(|m| (m.id.as_str(), m.name.as_str())), Some(("aaaa-1111", "")), "Drive lists the id only");

    let dir = tempfile::tempdir().unwrap();
    let (caches, views) = (crate::backup::Caches::new(dir.path()), crate::backup::ViewCache::new());
    let laptop = BackupContext { machine: Some(&pc_b), caches: Some(&caches), views: Some(&views), ..r.ctx(10) };
    let newer = crate::backup::newer_from_elsewhere(&laptop, &g, &pc_b.id, &listed).unwrap().expect("a newer save from the desk PC");
    assert_eq!(newer.machine.as_ref().map(|m| m.name.as_str()), Some("Desk PC"), "named, not \"another PC\"");
    // The timeline names it too, without fetching any list of files.
    r.fake.clear_log();
    let (shown, err, _) = crate::backup::backups_overview(&laptop, &g, true);
    assert!(err.is_none());
    assert_eq!(shown[0].machine.as_ref().map(|m| m.name.as_str()), Some("Desk PC"));
    assert_eq!(r.fake.count("GET", "alt=media"), 0);

    // On the desk PC itself: its own backup, and nothing is fetched to tell.
    r.fake.clear_log();
    let desk = BackupContext { machine: Some(&pc_a), ..r.ctx(10) };
    assert!(crate::backup::newer_from_elsewhere(&desk, &g, &pc_a.id, &listed).unwrap().is_none());
    assert_eq!(r.fake.count("GET", "alt=media"), 0);
}

#[test]
fn a_pc_clock_days_fast_never_makes_a_blob_just_stored_look_old() {
    let r = rig();
    // Google's clock is right; this PC's runs three days fast.
    r.fake.set_server_clock(chrono::Duration::days(-3));
    crate::backup::set_blob_grace_for_this_thread(crate::backup::BLOB_GRACE);
    let ctx = r.ctx(10);
    let g = game(&[&r.saves]);
    let backup = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let stored = blob_files(&r).len();
    assert!(stored >= 2);
    // Deleted at once: its blobs are unneeded, but stored a moment ago by Google's clock.
    delete_backup(&ctx, &g, &backup.id).unwrap();
    crate::backup::set_blob_grace_for_this_thread(std::time::Duration::ZERO);
    assert_eq!(blob_files(&r).iter().filter(|f| !f.trashed && !r.fake.is_in_trash(&f.id)).count(), stored, "nothing collected");
    let ages: Vec<_> = r.provider.list_blobs("Test Game").unwrap().into_iter().map(|b| b.stored_at.unwrap().elapsed().unwrap_or_default()).collect();
    assert!(ages.iter().all(|a| *a < std::time::Duration::from_secs(600)), "{ages:?}");
}
