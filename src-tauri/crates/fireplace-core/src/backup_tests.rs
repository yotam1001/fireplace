use super::*;
use crate::provider::{BackupMeta, LocalFolderProvider};
use chrono::{Duration, TimeZone};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) fn write(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

pub(crate) fn t(minutes: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap() + Duration::minutes(minutes)
}

pub(crate) fn dirs_for(home: &Path) -> KnownDirs {
    KnownDirs {
        user_profile: Some(home.to_string_lossy().into_owned()),
        app_data: Some(home.join("AppData\\Roaming").to_string_lossy().into_owned()),
        local_app_data: Some(home.join("AppData\\Local").to_string_lossy().into_owned()),
        documents: Some(home.join("Documents").to_string_lossy().into_owned()),
        ..Default::default()
    }
}

pub(crate) fn game(save_folders: &[&Path]) -> Game {
    Game {
        id: "11111111-2222-3333-4444-555555555555".into(),
        name: "Test Game".into(),
        exe_path: "C:\\Games\\Test Game\\test.exe".into(),
        args: String::new(),
        cwd: String::new(),
        cover_file: String::new(),
        save_folders: save_folders.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        backup_key: "Test Game".into(),
        added_at: iso(t(0)),
        last_played_at: None,
        playtime_seconds: 0,
        last_backup: None,
        artwork: None,
        favorite: false,
        achievements: None,
        artwork_checked: false,
        pending_uploads: 0,
        cover_tint: None,
        steam_app: None,
        launch_profiles: Vec::new(),
        pre_launch: None,
    }
}

/// A destination that can be switched "offline", or made to refuse uploads; it counts
/// what is sent to it.
pub(crate) struct Flaky {
    inner: LocalFolderProvider,
    offline: AtomicBool,
    uploads_broken: AtomicBool,
    /// Blobs go up, then the connection drops before any backup file (zip or manifest).
    manifests_fail: AtomicBool,
    blob_uploads: std::sync::atomic::AtomicUsize,
    blob_bytes: std::sync::atomic::AtomicU64,
    blob_downloads: std::sync::atomic::AtomicUsize,
    /// Downloads of backup files (zips and manifests).
    downloads: std::sync::atomic::AtomicUsize,
    /// Run before each blob download (to change things at that moment).
    on_blob_download: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Flaky {
    fn new(dest: &Path) -> Self {
        Flaky {
            inner: LocalFolderProvider::new(dest).unwrap(),
            offline: AtomicBool::new(false),
            uploads_broken: AtomicBool::new(false),
            manifests_fail: AtomicBool::new(false),
            blob_uploads: Default::default(),
            blob_bytes: Default::default(),
            blob_downloads: Default::default(),
            downloads: Default::default(),
            on_blob_download: Default::default(),
        }
    }

    fn check(&self) -> Result<()> {
        if self.offline.load(Ordering::SeqCst) {
            Err(Error::Network("No internet connection.".into()))
        } else {
            Ok(())
        }
    }
}

impl BackupProvider for Flaky {
    fn label(&self) -> &'static str {
        "Google Drive"
    }
    fn list(&self, k: &str) -> Result<Vec<StoredBackup>> {
        self.check()?;
        self.inner.list(k)
    }
    fn list_for_cleanup(&self, k: &str) -> Result<(Vec<StoredBackup>, BTreeSet<String>)> {
        self.check()?;
        self.inner.list_for_cleanup(k)
    }
    fn upload(&self, k: &str, n: &str, z: &Path, m: &BackupMeta) -> Result<StoredBackup> {
        self.check()?;
        if self.uploads_broken.load(Ordering::SeqCst) {
            return Err(Error::Other("disk full".into()));
        }
        if self.manifests_fail.load(Ordering::SeqCst) {
            return Err(Error::Network("Connection lost.".into()));
        }
        self.inner.upload(k, n, z, m)
    }
    fn download(&self, k: &str, id: &str, d: &Path) -> Result<()> {
        self.check()?;
        self.downloads.fetch_add(1, Ordering::SeqCst);
        self.inner.download(k, id, d)
    }
    fn remove(&self, k: &str, id: &str) -> Result<()> {
        self.check()?;
        self.inner.remove(k, id)
    }
    fn list_blobs(&self, k: &str) -> Result<Vec<StoredBlob>> {
        self.check()?;
        self.inner.list_blobs(k)
    }
    fn upload_blob(&self, k: &str, hash: &str, path: &Path) -> Result<StoredBlob> {
        self.check()?;
        if self.uploads_broken.load(Ordering::SeqCst) {
            return Err(Error::Other("disk full".into()));
        }
        let stored = self.inner.upload_blob(k, hash, path)?;
        self.blob_uploads.fetch_add(1, Ordering::SeqCst);
        self.blob_bytes.fetch_add(stored.size, Ordering::SeqCst);
        Ok(stored)
    }
    fn download_blob(&self, k: &str, b: &StoredBlob, d: &Path) -> Result<()> {
        self.check()?;
        if let Some(hook) = self.on_blob_download.lock().unwrap().as_ref() {
            hook();
        }
        self.blob_downloads.fetch_add(1, Ordering::SeqCst);
        self.inner.download_blob(k, b, d)
    }
    fn remove_blob(&self, k: &str, b: &StoredBlob) -> Result<()> {
        self.check()?;
        self.inner.remove_blob(k, b)
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    saves: PathBuf,
    dest: PathBuf,
    work: PathBuf,
    known: KnownDirs,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let saves = home.join("AppData\\Roaming\\Studio\\Test Game");
    write(&saves.join("slot1.sav"), b"level 1");
    write(&saves.join("profile\\settings.ini"), b"volume=5");
    // The destination folder is chosen while it exists; a missing one means "unplugged".
    fs::create_dir_all(tmp.path().join("dest")).unwrap();
    Fixture {
        dest: tmp.path().join("dest"),
        work: tmp.path().join("work"),
        known: dirs_for(&home),
        home,
        saves,
        _tmp: tmp,
    }
}

/// Relative paths of every file under `dir`, sorted.
fn rels(dir: &Path) -> Vec<String> {
    archive::collect_files(&[(0, dir.to_path_buf())]).unwrap().into_iter().map(|e| e.rel).collect()
}

fn no_staging_left(saves: &Path) -> bool {
    fs::read_dir(saves.parent().unwrap()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(archive::STAGING_PREFIX))
}

fn work_is_clean(work: &Path) -> bool {
    !work.exists() || fs::read_dir(work).unwrap().next().is_none()
}

fn ctx<'a>(f: &'a Fixture, provider: &'a dyn BackupProvider, queue: Option<&'a PendingQueue>, retention: usize) -> BackupContext<'a> {
    BackupContext { provider, queue, known: &f.known, work_dir: &f.work, retention, progress: None, caches: None, views: None, machine: None, destination: None }
}

#[test]
fn backup_modify_restore_round_trip() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);

    // 1. Back up the original state.
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(first.state, BackupState::Ok);
    let first = first.backup.unwrap();
    assert_eq!(first.file_count, 2);
    let stored = f.dest.join("Test Game").join(&first.file_name);
    assert!(stored.is_file());
    let manifest = snapshot::read_snapshot(&stored).unwrap().base;
    assert_eq!(manifest.sources[0].path, "%APPDATA%\\Studio\\Test Game", "paths are stored as tokens");
    assert_eq!(manifest.game_name, "Test Game");
    assert_eq!(manifest.hash, first.hash);

    // 2. Play on: change one file, add one, delete one.
    write(&f.saves.join("slot1.sav"), b"level 9 - corrupted!");
    write(&f.saves.join("slot2.sav"), b"new slot");
    fs::remove_file(f.saves.join("profile\\settings.ini")).unwrap();

    // 3. Restore the first backup.
    let out = restore_backup(&ctx, &g, &first.id, t(5)).unwrap();
    assert_eq!(out.files_written, 2);
    assert_eq!(out.restored_folders, g.save_folders);
    assert!(out.skipped_sources.is_empty());
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(f.saves.join("profile\\settings.ini")).unwrap(), b"volume=5");
    assert!(!f.saves.join("slot2.sav").exists(), "a restore is a rollback: files that are not in the backup are removed");
    assert_eq!(rels(&f.saves), vec!["profile/settings.ini", "slot1.sav"], "exactly the backup's contents");

    // 4. The pre-restore state was kept as a safety backup and can itself be restored.
    let safety = out.safety_backup.expect("safety backup");
    assert_eq!(safety.kind, BackupKind::Safety);
    let (list, err) = list_backups(&ctx, &g);
    assert!(err.is_none());
    assert_eq!(list.iter().map(|b| b.kind).collect::<Vec<_>>(), vec![BackupKind::Safety, BackupKind::Manual]);
    restore_backup(&ctx, &g, &safety.id, t(6)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 9 - corrupted!");
    assert_eq!(fs::read(f.saves.join("slot2.sav")).unwrap(), b"new slot", "the removed file is in the safety backup");
    assert_eq!(rels(&f.saves), vec!["slot1.sav", "slot2.sav"]);
    assert!(work_is_clean(&f.work), "no scratch files left behind");
    assert!(no_staging_left(&f.saves));
}

#[test]
fn unchanged_saves_are_skipped_by_hash() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    assert_eq!(create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().state, BackupState::Ok);
    let again = create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(again.state, BackupState::Skipped);
    assert_eq!(provider.list("Test Game").unwrap().len(), 1);

    write(&f.saves.join("slot1.sav"), b"level 2");
    assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(2)).unwrap().state, BackupState::Ok);
    // Back to the first state: differs from the *latest*, so it is stored again.
    write(&f.saves.join("slot1.sav"), b"level 1");
    assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(3)).unwrap().state, BackupState::Ok);
    assert_eq!(provider.list("Test Game").unwrap().len(), 3);
}

#[test]
fn retention_keeps_only_the_newest() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 3);
    let g = game(&[&f.saves]);
    for i in 0..6 {
        write(&f.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(i)).unwrap().state, BackupState::Ok);
    }
    let (list, _) = list_backups(&ctx, &g);
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].created_at, iso(t(5)));
    assert_eq!(list[2].created_at, iso(t(3)));
}

#[test]
fn empty_or_missing_save_folders() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 3);
    assert!(matches!(create_backup(&ctx, &game(&[]), BackupKind::Manual, t(0)), Err(Error::Validation(_))));
    let missing = f.home.join("nope");
    let out = create_backup(&ctx, &game(&[&missing]), BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Skipped);
    assert!(out.backup.is_none());
    assert!(fs::read_dir(&f.dest).unwrap().next().is_none());
}

#[test]
fn restore_on_another_pc_maps_tokens_to_the_new_user() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx_a = ctx(&f, &provider, None, 10);
    let backup = create_backup(&ctx_a, &game(&[&f.saves]), BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    // Different user profile, same game, save folder at the equivalent location.
    let home_b = f.home.parent().unwrap().join("bob");
    let saves_b = home_b.join("AppData\\Roaming\\Studio\\Test Game");
    let known_b = dirs_for(&home_b);
    let ctx_b = BackupContext { provider: &provider, queue: None, known: &known_b, work_dir: &f.work, retention: 10, progress: None, caches: None, views: None, machine: None, destination: None };
    let out = restore_backup(&ctx_b, &game(&[&saves_b]), &backup.id, t(1)).unwrap();
    assert_eq!(out.files_written, 2);
    assert_eq!(fs::read(saves_b.join("slot1.sav")).unwrap(), b"level 1");
    assert!(out.safety_backup.is_none(), "nothing existed to protect");
}

#[test]
fn restore_never_writes_outside_configured_save_folders() {
    let f = fixture();
    let other = f.home.join("Documents\\Other Saves");
    write(&other.join("b.sav"), b"other");
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let backup = create_backup(&ctx, &game(&[&f.saves, &other]), BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    // The second folder is no longer configured: it must be skipped, not written.
    fs::remove_dir_all(&other).unwrap();
    write(&f.saves.join("slot1.sav"), b"changed");
    let out = restore_backup(&ctx, &game(&[&f.saves]), &backup.id, t(1)).unwrap();
    assert_eq!(out.skipped_sources, vec!["%DOCUMENTS%\\Other Saves".to_string()]);
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert!(!other.exists());

    // Nothing matches at all: refuse and write nothing.
    let elsewhere = f.home.join("Elsewhere");
    let err = restore_backup(&ctx, &game(&[&elsewhere]), &backup.id, t(2));
    assert!(matches!(err, Err(Error::Validation(_))), "{err:?}");
    assert!(!elsewhere.exists());
}

#[test]
fn restore_and_delete_only_accept_listed_ids() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let b = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    for bad in ["nope.zip", "..\\..\\evil.zip", "pending:nope.zip", ""] {
        assert!(restore_backup(&ctx, &g, bad, t(1)).is_err(), "{bad}");
        assert!(delete_backup(&ctx, &g, bad).is_err(), "{bad}");
    }
    delete_backup(&ctx, &g, &b.id).unwrap();
    assert!(provider.list("Test Game").unwrap().is_empty());
}

#[test]
fn offline_backups_are_queued_then_uploaded() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    provider.offline.store(true, Ordering::SeqCst);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 2);
    let g = game(&[&f.saves]);

    let out = create_backup(&ctx, &g, BackupKind::Auto, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued);
    assert!(out.message.contains("No internet connection"), "{}", out.message);
    assert!(out.backup.as_ref().unwrap().pending);
    assert_eq!(queue.count(), 1);
    assert!(work_is_clean(&f.work));

    // Same content while still offline: skipped against the queued copy.
    assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap().state, BackupState::Skipped);
    assert_eq!(queue.count(), 1);

    // The queue honours retention too.
    for i in 2..5 {
        write(&f.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(i)).unwrap().state, BackupState::Queued);
    }
    assert_eq!(queue.count(), 2);

    // Listing while offline still shows what is queued, and reports the error.
    let (list, err) = list_backups(&ctx, &g);
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|b| b.pending));
    assert!(matches!(err, Some(Error::Network(_))));

    // A queued backup can be restored without the destination.
    write(&f.saves.join("slot1.sav"), b"something else");
    let out = restore_backup(&ctx, &g, &list[1].id, t(6)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 3");
    assert!(out.safety_backup.unwrap().pending);

    // Still offline: flushing reports the failure and keeps everything.
    let queued_before = queue.count();
    let report = flush_queue(&provider, &queue, 2);
    assert_eq!(report.uploaded, 0);
    assert!(report.error.is_some());
    assert_eq!(report.remaining, queued_before);

    // Back online.
    provider.offline.store(false, Ordering::SeqCst);
    let report = flush_queue(&provider, &queue, 2);
    assert_eq!(report.uploaded, queued_before);
    assert_eq!(report.remaining, 0);
    assert!(report.error.is_none());
    let (list, err) = list_backups(&ctx, &g);
    assert!(err.is_none());
    assert_eq!(list.iter().filter(|b| b.kind != BackupKind::Safety).count(), 2, "retention applied after upload");
    assert_eq!(list.iter().filter(|b| b.kind == BackupKind::Safety).count(), 1, "the safety copy is kept beside them");
    assert!(list.iter().all(|b| !b.pending));
}

#[test]
fn without_a_queue_destination_errors_surface() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    provider.offline.store(true, Ordering::SeqCst);
    let ctx = ctx(&f, &provider, None, 2);
    let err = create_backup(&ctx, &game(&[&f.saves]), BackupKind::Manual, t(0));
    assert!(matches!(err, Err(Error::Network(_))));
    assert!(work_is_clean(&f.work));
}

#[test]
fn restore_is_cancelled_when_the_safety_backup_fails() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 5);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    write(&f.saves.join("slot1.sav"), b"precious progress");
    provider.uploads_broken.store(true, Ordering::SeqCst);
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Other(m)) if m.contains("Restore cancelled")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"precious progress", "saves untouched");
    assert!(work_is_clean(&f.work));
    assert!(no_staging_left(&f.saves));
}

/// Bytes that do not compress, so damage lands in file data rather than in a header.
fn noise(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

#[test]
fn a_corrupt_backup_is_rejected_whole_and_the_saves_are_untouched() {
    let f = fixture();
    write(&f.saves.join("world.bin"), &noise(40_000));
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    // Bit rot at the destination, in the stored copy of world.bin.
    let world = snapshot::read_snapshot(&f.dest.join("Test Game").join(&first.file_name)).unwrap();
    let world = &world.files.iter().find(|x| x.path == "world.bin").unwrap().sha256;
    let stored = f.dest.join("Test Game").join(BLOBS_DIR).join(world);
    let mut bytes = fs::read(&stored).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0xFF;
    fs::write(&stored, bytes).unwrap();

    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&f.saves.join("slot9.sav"), b"new");
    // Changed here too, so the damaged blob is needed. (A file still holding exactly
    // the backed-up bytes is taken from the save folder, and its blob is not read.)
    write(&f.saves.join("world.bin"), b"changed");
    let before = rels(&f.saves);
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Archive(_))), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7", "not one file was replaced");
    assert_eq!(rels(&f.saves), before);
    assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));
    // The safety backup comes first: the saves as they were are stored too.
    assert_eq!(provider.list("Test Game").unwrap().len(), 2);
}

#[test]
fn a_backup_whose_files_do_not_match_its_manifest_hash_is_rejected() {
    use std::io::Write as _;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = legacy_zip_backup(&f, &provider, &g, t(0));

    // Same manifest, same sizes, valid CRCs, different bytes.
    let stored = f.dest.join("Test Game").join(&first.file_name);
    let manifest = archive::read_manifest(&stored).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(&stored).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("saves/0/slot1.sav", options).unwrap();
    zip.write_all(b"LEVEL 9").unwrap();
    zip.start_file("saves/0/profile/settings.ini", options).unwrap();
    zip.write_all(b"volume=0").unwrap();
    zip.start_file(archive::MANIFEST_NAME, options).unwrap();
    zip.write_all(serde_json::to_string(&manifest).unwrap().as_bytes()).unwrap();
    zip.finish().unwrap();

    write(&f.saves.join("slot1.sav"), b"level 2");
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Archive(m)) if m.contains("do not match")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
    assert!(no_staging_left(&f.saves));
}

#[test]
fn a_failed_swap_puts_the_saves_back_and_says_so() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    write(&f.saves.join("slot1.sav"), b"level 5");
    write(&f.saves.join("aaa.sav"), b"moved first, then moved back");
    // Readable by others (so it can be backed up) but not movable: no FILE_SHARE_DELETE.
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(f.saves.join("slot1.sav")).unwrap();
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    drop(lock);
    assert!(matches!(&err, Err(Error::Other(m)) if m.contains("nothing was changed")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 5");
    assert_eq!(rels(&f.saves), vec!["aaa.sav", "profile/settings.ini", "slot1.sav"]);
    assert!(no_staging_left(&f.saves));
    // The safety backup was still taken, so even this failure cost nothing.
    assert!(provider.list("Test Game").unwrap().iter().any(|b| b.meta.kind == BackupKind::Safety));
}

#[test]
fn a_swap_that_cannot_be_undone_names_the_safety_backup() {
    let safety = BackupOutcome {
        state: BackupState::Queued,
        message: String::new(),
        backup: Some(BackupSummary {
            id: "pending:20260301T120500Z_safety_ab12cd34.zip".into(),
            file_name: "20260301T120500Z_safety_ab12cd34.zip".into(),
            size_bytes: 1,
            created_at: iso(t(5)),
            kind: BackupKind::Safety,
            hash: "h".into(),
            file_count: 1,
            total_bytes: 1,
            pending: true,
            format: BackupFormat::Zip,
            added_bytes: 1,
            pinned: false,
            label: String::new(),
            machine: None,
            incomplete: false,
        }),
        queue_reason: Some(QueueReason::Unreachable),
        skipped_links: Vec::new(),
    };
    let stranded = archive::CommitFailure {
        error: Error::Io(std::io::Error::other("device not ready")),
        rolled_back: false,
        originals: vec![PathBuf::from("D:\\Saves\\.fireplace-restore-abc\\old")],
    };
    let message = restore_failure(stranded, &safety).to_string();
    assert!(message.contains("20260301T120500Z_safety_ab12cd34.zip"), "{message}");
    assert!(message.contains("kept on this PC") && message.contains("finish putting them back"), "{message}");
    assert!(!message.contains("Restore that backup"), "it must not advise a restore that would be refused: {message}");
    assert!(message.contains("D:\\Saves\\.fireplace-restore-abc\\old"), "{message}");

    let undone = archive::CommitFailure { error: Error::Io(std::io::Error::other("in use")), rolled_back: true, originals: vec![] };
    assert!(restore_failure(undone, &safety).to_string().contains("nothing was changed"));
}

#[test]
fn links_in_save_folders_are_reported_not_silently_dropped() {
    let f = fixture();
    let elsewhere = f.home.join("elsewhere");
    write(&elsewhere.join("cloud.sav"), b"x");
    let link = f.saves.join("linked");
    let made = std::process::Command::new(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()))
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(&elsewhere)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(made.success());

    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let out = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Ok);
    assert_eq!(out.skipped_links, vec![link.to_string_lossy().into_owned()]);
    assert!(out.message.contains("Backed up 2 files") && out.message.contains("1 link"), "{}", out.message);
    let backup = out.backup.unwrap();
    let manifest = snapshot::read_snapshot(&f.dest.join("Test Game").join(&backup.file_name)).unwrap().base;
    assert_eq!(manifest.skipped_links, vec!["0/linked".to_string()]);

    // Restoring over a folder that holds a link is refused up front, with nothing changed.
    write(&f.saves.join("slot1.sav"), b"level 3");
    let err = restore_backup(&ctx, &g, &backup.id, t(1));
    assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("link")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 3");
    assert_eq!(provider.list("Test Game").unwrap().len(), 1, "refused before the safety backup");
    fs::remove_dir(&link).unwrap();
    restore_backup(&ctx, &g, &backup.id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn the_backup_just_made_survives_retention_even_if_the_clock_went_backwards() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    for (i, minutes) in [(0, 100), (1, 101)] {
        write(&f.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        create_backup(&ctx, &g, BackupKind::Auto, t(minutes)).unwrap();
    }
    // The PC's clock is now an hour and a half behind.
    write(&f.saves.join("slot1.sav"), b"the newest progress");
    let latest = create_backup(&ctx, &g, BackupKind::Auto, t(10)).unwrap().backup.unwrap();
    let kept = provider.list("Test Game").unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().any(|b| b.id == latest.id), "the backup that was just made must not be the one pruned");
    assert!(kept.iter().any(|b| b.meta.created_at == iso(t(101))));
}

#[test]
fn with_no_destination_set_up_backups_wait_in_a_bounded_queue_and_stay_usable() {
    let f = fixture();
    let nowhere = crate::provider::Unconfigured::new("the backup folder", "No backup folder is set. Choose one in Settings.");
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &nowhere, Some(&queue), 3);
    let g = game(&[&f.saves]);

    let out = create_backup(&ctx, &g, BackupKind::Auto, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued, "saved locally, not an error");
    assert_eq!(out.queue_reason, Some(QueueReason::NotSetUp));
    assert!(out.message.starts_with("Waiting for the backup folder"), "{}", out.message);
    for i in 1..6 {
        write(&f.saves.join("slot1.sav"), format!("stage {i}").as_bytes());
        assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(i)).unwrap().state, BackupState::Queued);
    }
    assert_eq!(queue.count(), 3, "the queue is held to the retention count");

    // Queued backups are listed, can be restored (with their safety copy queued too) and deleted.
    let (list, err) = list_backups(&ctx, &g);
    assert!(matches!(err, Some(Error::NotConfigured(_))));
    assert_eq!(list.iter().map(|b| b.created_at.clone()).collect::<Vec<_>>(), vec![iso(t(5)), iso(t(4)), iso(t(3))]);
    write(&f.saves.join("slot1.sav"), b"unsaved progress");
    write(&f.saves.join("extra.sav"), b"x");
    let restored = restore_backup(&ctx, &g, &list[1].id, t(7)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"stage 4");
    assert!(!f.saves.join("extra.sav").exists());
    let safety = restored.safety_backup.unwrap();
    assert!(safety.pending && safety.kind == BackupKind::Safety);
    assert!(queue.path("Test Game", &safety.file_name).unwrap().is_file());

    delete_backup(&ctx, &g, &safety.id).unwrap();
    assert!(!queue.path("Test Game", &safety.file_name).unwrap().exists());
    assert!(delete_backup(&ctx, &g, &safety.id).is_err(), "already gone");
    assert!(delete_backup(&ctx, &g, "20260301T120000Z_auto_00000000.zip").is_err(), "a remote id needs the destination");
}

#[test]
fn an_unplugged_backup_folder_queues_instead_of_losing_the_backup() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let g = game(&[&f.saves]);
    assert_eq!(create_backup(&ctx, &g, BackupKind::Auto, t(0)).unwrap().state, BackupState::Ok);

    let parked = f.dest.with_file_name("dest-unplugged");
    fs::rename(&f.dest, &parked).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let out = create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::Unreachable)));
    assert!(out.message.contains("can't be reached"), "{}", out.message);
    assert_eq!(queue.count(), 1);
    assert!(!f.dest.exists(), "the missing folder is not recreated somewhere else");
    let (list, err) = list_backups(&ctx, &g);
    assert!(matches!(err, Some(Error::Unreachable(_))), "unreachable, not 'no backups'");
    assert_eq!(list.len(), 1);

    fs::rename(&parked, &f.dest).unwrap();
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!((report.uploaded, report.remaining, report.error), (1, 0, None));
    assert_eq!(provider.list("Test Game").unwrap().len(), 2);
}

/// Refuses uploads for one game only, the way a single bad file or folder would.
struct Picky {
    inner: LocalFolderProvider,
    refuse_key: &'static str,
    offline: AtomicBool,
}

impl BackupProvider for Picky {
    fn label(&self) -> &'static str {
        "Google Drive"
    }
    fn list(&self, k: &str) -> Result<Vec<StoredBackup>> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(Error::Network("No internet connection.".into()));
        }
        self.inner.list(k)
    }
    fn upload(&self, k: &str, n: &str, z: &Path, m: &BackupMeta) -> Result<StoredBackup> {
        if k == self.refuse_key {
            return Err(Error::Remote { status: 403, message: "Google Drive refused this file.".into() });
        }
        self.inner.upload(k, n, z, m)
    }
    fn download(&self, k: &str, id: &str, d: &Path) -> Result<()> {
        self.inner.download(k, id, d)
    }
    fn remove(&self, k: &str, id: &str) -> Result<()> {
        self.inner.remove(k, id)
    }
    fn list_blobs(&self, k: &str) -> Result<Vec<StoredBlob>> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(Error::Network("No internet connection.".into()));
        }
        self.inner.list_blobs(k)
    }
    fn upload_blob(&self, k: &str, hash: &str, path: &Path) -> Result<StoredBlob> {
        self.inner.upload_blob(k, hash, path)
    }
    fn download_blob(&self, k: &str, b: &StoredBlob, d: &Path) -> Result<()> {
        self.inner.download_blob(k, b, d)
    }
    fn remove_blob(&self, k: &str, b: &StoredBlob) -> Result<()> {
        self.inner.remove_blob(k, b)
    }
}

#[test]
fn flush_carries_on_past_one_games_failure_and_reports_it() {
    let f = fixture();
    let nowhere = crate::provider::Unconfigured::new("Google Drive", "not connected");
    let queue = PendingQueue::new(f.home.join("queue"));
    let offline_ctx = ctx(&f, &nowhere, Some(&queue), 5);
    let mut bad = game(&[&f.saves]);
    bad.backup_key = "A Bad Game".into();
    let good = game(&[&f.saves]);
    create_backup(&offline_ctx, &bad, BackupKind::Auto, t(0)).unwrap();
    create_backup(&offline_ctx, &good, BackupKind::Auto, t(0)).unwrap();
    let queued = queue.count();
    assert!(queued >= 2);

    let provider = Picky { inner: LocalFolderProvider::new(&f.dest).unwrap(), refuse_key: "A Bad Game", offline: AtomicBool::new(false) };
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!(report.uploaded, 1, "the second game still went up");
    assert_eq!(report.uploaded_keys, vec!["Test Game".to_string()]);
    assert_eq!(report.remaining, queued - 1);
    assert!(report.failures.iter().all(|x| x.game_key == "A Bad Game" && x.message.contains("refused")), "{:?}", report.failures);
    assert!(!report.failures.is_empty() && report.error.is_some() && !report.needs_reconnect);

    // A destination-wide failure ends the round and is reported for every waiting game.
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(&offline_ctx, &good, BackupKind::Auto, t(6)).unwrap();
    provider.offline.store(true, Ordering::SeqCst);
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!(report.uploaded, 0);
    let keys: Vec<&str> = report.failures.iter().map(|x| x.game_key.as_str()).collect();
    assert_eq!(keys, vec!["A Bad Game", "Test Game"]);
}

#[test]
fn flush_leaves_busy_games_for_the_next_round() {
    let f = fixture();
    let nowhere = crate::provider::Unconfigured::new("Google Drive", "not connected");
    let queue = PendingQueue::new(f.home.join("queue"));
    let offline_ctx = ctx(&f, &nowhere, Some(&queue), 5);
    let mut other = game(&[&f.saves]);
    other.backup_key = "Other Game".into();
    create_backup(&offline_ctx, &other, BackupKind::Auto, t(0)).unwrap();
    create_backup(&offline_ctx, &game(&[&f.saves]), BackupKind::Auto, t(0)).unwrap();

    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let report = flush_queue_with(&provider, &queue, 5, |key| (key != "Test Game").then_some(()));
    assert_eq!((report.uploaded, report.skipped_busy, report.remaining), (1, 1, 1));
    assert!(report.error.is_none());
    assert_eq!(queue.list("Test Game").unwrap().len(), 1, "the busy game's queue was not touched");
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!((report.uploaded, report.skipped_busy, report.remaining), (1, 0, 0));
}

#[test]
fn restoring_the_oldest_backup_with_retention_full_never_deletes_it() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    let oldest = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(provider.list("Test Game").unwrap().len(), 2, "retention is exactly full");

    // The swap fails (a save file is held open). The safety backup has been taken by
    // then; the backup being restored must still be there to try again with.
    write(&f.saves.join("slot1.sav"), b"level 3");
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _lock = fs::OpenOptions::new().read(true).share_mode(1).open(f.saves.join("slot1.sav")).unwrap();
        assert!(restore_backup(&ctx, &g, &oldest.id, t(5)).is_err());
    }
    let after_failure = provider.list("Test Game").unwrap();
    assert!(after_failure.iter().any(|b| b.id == oldest.id), "the backup being restored was pruned before the swap");
    assert_eq!(after_failure.len(), 3, "nothing at all is pruned until the swap has succeeded");

    // And when it succeeds, it is still not the one retention removes.
    let out = restore_backup(&ctx, &g, &oldest.id, t(6)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    let kept = provider.list("Test Game").unwrap();
    assert!(kept.iter().any(|b| b.id == oldest.id));
    assert_eq!(kept.iter().filter(|b| b.meta.kind != BackupKind::Safety).count(), 2, "safety copies do not push real backups out");
    assert!(kept.iter().any(|b| Some(&b.id) == out.safety_backup.as_ref().map(|s| &s.id)) || out.safety_backup.is_some());
    assert_eq!(out.safety_state, BackupState::Skipped, "level 3 was already saved by the first attempt's safety copy");
}

#[test]
fn safety_backups_have_a_small_cap_of_their_own() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    let base = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    for i in 1..=6 {
        write(&f.saves.join("slot1.sav"), format!("attempt {i}").as_bytes());
        restore_backup(&ctx, &g, &base.id, t(i)).unwrap();
    }
    let kept = provider.list("Test Game").unwrap();
    let safeties: Vec<_> = kept.iter().filter(|b| b.meta.kind == BackupKind::Safety).collect();
    assert_eq!(safeties.len(), SAFETY_BACKUPS_KEPT);
    assert!(safeties.iter().any(|b| b.meta.created_at == iso(t(6))), "the newest safety copies are the ones kept");
    assert!(kept.iter().any(|b| b.id == base.id));
}

#[test]
fn a_backup_can_be_built_first_and_sent_afterwards() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let seen = std::sync::Mutex::new(Vec::<Progress>::new());
    let record = |p: Progress| seen.lock().unwrap().push(p);
    let ctx = BackupContext { provider: &provider, queue: Some(&queue), known: &f.known, work_dir: &f.work, retention: 5, progress: Some(&record), caches: None, views: None, machine: None, destination: None };
    let g = game(&[&f.saves]);

    // Phase one touches no network: the zip lands in the local queue.
    let remote = remote_view(&provider, "Test Game");
    provider.offline.store(true, Ordering::SeqCst);
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Auto, t(0), remote).unwrap() else { panic!("expected a queued backup") };
    assert!(queued.pending.id.starts_with(PENDING_PREFIX));
    assert_eq!(queue.count(), 1);
    assert!(work_is_clean(&f.work));
    assert!(seen.lock().unwrap().iter().all(|p| p.stage == Stage::Zipping));
    let zipped = seen.lock().unwrap().last().copied().unwrap();
    // Read once to hash, and once more to pack: nothing was stored before.
    assert_eq!((zipped.done, zipped.total), (30, 30), "bytes of save data read");

    // Phase two, destination down: still queued, with the reason.
    let out = send_queued(&ctx, "Test Game", queued).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::Unreachable)));
    assert_eq!(queue.count(), 1);

    // Unchanged saves are recognised against the queued copy.
    let remote = remote_view(&provider, "Test Game");
    assert!(matches!(prepare_backup(&ctx, &g, BackupKind::Auto, t(1), remote).unwrap(), Prepared::Skipped(o) if o.state == BackupState::Skipped));

    // Destination back: phase two uploads and empties the queue.
    provider.offline.store(false, Ordering::SeqCst);
    write(&f.saves.join("slot1.sav"), b"level 2");
    seen.lock().unwrap().clear();
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(2), remote_view(&provider, "Test Game")).unwrap() else { panic!() };
    let out = send_queued(&ctx, "Test Game", queued).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert!(out.message.starts_with("Backed up 2 files to Google Drive"), "{}", out.message);
    assert_eq!(queue.list("Test Game").unwrap().len(), 1, "only the earlier one is still waiting");
    let stages: Vec<Stage> = seen.lock().unwrap().iter().map(|p| p.stage).collect();
    assert!(stages.contains(&Stage::Zipping) && stages.contains(&Stage::Uploading), "{stages:?}");
    let last = seen.lock().unwrap().last().copied().unwrap();
    assert!(last.stage == Stage::Uploading && last.done == last.total && last.total > 0);

    // A problem that is not about the destination is an error (the backup stays queued).
    provider.uploads_broken.store(true, Ordering::SeqCst);
    write(&f.saves.join("slot1.sav"), b"level 3");
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(3), remote_view(&provider, "Test Game")).unwrap() else { panic!() };
    assert!(send_queued(&ctx, "Test Game", queued).is_err());
    assert_eq!(queue.list("Test Game").unwrap().len(), 2);
}

#[test]
fn restore_reports_progress_for_download_and_verification() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx(&f, &provider, None, 5), &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"changed");
    let seen = std::sync::Mutex::new(Vec::<Progress>::new());
    let record = |p: Progress| seen.lock().unwrap().push(p);
    let ctx = BackupContext { provider: &provider, queue: None, known: &f.known, work_dir: &f.work, retention: 5, progress: Some(&record), caches: None, views: None, machine: None, destination: None };
    restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    let seen = seen.into_inner().unwrap();
    let order: Vec<Stage> = seen.iter().map(|p| p.stage).fold(Vec::new(), |mut acc, s| {
        if acc.last() != Some(&s) {
            acc.push(s);
        }
        acc
    });
    // The safety backup first, then only what is not on this PC already is fetched.
    assert_eq!(order, vec![Stage::Zipping, Stage::Uploading, Stage::Downloading, Stage::Verifying]);
    assert_eq!(seen.iter().rfind(|p| p.stage == Stage::Verifying).map(|p| (p.done, p.total)), Some((15, 15)));
}

#[test]
fn queue_statistics_do_not_open_the_zips() {
    let f = fixture();
    let queue = PendingQueue::new(f.home.join("queue"));
    // Files that are not readable zips at all: counting must not depend on reading them.
    write(&f.home.join("queue/Game A/20260301T120000Z_auto_aaaaaaaa.zip"), &[0u8; 1000]);
    write(&f.home.join("queue/Game A/20260301T120100Z_auto_bbbbbbbb.zip"), &[0u8; 500]);
    write(&f.home.join("queue/Game A/notes.txt"), b"ignored");
    write(&f.home.join("queue/Game B/20260301T120000Z_manual_cccccccc.zip"), &[0u8; 7]);
    fs::create_dir_all(f.home.join("queue/Empty Game")).unwrap();
    let stats = queue.stats();
    assert_eq!(stats.get("Game A"), Some(&(2, 1500)));
    assert_eq!(stats.get("Game B"), Some(&(1, 7)));
    assert_eq!(stats.len(), 2);
    assert_eq!(queue.count(), 3);
}

#[test]
fn a_game_with_an_unfinished_restore_is_neither_backed_up_nor_restored() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 5);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");

    // A restore whose swap was cut off: an unfinished journal sits beside the save folder.
    let stage = fs::canonicalize(f.saves.parent().unwrap()).unwrap().join(format!("{}abcdef123456", archive::STAGING_PREFIX));
    fs::create_dir_all(stage.join("old")).unwrap();
    let journal = serde_json::json!({ "version": 2, "done": false, "folders": [{
        "root": fs::canonicalize(&f.saves).unwrap().to_string_lossy(), "stage": stage.to_string_lossy(), "originals": [], "incoming": [] }] });
    fs::write(stage.join("journal.json"), journal.to_string()).unwrap();

    for kind in [BackupKind::Manual, BackupKind::Auto, BackupKind::Safety] {
        let err = create_backup(&ctx, &g, kind, t(1));
        assert!(matches!(&err, Err(Error::Validation(m)) if m == UNFINISHED_RESTORE), "{err:?}");
    }
    let err = restore_backup(&ctx, &g, &first.id, t(2));
    assert!(matches!(&err, Err(Error::Validation(m)) if m == UNFINISHED_RESTORE), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
    assert_eq!(provider.list("Test Game").unwrap().len(), 1, "no half-and-half backup was taken");

    // Settled (here: given up on), everything works again.
    assert_eq!(archive::abandon_interrupted(&f.saves).len(), 1);
    restore_backup(&ctx, &g, &first.id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

// ---- incremental backups --------------------------------------------------------

/// A zip backup exactly as versions before incremental backups made them, stored at
/// the destination.
pub(crate) fn legacy_zip_for(known: &KnownDirs, work: &Path, provider: &dyn BackupProvider, g: &Game, at: DateTime<Utc>) -> StoredBackup {
    let sources: Vec<(u32, PathBuf)> = g.save_folders.iter().enumerate().map(|(i, p)| (i as u32, PathBuf::from(p))).collect();
    let entries = archive::collect_files(&sources).unwrap();
    let tokens = known.token_env(game_dir(g).as_deref());
    let draft = BackupManifest {
        format_version: 1,
        app: APP_TAG.into(),
        game_id: g.id.clone(),
        game_name: g.name.clone(),
        backup_key: g.backup_key.clone(),
        created_at: iso(at),
        kind: BackupKind::Manual,
        sources: sources
            .iter()
            .map(|(i, d)| ManifestSource { index: *i, path: tokens.tokenize(&d.to_string_lossy()), file_count: 0, total_bytes: 0 })
            .collect(),
        file_count: 0,
        total_bytes: 0,
        hash: String::new(),
        skipped_links: vec![],
    };
    fs::create_dir_all(work).unwrap();
    let zip = work.join(format!("legacy-{}.zip", random_hex(4)));
    let m = archive::write_backup_zip(&zip, &draft, &entries).unwrap();
    let name = format!("{}_manual_{}.zip", at.format("%Y%m%dT%H%M%SZ"), &m.hash[..8]);
    let meta = BackupMeta { created_at: m.created_at.clone(), kind: m.kind, hash: m.hash.clone(), file_count: m.file_count, total_bytes: m.total_bytes, ..Default::default() };
    let stored = provider.upload(&g.backup_key, &name, &zip, &meta).unwrap();
    fs::remove_file(&zip).unwrap();
    stored
}

fn legacy_zip_backup(f: &Fixture, provider: &dyn BackupProvider, g: &Game, at: DateTime<Utc>) -> StoredBackup {
    legacy_zip_for(&f.known, &f.work, provider, g, at)
}

/// Blobs stored at a local destination for the test game.
fn dest_blobs(f: &Fixture) -> BTreeMap<String, u64> {
    snapshot::list_blob_dir(&f.dest.join("Test Game").join(BLOBS_DIR)).unwrap()
}

fn manifest_of(f: &Fixture, b: &BackupSummary) -> SnapshotManifest {
    snapshot::read_snapshot(&f.dest.join("Test Game").join(&b.file_name)).unwrap()
}

/// Ten "save games" of incompressible data, like a game with many slots.
fn many_slots(f: &Fixture) {
    for i in 0..10u8 {
        let mut data = noise(20_000);
        data[0] = i;
        write(&f.saves.join(format!("slots/slot{i:02}.lsv")), &data);
    }
}

#[test]
fn a_new_backup_stores_only_the_files_that_changed() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);

    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    assert_eq!(first.format, BackupFormat::Snapshot);
    assert_eq!(first.file_count, 12);
    assert_eq!(provider.blob_uploads.load(Ordering::SeqCst), 12);
    assert_eq!(dest_blobs(&f).len(), 12);
    let all: u64 = dest_blobs(&f).values().sum();
    assert_eq!((first.size_bytes, first.added_bytes), (all, all), "the first backup adds everything it needs");
    assert!(all > 200_000, "incompressible slots are stored whole");

    // One slot changes: one new blob goes up, and the backup is small.
    let mut changed = noise(20_000);
    changed[0] = 0xEE;
    write(&f.saves.join("slots/slot03.lsv"), &changed);
    provider.blob_uploads.store(0, Ordering::SeqCst);
    provider.blob_bytes.store(0, Ordering::SeqCst);
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    assert_eq!(provider.blob_uploads.load(Ordering::SeqCst), 1, "only the changed slot was uploaded");
    let sent = provider.blob_bytes.load(Ordering::SeqCst);
    assert!(sent > 19_000 && sent < 21_000, "about one slot's worth: {sent}");
    assert_eq!(second.added_bytes, sent);
    assert!(second.size_bytes > all - 21_000, "restoring it still needs everything: {}", second.size_bytes);
    assert_eq!(dest_blobs(&f).len(), 13);

    // Both backups restore exactly their own state.
    restore_backup(&ctx, &g, &first.id, t(2)).unwrap();
    assert_ne!(fs::read(f.saves.join("slots/slot03.lsv")).unwrap(), changed);
    let list = provider.list("Test Game").unwrap();
    restore_backup(&ctx, &g, &second.id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("slots/slot03.lsv")).unwrap(), changed);
    assert_eq!(rels(&f.saves).len(), 12);
    assert!(list.len() >= 2 && work_is_clean(&f.work) && no_staging_left(&f.saves));
}

#[test]
fn identical_files_share_one_blob() {
    let f = fixture();
    write(&f.saves.join("copy-a.sav"), b"same bytes");
    write(&f.saves.join("deep/copy-b.sav"), b"same bytes");
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let b = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    assert_eq!(b.file_count, 4);
    assert_eq!(dest_blobs(&f).len(), 3);
    fs::remove_dir_all(&f.saves).unwrap();
    write(&f.saves.join("x"), b"x");
    restore_backup(&ctx, &g, &b.id, t(1)).unwrap();
    assert_eq!(fs::read(f.saves.join("deep/copy-b.sav")).unwrap(), b"same bytes");
    assert_eq!(rels(&f.saves), vec!["copy-a.sav", "deep/copy-b.sav", "profile/settings.ini", "slot1.sav"]);
}

#[test]
fn retention_removes_backups_then_only_the_blobs_nothing_else_needs() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let first_blobs = manifest_of(&f, &first).blob_hashes();
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 3");
    let third = create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap().backup.unwrap();

    let list = provider.list("Test Game").unwrap();
    assert_eq!(list.len(), 2);
    assert!(!list.iter().any(|b| b.id == first.id), "the oldest went");
    let blobs = dest_blobs(&f);
    // settings.ini is shared by every backup and stays; "level 1" was only in the first.
    assert_eq!(blobs.len(), 3, "{blobs:?}");
    let level1 = first_blobs.iter().find(|h| !manifest_of(&f, &third).blob_hashes().contains(*h)).unwrap();
    assert!(!blobs.contains_key(level1), "the blob only the pruned backup needed was collected");
    for b in &list {
        for h in snapshot::read_snapshot(&f.dest.join("Test Game").join(&b.file_name)).unwrap().blob_hashes() {
            assert!(blobs.contains_key(&h), "a blob a remaining backup needs was deleted");
        }
    }
    // And every remaining backup still restores.
    for (i, b) in list.iter().enumerate() {
        restore_backup(&ctx, &g, &b.id, t(10 + i as i64)).unwrap();
    }
}

#[test]
fn deleting_a_backup_keeps_blobs_other_backups_share() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    assert_eq!(dest_blobs(&f).len(), 3);

    delete_backup(&ctx, &g, &second.id).unwrap();
    assert_eq!(dest_blobs(&f).len(), 2, "level 2 is gone; the shared settings file is not");
    write(&f.saves.join("slot1.sav"), b"something");
    restore_backup(&ctx, &g, &first.id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");

    for b in provider.list("Test Game").unwrap() {
        delete_backup(&ctx, &g, &b.id).unwrap();
    }
    assert!(dest_blobs(&f).is_empty(), "with no backups left, no blobs are left");
}

#[test]
fn a_backup_with_a_missing_blob_is_refused_and_nothing_changes() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let gone = manifest_of(&f, &first).files.iter().find(|x| x.path == "slot1.sav").unwrap().sha256.clone();
    fs::remove_file(f.dest.join("Test Game").join(BLOBS_DIR).join(&gone)).unwrap();

    write(&f.saves.join("slot1.sav"), b"level 7");
    let before = rels(&f.saves);
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Archive(m)) if m.contains("1 of the files it needs is missing") && m.contains("Nothing was changed")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7");
    assert_eq!(rels(&f.saves), before);
    assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));
    // The safety backup comes first (its reading of the saves says which files can stay),
    // so the saves as they are now are also stored.
    assert_eq!(provider.list("Test Game").unwrap().len(), 2);
}

#[test]
fn a_blob_that_does_not_match_its_hash_is_refused_and_nothing_changes() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // A well-formed blob, but of other content: decompresses fine, hashes wrong.
    let target = manifest_of(&f, &first).files.iter().find(|x| x.path == "slot1.sav").unwrap().sha256.clone();
    let other = f.home.join("other.bin");
    write(&other, b"level X");
    let scratch = f.home.join("blobscratch");
    let w = snapshot::write_blob(&other, &scratch, &mut |_| {}).unwrap().unwrap();
    fs::copy(scratch.join(&w.hash), f.dest.join("Test Game").join(BLOBS_DIR).join(&target)).unwrap();

    write(&f.saves.join("slot1.sav"), b"level 7");
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Archive(m)) if m.contains("does not match its record")), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7");
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=5");
    assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));
}

#[test]
fn a_tampered_snapshot_manifest_is_refused() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let path = f.dest.join("Test Game").join(&first.file_name);
    let text = fs::read_to_string(&path).unwrap().replace("slot1.sav", "slot2.sav");
    fs::write(&path, text).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 7");
    // Its listing no longer reads either, so it cannot even be picked.
    assert!(restore_backup(&ctx, &g, &first.id, t(1)).is_err());
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7");
}

#[test]
fn a_crash_between_blobs_and_manifest_leaves_a_queued_backup_that_finishes_later() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let g = game(&[&f.saves]);

    // The blobs go up, then the connection drops before the manifest does.
    provider.manifests_fail.store(true, Ordering::SeqCst);
    let out = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert_eq!(out.state, BackupState::Queued, "{}", out.message);
    assert_eq!(dest_blobs(&f).len(), 12, "the blobs arrived");
    assert!(provider.list("Test Game").unwrap().is_empty(), "no manifest at the destination, so no backup there yet");
    assert_eq!(queue.count(), 1);

    // Garbage collection meanwhile (say, another backup deleted) keeps them: the queued backup needs them.
    assert_eq!(collect_garbage(&provider, Some(&queue), "Test Game").unwrap(), 0);
    assert_eq!(dest_blobs(&f).len(), 12);

    provider.manifests_fail.store(false, Ordering::SeqCst);
    provider.blob_uploads.store(0, Ordering::SeqCst);
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!((report.uploaded, report.remaining), (1, 0), "{:?}", report.error);
    assert_eq!(provider.blob_uploads.load(Ordering::SeqCst), 0, "nothing was sent twice");
    assert!(!f.home.join("queue").join("Test Game").exists(), "the queue's blobs went with it");
    let b = &list_backups(&ctx, &g).0[0];
    assert!(!b.pending);
    write(&f.saves.join("slot1.sav"), b"changed");
    restore_backup(&ctx, &g, &b.id, t(1)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn orphaned_blobs_without_any_backup_are_collected() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 5);
    let g = game(&[&f.saves]);
    provider.manifests_fail.store(true, Ordering::SeqCst);
    assert!(create_backup(&ctx, &g, BackupKind::Manual, t(0)).is_err(), "without a queue the failure surfaces");
    assert_eq!(dest_blobs(&f).len(), 2);
    assert_eq!(collect_garbage(&provider, None, "Test Game").unwrap(), 2, "nothing needs them");
    assert!(dest_blobs(&f).is_empty());
    assert!(work_is_clean(&f.work));
}

#[test]
fn old_zip_backups_still_list_restore_count_for_no_changes_and_retire() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    let zip = legacy_zip_backup(&f, &provider, &g, t(0));

    // Unchanged saves: the zip already holds this state.
    let again = create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(again.state, BackupState::Skipped, "{}", again.message);

    write(&f.saves.join("slot1.sav"), b"level 2");
    let snap = create_backup(&ctx, &g, BackupKind::Auto, t(2)).unwrap().backup.unwrap();
    let (list, _) = list_backups(&ctx, &g);
    assert_eq!(list.iter().map(|b| b.format).collect::<Vec<_>>(), vec![BackupFormat::Snapshot, BackupFormat::Zip]);
    assert_eq!(list[1].added_bytes, list[1].size_bytes, "a zip's space is its own size");
    let used = storage_used(&ctx, &g, &list).unwrap();
    assert_eq!(used, list[1].size_bytes + dest_blobs(&f).values().sum::<u64>());

    // The zip restores as it always did.
    let out = restore_backup(&ctx, &g, &zip.id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(out.safety_state, BackupState::Skipped, "level 2 was already in the snapshot");
    restore_backup(&ctx, &g, &snap.id, t(4)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");

    // Retention retires it like any other backup.
    write(&f.saves.join("slot1.sav"), b"level 3");
    create_backup(&ctx, &g, BackupKind::Auto, t(5)).unwrap();
    let list = provider.list("Test Game").unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(StoredBackup::is_snapshot), "the zip was the oldest");
    // And one can be deleted by hand.
    let zip2 = legacy_zip_backup(&f, &provider, &g, t(6));
    delete_backup(&ctx, &g, &zip2.id).unwrap();
    assert!(!provider.list("Test Game").unwrap().iter().any(|b| b.id == zip2.id));
}

#[test]
fn offline_snapshots_keep_their_blobs_in_the_queue_once_and_send_only_what_is_missing() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let g = game(&[&f.saves]);
    let queued_blobs = || snapshot::list_blob_dir(&queue.blobs_dir("Test Game").unwrap()).unwrap();

    // Online first: everything goes up, nothing stays behind.
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    assert!(queued_blobs().is_empty());

    // Offline: the destination's blobs are unknown, so the queue keeps a full copy...
    provider.offline.store(true, Ordering::SeqCst);
    write(&f.saves.join("slot1.sav"), b"level 2");
    let a = create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap();
    assert_eq!(a.state, BackupState::Queued);
    assert_eq!(queued_blobs().len(), 12);
    // ...but only once: a second offline backup adds just its changed file.
    write(&f.saves.join("slot1.sav"), b"level 3");
    create_backup(&ctx, &g, BackupKind::Auto, t(2)).unwrap();
    assert_eq!(queued_blobs().len(), 13);
    let (_, bytes) = queue.stats()["Test Game"];
    assert!(bytes >= queued_blobs().values().sum::<u64>(), "queue size counts the blobs");

    // A queued backup restores without the destination.
    restore_backup(&ctx, &g, &a.backup.unwrap().id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");

    // Back online: only the blobs the destination lacks are sent.
    provider.offline.store(false, Ordering::SeqCst);
    provider.blob_uploads.store(0, Ordering::SeqCst);
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!(report.remaining, 0, "{:?}", report.error);
    assert_eq!(provider.blob_uploads.load(Ordering::SeqCst), 2, "level 2 and level 3, nothing else");
    assert!(!f.home.join("queue").join("Test Game").exists());
    for b in list_backups(&ctx, &g).0 {
        assert!(!b.pending);
        restore_backup(&ctx, &g, &b.id, t(10)).unwrap();
    }
}

#[test]
fn a_queued_backup_that_counts_on_stored_blobs_keeps_them_from_collection() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let mut g = game(&[&f.saves]);
    // A game key of its own: garbage collected for other tests' games must not count.
    g.backup_key = "Queued Counts Game".into();
    let key = g.backup_key.clone();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    // Built while online: it counts on the stored blobs and queues only its new one.
    write(&f.saves.join("slot1.sav"), b"level 2");
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(1), remote_view(&provider, &key)).unwrap() else { panic!() };
    assert_eq!(snapshot::list_blob_dir(&queue.blobs_dir(&key).unwrap()).unwrap().len(), 1);

    // Before it is sent, the only stored backup that needs settings.ini is deleted.
    delete_backup(&ctx, &g, &first.id).unwrap();
    assert_eq!(snapshot::list_blob_dir(&f.dest.join(&key).join(BLOBS_DIR)).unwrap().len(), 1, "level 1 went; settings.ini stays for the queued backup");

    let out = send_queued(&ctx, &key, queued).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    write(&f.saves.join("profile/settings.ini"), b"volume=0");
    restore_backup(&ctx, &g, &out.backup.unwrap().id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=5");
}

#[test]
fn a_listing_taken_before_garbage_was_collected_is_not_counted_on() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let mut g = game(&[&f.saves]);
    // A game key of its own: garbage collection counts per game.
    g.backup_key = "Stale Listing Game".into();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

    write(&f.saves.join("slot1.sav"), b"level 2");
    let stale = remote_view(&provider, &g.backup_key).unwrap();
    // Collected after the listing: the listed settings.ini blob is gone by the time the backup is built.
    delete_backup(&ctx, &g, &first.id).unwrap();
    assert!(snapshot::list_blob_dir(&f.dest.join(&g.backup_key).join(BLOBS_DIR)).unwrap().is_empty());

    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(1), Ok(stale)).unwrap() else { panic!() };
    assert_eq!(snapshot::list_blob_dir(&queue.blobs_dir(&g.backup_key).unwrap()).unwrap().len(), 2, "both files kept locally");
    let out = send_queued(&ctx, &g.backup_key, queued).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    write(&f.saves.join("profile/settings.ini"), b"volume=0");
    restore_backup(&ctx, &g, &out.backup.unwrap().id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=5");
}

#[test]
fn deleting_a_queued_backup_drops_the_blobs_only_it_needed() {
    let f = fixture();
    let nowhere = crate::provider::Unconfigured::new("Google Drive", "not connected");
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &nowhere, Some(&queue), 5);
    let g = game(&[&f.saves]);
    let a = create_backup(&ctx, &g, BackupKind::Auto, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let b = create_backup(&ctx, &g, BackupKind::Auto, t(1)).unwrap().backup.unwrap();
    let queued_blobs = || snapshot::list_blob_dir(&queue.blobs_dir("Test Game").unwrap()).unwrap();
    assert_eq!(queued_blobs().len(), 3);
    delete_backup(&ctx, &g, &b.id).unwrap();
    assert_eq!(queued_blobs().len(), 2);
    delete_backup(&ctx, &g, &a.id).unwrap();
    assert!(!f.home.join("queue").join("Test Game").exists(), "nothing left behind");
}

// ---- moving fewer bytes ------------------------------------------------------------

fn cached_ctx<'a>(f: &'a Fixture, provider: &'a dyn BackupProvider, queue: Option<&'a PendingQueue>, caches: &'a Caches, views: &'a ViewCache) -> BackupContext<'a> {
    BackupContext { provider, queue, known: &f.known, work_dir: &f.work, retention: 10, progress: None, caches: Some(caches), views: Some(views), machine: None, destination: None }
}

/// Files touched in the last few seconds are never remembered: wait until they are not.
fn let_files_settle() {
    std::thread::sleep(std::time::Duration::from_millis(3200));
}

#[test]
fn a_restore_fetches_only_what_differs_and_takes_the_rest_from_the_save_folder() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let before: Vec<(String, Vec<u8>)> = rels(&f.saves).into_iter().map(|r| (r.clone(), fs::read(f.saves.join(&r)).unwrap())).collect();

    write(&f.saves.join("slot1.sav"), b"level 99");
    write(&f.saves.join("extra.sav"), b"not in the backup");
    let out = restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    assert_eq!(out.files_written, before.len() as u64);
    assert_eq!(provider.blob_downloads.load(Ordering::SeqCst), 1, "only slot1.sav's blob is fetched");
    let after: Vec<(String, Vec<u8>)> = rels(&f.saves).into_iter().map(|r| (r.clone(), fs::read(f.saves.join(&r)).unwrap())).collect();
    assert_eq!(after, before, "a true rollback: the extra file is gone, every file as backed up");
    assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));

    // The files taken from the save folder are files of their own: writing one changes
    // nothing else, and the safety backup still restores what was replaced.
    write(&f.saves.join("slots/slot00.lsv"), b"overwritten");
    assert_eq!(fs::read(f.saves.join("slots/slot02.lsv")).unwrap(), before.iter().find(|(r, _)| r == "slots/slot02.lsv").unwrap().1);
    restore_backup(&ctx, &g, &out.safety_backup.unwrap().id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 99");
    assert_eq!(fs::read(f.saves.join("extra.sav")).unwrap(), b"not in the backup");
}

#[test]
fn identical_files_restored_from_one_local_file_do_not_share_their_data() {
    let f = fixture();
    write(&f.saves.join("a.sav"), b"same bytes");
    write(&f.saves.join("b.sav"), b"same bytes");
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // Only a.sav still has those bytes: both restored files come from it.
    write(&f.saves.join("b.sav"), b"different");
    restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    assert_eq!(provider.blob_downloads.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(f.saves.join("b.sav")).unwrap(), b"same bytes");
    // A game writing one of them in place must not change the other.
    std::io::Write::write_all(&mut fs::OpenOptions::new().write(true).open(f.saves.join("a.sav")).unwrap(), b"SAME").unwrap();
    assert_eq!(fs::read(f.saves.join("a.sav")).unwrap(), b"SAME bytes");
    assert_eq!(fs::read(f.saves.join("b.sav")).unwrap(), b"same bytes");
}

#[test]
fn a_save_that_changes_while_a_restore_is_prepared_stops_it_with_nothing_changed() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 99");

    // After the safety backup has read everything, something writes to an unchanged
    // save (which the restore means to keep as it is), and then to a changed one.
    for (victim, text) in [("slots/slot02.lsv", &b"written meanwhile"[..]), ("slot1.sav", &b"level 100"[..])] {
        let path = f.saves.join(victim);
        let text = text.to_vec();
        *provider.on_blob_download.lock().unwrap() = Some(Box::new(move || fs::write(&path, &text).unwrap()));
        let err = restore_backup(&ctx, &g, &first.id, t(1));
        assert!(matches!(&err, Err(e) if e.to_string().contains("changed while the restore was being prepared")), "{victim}: {err:?}");
        assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));
    }
    assert_eq!(fs::read(f.saves.join("slots/slot02.lsv")).unwrap(), b"written meanwhile", "nothing was replaced");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 100");
    *provider.on_blob_download.lock().unwrap() = None;
    restore_backup(&ctx, &g, &first.id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn backups_read_only_the_files_that_changed_and_never_miss_a_change() {
    let f = fixture();
    many_slots(&f);
    let provider = Flaky::new(&f.dest);
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Hash Cache Game".into();
    let_files_settle();
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    // Every file is remembered now (how many bytes that saves is measured in bytes_tests).
    let mut remembered = caches.hashes.load("Hash Cache Game");
    for e in archive::collect_files(&[(0, f.saves.clone())]).unwrap() {
        assert!(remembered.get(&FileStamp::of_path(&e.abs).unwrap()).is_some(), "{}", e.rel);
    }
    assert_eq!(create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().state, BackupState::Skipped);

    // Same size, last-write time put back: the change time still gives it away.
    let slot = f.saves.join("slots/slot03.lsv");
    let old_time = fs::metadata(&slot).unwrap().modified().unwrap();
    let mut bytes = fs::read(&slot).unwrap();
    bytes[0] ^= 1;
    fs::write(&slot, &bytes).unwrap();
    fs::File::options().write(true).open(&slot).unwrap().set_modified(old_time).unwrap();
    let out = create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert_eq!(provider.blob_uploads.load(Ordering::SeqCst), 12, "the first backup's 12 blobs, then slot3.sav's new one");
    write(&slot, b"x");
    restore_backup(&ctx, &g, &out.backup.unwrap().id, t(3)).unwrap();
    assert_eq!(fs::read(&slot).unwrap(), bytes);
}

#[test]
fn a_safety_backup_reads_every_byte_whatever_is_remembered() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Poisoned Cache Game".into();
    let_files_settle();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // A remembered hash that is wrong (it cannot happen by itself; here it is forced):
    // slot1.sav is "remembered" as holding settings.ini's bytes.
    let cache_file = f.home.join("cache").join("hashes").join("Poisoned Cache Game.json");
    let manifest = manifest_of_key(&f, "Poisoned Cache Game", &first);
    let sha = |p: &str| manifest.files.iter().find(|x| x.path == p).unwrap().sha256.clone();
    let text = fs::read_to_string(&cache_file).unwrap().replace(&sha("slot1.sav"), &sha("profile/settings.ini"));
    fs::write(&cache_file, text).unwrap();

    // The safety copy taken by this restore must hold slot1.sav's real bytes.
    let out = restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    assert_eq!(out.safety_state, BackupState::Skipped, "nothing changed, and the safety pass could tell");
    write(&f.saves.join("slot1.sav"), b"level 2");
    let out = restore_backup(&ctx, &g, &first.id, t(2)).unwrap();
    let safety = out.safety_backup.unwrap();
    assert_eq!(safety.kind, BackupKind::Safety);
    write(&f.saves.join("slot1.sav"), b"gone");
    restore_backup(&ctx, &g, &safety.id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
}

#[test]
fn a_pre_update_backup_reads_every_byte_whatever_is_remembered() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Pre Update Cache Game".into();
    let_files_settle();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // A wrong remembered hash (forced): slot1.sav "holds" settings.ini's bytes.
    let cache_file = f.home.join("cache").join("hashes").join("Pre Update Cache Game.json");
    let manifest = manifest_of_key(&f, "Pre Update Cache Game", &first);
    let sha = |p: &str| manifest.files.iter().find(|x| x.path == p).unwrap().sha256.clone();
    let text = fs::read_to_string(&cache_file).unwrap().replace(&sha("slot1.sav"), &sha("profile/settings.ini"));
    fs::write(&cache_file, text).unwrap();

    // Trusting the cache would see a changed slot1.sav and store a wrong backup; reading
    // every byte finds the saves exactly as the first backup holds them.
    let out = create_backup(&ctx, &g, BackupKind::PreUpdate, t(1)).unwrap();
    assert_eq!(out.state, BackupState::Skipped, "{}", out.message);
    assert_eq!(provider.list("Pre Update Cache Game").unwrap().len(), 1);
}

fn manifest_of_key(f: &Fixture, key: &str, b: &BackupSummary) -> SnapshotManifest {
    snapshot::read_snapshot(&f.dest.join(key).join(&b.file_name)).unwrap()
}

#[test]
fn stored_manifests_are_kept_on_this_pc_and_still_checked() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = BackupContext { retention: 2, ..cached_ctx(&f, &provider, None, &caches, &views) };
    let mut g = game(&[&f.saves]);
    g.backup_key = "Manifest Cache Game".into();
    for i in 0..4 {
        write(&f.saves.join("slot1.sav"), format!("level {i}").as_bytes());
        create_backup(&ctx, &g, BackupKind::Manual, t(i)).unwrap();
    }
    // Retention pruned twice, each time collecting garbage over every stored manifest:
    // all of them were already here.
    assert_eq!(provider.downloads.load(Ordering::SeqCst), 0);
    let list = provider.list("Manifest Cache Game").unwrap();
    assert_eq!(list.len(), 2);

    // A damaged copy is not used: the manifest is fetched again.
    let newest = list.iter().max_by_key(|b| b.meta.created_at.clone()).unwrap();
    let copy = f.home.join("cache").join("manifests").join("Manifest Cache Game").join(format!("{}--{}", newest.id, newest.file_name));
    assert!(copy.is_file());
    fs::write(&copy, b"{ not a manifest").unwrap();
    write(&f.saves.join("slot1.sav"), b"changed");
    restore_backup(&ctx, &g, &newest.id, t(10)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 3");
    assert_eq!(provider.downloads.load(Ordering::SeqCst), 1);
    assert!(snapshot::read_snapshot(&copy).is_ok(), "replaced by the fetched one");
}

#[test]
fn old_indented_manifests_still_read() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let path = f.dest.join("Test Game").join(&first.file_name);
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains('\n'), "written compact");
    let pretty = serde_json::to_string_pretty(&snapshot::read_snapshot(&path).unwrap()).unwrap();
    fs::write(&path, pretty).unwrap();
    assert_eq!(list_backups(&ctx, &g).0.len(), 1);
    write(&f.saves.join("slot1.sav"), b"changed");
    restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn the_listing_is_shown_again_until_it_is_old_and_kept_up_to_date_by_own_work() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Listing Cache Game".into();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // Served from what the backup listed and stored: no call to the destination.
    provider.offline.store(true, Ordering::SeqCst);
    let (list, err, storage) = backups_overview(&ctx, &g, false);
    assert!(err.is_none());
    assert_eq!(list.iter().map(|b| b.id.clone()).collect::<Vec<_>>(), vec![first.id.clone()]);
    assert_eq!(storage, Some(first.size_bytes));
    // Asked afresh, the destination is asked.
    assert!(backups_overview(&ctx, &g, true).1.is_some());
    provider.offline.store(false, Ordering::SeqCst);
    assert_eq!(backups_overview(&ctx, &g, true).0.len(), 1);
    // Deleting, backing up and restoring keep it right.
    write(&f.saves.join("slot1.sav"), b"level 2");
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    assert_eq!(backups_overview(&ctx, &g, false).0.len(), 2);
    delete_backup(&ctx, &g, &first.id).unwrap();
    provider.offline.store(true, Ordering::SeqCst);
    assert_eq!(backups_overview(&ctx, &g, false).0.iter().map(|b| b.id.clone()).collect::<Vec<_>>(), vec![second.id]);
    // Something changed elsewhere is seen once the listing is too old.
    views.forget("Listing Cache Game");
    assert!(backups_overview(&ctx, &g, false).1.is_some());
}

#[test]
fn a_restore_of_reused_files_cut_short_at_any_point_is_undone() {
    // From the first move on (before it, nothing has happened that needs undoing).
    for completed in 1..6 {
        let f = fixture();
        write(&f.saves.join("keep.sav"), b"unchanged");
        let provider = LocalFolderProvider::new(&f.dest).unwrap();
        let ctx = ctx(&f, &provider, None, 10);
        let g = game(&[&f.saves]);
        let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
        write(&f.saves.join("slot1.sav"), b"level 2");
        let state = || rels(&f.saves).into_iter().map(|r| (r.clone(), fs::read(f.saves.join(&r)).unwrap())).collect::<Vec<_>>();
        let before = state();

        // Staged as a restore would: unchanged files as links to the current ones.
        let mut files = manifest_of(&f, &first).blob_files(&f.dest.join("Test Game").join(BLOBS_DIR));
        for file in files.iter_mut().filter(|x| x.rel != "slot1.sav") {
            let path = f.saves.join(&file.rel);
            file.reuse = Some(Reuse { stamp: Some(FileStamp::of_path(&path).unwrap()), path, link: true });
        }
        let targets = BTreeMap::from([(0u32, f.saves.clone())]);
        archive::testing::leave_interrupted_blobs(&files, &targets, completed).unwrap();

        let recovered = archive::recover_interrupted(&f.saves);
        assert!(matches!(&recovered, Some(archive::Recovery::RolledBack { kept, .. }) if kept.is_empty()), "after {completed} moves: {recovered:?}");
        assert_eq!(state(), before, "after {completed} moves");
        assert!(no_staging_left(&f.saves));
    }
}

// ---- v0.2 batch E: pins, sessions, browsing, partial restore, export, new PC --------

fn machine(id: &str, name: &str) -> MachineTag {
    MachineTag { id: id.into(), name: name.into() }
}

#[test]
fn pinned_backups_survive_retention_and_keep_their_pin_on_the_way_up() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 2);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let pinned = set_backup_note(&ctx, &g, &first.id, true, "  Before the boss  ").unwrap();
    assert!(pinned.pinned);
    assert_eq!(pinned.label, "Before the boss");
    for i in 1..=4 {
        write(&f.saves.join("slot1.sav"), format!("level {}", i + 1).as_bytes());
        create_backup(&ctx, &g, BackupKind::Manual, t(i)).unwrap();
    }
    let (list, _) = list_backups(&ctx, &g);
    assert_eq!(list.len(), 3, "two kept by retention, plus the pinned one: {list:?}");
    let kept = list.iter().find(|b| b.id == first.id).expect("the pinned backup is never removed");
    assert!(kept.pinned && kept.label == "Before the boss");
    // Unpinned, it is an ordinary backup again (and goes at the next pruning).
    set_backup_note(&ctx, &g, &first.id, false, "").unwrap();
    write(&f.saves.join("slot1.sav"), b"level 9");
    create_backup(&ctx, &g, BackupKind::Manual, t(9)).unwrap();
    let (list, _) = list_backups(&ctx, &g);
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|b| b.id != first.id));
    assert!(set_backup_note(&ctx, &g, &list[0].id, true, &"x".repeat(41)).is_err(), "labels are short");
    assert!(set_backup_note(&ctx, &g, &list[0].id, true, "two\nlines").is_err());

    // A queued backup keeps its pin when it is uploaded.
    let nowhere = Flaky::new(&f.dest);
    nowhere.offline.store(true, Ordering::SeqCst);
    let queue = PendingQueue::new(f.home.join("queue"));
    let qctx = BackupContext { queue: Some(&queue), ..ctx_with(&f, &nowhere, 2) };
    write(&f.saves.join("slot1.sav"), b"level 10");
    let queued = create_backup(&qctx, &g, BackupKind::Manual, t(10)).unwrap().backup.unwrap();
    assert!(queued.pending);
    set_backup_note(&qctx, &g, &queued.id, true, "Queued").unwrap();
    nowhere.offline.store(false, Ordering::SeqCst);
    flush_queue(&nowhere, &queue, 2);
    let (list, _) = list_backups(&ctx, &g);
    let up = list.iter().find(|b| b.hash == queued.hash).unwrap();
    assert!(!up.pending && up.pinned && up.label == "Queued");
}

fn first_id(ctx: &BackupContext, g: &Game) -> String {
    list_backups(ctx, g).0.last().unwrap().id.clone()
}

fn ctx_with<'a>(f: &'a Fixture, provider: &'a dyn BackupProvider, retention: usize) -> BackupContext<'a> {
    ctx(f, provider, None, retention)
}

#[test]
fn session_backups_have_their_own_small_cap() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 2);
    let g = game(&[&f.saves]);
    let manual = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    for i in 1..=5 {
        write(&f.saves.join("slot1.sav"), format!("session {i}").as_bytes());
        let remote = remote_view(&provider, &g.backup_key);
        match prepare_backup(&ctx, &g, BackupKind::Session, t(i), remote).unwrap() {
            Prepared::Queued(q) => {
                send_queued(&ctx, &g.backup_key, q).unwrap();
            }
            Prepared::Skipped(o) => panic!("skipped: {}", o.message),
        }
    }
    let (list, _) = list_backups(&ctx, &g);
    let sessions = list.iter().filter(|b| b.kind == BackupKind::Session).count();
    assert_eq!(sessions, SESSION_BACKUPS_KEPT);
    assert!(list.iter().any(|b| b.id == manual.id), "session backups never push a manual backup out");
}

#[test]
fn a_session_backup_is_dropped_if_a_save_changes_while_it_is_read() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let queue = PendingQueue::new(f.home.join("queue"));
    let changed = std::sync::Arc::new(AtomicBool::new(false));
    let saves = f.saves.clone();
    let flag = changed.clone();
    // The progress callback runs while files are being read: change a save right then.
    let poke = move |p: Progress| {
        if p.stage == Stage::Zipping && p.done > 0 && !flag.swap(true, Ordering::SeqCst) {
            write(&saves.join("slot1.sav"), b"written mid-read, and longer than before");
        }
    };
    let poked = BackupContext { progress: Some(&poke), ..ctx(&f, &provider, Some(&queue), 5) };
    let g = game(&[&f.saves]);
    let out = prepare_backup(&poked, &g, BackupKind::Session, t(1), remote_view(&provider, &g.backup_key)).unwrap();
    assert!(changed.load(Ordering::SeqCst));
    match out {
        Prepared::Skipped(o) => assert!(o.message.contains("writing its saves"), "{}", o.message),
        Prepared::Queued(_) => panic!("a backup read while the saves changed must not be kept"),
    }
    assert!(queue.list(&g.backup_key).unwrap().is_empty());
    // Quiet again: it goes through.
    let quiet = ctx(&f, &provider, Some(&queue), 5);
    assert!(matches!(prepare_backup(&quiet, &g, BackupKind::Session, t(2), remote_view(&provider, &g.backup_key)).unwrap(), Prepared::Queued(_)));
}

#[test]
fn a_backup_can_be_browsed_and_single_files_restored_safely() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    write(&f.saves.join("profile\\keybinds.ini"), b"jump=space");
    let g = game(&[&f.saves]);
    let old = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // Play on: everything changes, and a new file appears.
    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&f.saves.join("profile\\settings.ini"), b"volume=9");
    write(&f.saves.join("profile\\keybinds.ini"), b"jump=w");
    write(&f.saves.join("slot2.sav"), b"new slot");

    let contents = backup_contents(&ctx, &g, &old.id).unwrap();
    let paths: Vec<&str> = contents.files.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["profile/keybinds.ini", "profile/settings.ini", "slot1.sav"]);
    assert_eq!(contents.sources[0].local.as_deref(), Some(f.saves.to_string_lossy().as_ref()));

    // One file, then (case aside) one folder.
    let out = restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "SLOT1.sav".into() }], t(1)).unwrap();
    assert_eq!(out.files_written, 1);
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(f.saves.join("profile\\settings.ini")).unwrap(), b"volume=9", "files not chosen stay as they are");
    assert_eq!(fs::read(f.saves.join("slot2.sav")).unwrap(), b"new slot", "files not in the backup stay");
    assert!(out.safety_backup.is_some(), "a safety backup is taken first");
    restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "profile".into() }], t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("profile\\settings.ini")).unwrap(), b"volume=5");
    assert_eq!(fs::read(f.saves.join("profile\\keybinds.ini")).unwrap(), b"jump=space");
    assert_eq!(fs::read(f.saves.join("slot2.sav")).unwrap(), b"new slot");
    assert!(no_staging_left(&f.saves));

    // Nothing that matches, or a path trying to leave the folder: refused, nothing touched.
    assert!(restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "nope.sav".into() }], t(3)).is_err());
    assert!(restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "../x".into() }], t(3)).is_err());
    assert!(restore_files(&ctx, &g, &old.id, &[], t(3)).is_err());
    assert_eq!(fs::read(f.saves.join("slot2.sav")).unwrap(), b"new slot");
}

#[test]
fn a_partial_restore_is_all_or_nothing_when_a_blob_is_damaged() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let old = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&f.saves.join("profile\\settings.ini"), b"volume=9");
    // Damage the stored copy of slot1.sav.
    let m = manifest_of(&f, &old);
    let hash = &m.files.iter().find(|x| x.path == "slot1.sav").unwrap().sha256;
    fs::write(f.dest.join("Test Game").join(BLOBS_DIR).join(hash), b"not zlib at all").unwrap();
    let picks = [RestorePick { source: 0, path: "slot1.sav".into() }, RestorePick { source: 0, path: "profile/settings.ini".into() }];
    assert!(restore_files(&ctx, &g, &old.id, &picks, t(1)).is_err());
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7");
    assert_eq!(fs::read(f.saves.join("profile\\settings.ini")).unwrap(), b"volume=9", "nothing of the selection was applied");
    assert!(no_staging_left(&f.saves));
}

#[test]
fn old_zip_backups_restore_only_whole_and_cannot_be_browsed() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let zip = legacy_zip_backup(&f, &provider, &g, t(0));
    assert!(backup_contents(&ctx, &g, &zip.id).unwrap_err().to_string().contains("older backups"));
    assert!(restore_files(&ctx, &g, &zip.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], t(1)).is_err());
}

fn export_dir(f: &Fixture) -> PathBuf {
    let d = f.home.join("Exports");
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_backup_exports_as_a_folder_or_a_zip_of_plain_files() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let snap = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let zip = legacy_zip_backup(&f, &provider, &g, t(1));
    let into = export_dir(&f);

    let out = export_backup(&ctx, &g, &snap.id, &into, ExportFormat::Folder).unwrap();
    let made = PathBuf::from(&out.path);
    assert_eq!(made.parent().unwrap(), into);
    assert_eq!(out.files, 2);
    assert_eq!(fs::read(made.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(made.join("profile\\settings.ini")).unwrap(), b"volume=5");
    // Again: a new name, never over the first.
    let again = export_backup(&ctx, &g, &snap.id, &into, ExportFormat::Folder).unwrap();
    assert_ne!(again.path, out.path);

    let z = export_backup(&ctx, &g, &zip.id, &into, ExportFormat::Zip).unwrap();
    assert!(z.path.ends_with(".zip"));
    let mut archive = zip::ZipArchive::new(fs::File::open(&z.path).unwrap()).unwrap();
    let mut names: Vec<String> = (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["profile/settings.ini", "slot1.sav"]);
    // Nothing but the exports is left in the chosen folder.
    let left: Vec<String> = fs::read_dir(&into).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(left.iter().all(|n| !n.starts_with('.')));
    // Never into the save folders themselves.
    assert!(export_backup(&ctx, &g, &snap.id, &f.saves, ExportFormat::Folder).is_err());
}

#[test]
fn an_export_with_a_damaged_blob_leaves_nothing_behind() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let snap = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let m = manifest_of(&f, &snap);
    let blob = f.dest.join("Test Game").join(BLOBS_DIR).join(&m.files[0].sha256);
    let mut bytes = fs::read(&blob).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&blob, bytes).unwrap();
    let into = export_dir(&f);
    assert!(export_backup(&ctx, &g, &snap.id, &into, ExportFormat::Folder).is_err());
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0, "no partial export is left");
}

#[test]
fn consecutive_backups_say_what_changed() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let caches = Caches::new(&f.home.join("cache"));
    let views = ViewCache::new();
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let g = game(&[&f.saves]);
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    write(&f.saves.join("slot2.sav"), b"another");
    write(&f.saves.join("slot3.sav"), b"and another");
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    fs::remove_file(f.saves.join("slot3.sav")).unwrap();
    let third = create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap().backup.unwrap();
    let changes = backup_changes(&ctx, &g, 0);
    let files: Vec<(String, Option<FileChanges>)> = changes.iter().map(|c| (c.id.clone(), c.files)).collect();
    assert_eq!(files, [
        (third.id.clone(), Some(FileChanges { added: 0, changed: 0, removed: 1 })),
        (second.id.clone(), Some(FileChanges { added: 2, changed: 1, removed: 0 })),
        (first_id(&ctx, &g), None),
    ]);
    // Without the lists on this PC, only as many are fetched as allowed.
    let fresh = Caches::new(&f.home.join("cache2"));
    let cold = cached_ctx(&f, &provider, None, &fresh, &views);
    let some = backup_changes(&cold, &g, 2);
    assert_eq!(some.iter().filter(|c| c.files.is_some()).count(), 1, "two lists fetched: one pair");
    assert_eq!(backup_changes(&cold, &g, 1).len(), 3, "the rest is fetched now; those two are kept");
}

#[test]
fn a_new_pc_finds_the_games_it_can_set_up_again() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let pc_a = machine("aaaa-1111", "Desk PC");
    let ctx_a = BackupContext { machine: Some(&pc_a), ..ctx(&f, &provider, None, 10) };
    let g = game(&[&f.saves]);
    create_backup(&ctx_a, &g, BackupKind::Manual, t(0)).unwrap();
    let mut other = game(&[&f.home.join("Documents\\My Games\\Other")]);
    other.backup_key = "Other Game".into();
    other.name = "Other Game".into();
    write(&f.home.join("Documents\\My Games\\Other\\o.sav"), b"o");
    create_backup(&ctx_a, &other, BackupKind::Manual, t(1)).unwrap();

    // Another PC, another user name: the folders map onto its own profile.
    let tmp = tempfile::tempdir().unwrap();
    let home_b = tmp.path().join("Bob");
    let known_b = dirs_for(&home_b);
    let ctx_b = BackupContext { known: &known_b, ..ctx(&f, &provider, None, 10) };
    let found = restorable_games(&ctx_b, &["other game".into()], 50).unwrap();
    assert_eq!(found.len(), 1, "games already in the library are left out");
    let r = &found[0];
    assert_eq!((r.backup_key.as_str(), r.name.as_str(), r.backup_count), ("Test Game", "Test Game", 1));
    assert_eq!(r.latest.machine.as_ref().map(|m| m.name.as_str()), Some("Desk PC"));
    assert_eq!(r.folders[0].stored, "%APPDATA%\\Studio\\Test Game");
    let here = home_b.join("AppData\\Roaming\\Studio\\Test Game");
    assert_eq!(r.folders[0].path.as_deref(), Some(here.to_string_lossy().as_ref()));

    // Set up with that folder (which does not exist yet): the normal restore fills it.
    let g_b = game(&[&here]);
    let out = restore_backup(&ctx_b, &g_b, &r.latest.id, t(5)).unwrap();
    assert_eq!(out.files_written, 2);
    assert_eq!(fs::read(here.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn a_newer_backup_from_another_pc_is_noticed_and_nothing_else_is() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let caches = Caches::new(&f.home.join("cache"));
    let views = ViewCache::new();
    let pc_a = machine("aaaa-1111", "Desk PC");
    let ctx_here = BackupContext { machine: Some(&pc_a), ..cached_ctx(&f, &provider, None, &caches, &views) };
    let g = game(&[&f.saves]);
    let listed = || provider.list(&g.backup_key).unwrap();
    // Made here: nothing to say.
    create_backup(&ctx_here, &g, BackupKind::Manual, Utc::now() + Duration::minutes(5)).unwrap();
    assert!(newer_from_elsewhere(&ctx_here, &g, "aaaa-1111", &listed()).unwrap().is_none());

    // The other PC made one (dated after the files here last changed) with other saves.
    let tmp = tempfile::tempdir().unwrap();
    let known_b = dirs_for(&tmp.path().join("Bob"));
    let saves_b = tmp.path().join("Bob").join("AppData").join("Roaming").join("Studio").join("Test Game");
    write(&saves_b.join("slot1.sav"), b"level 30 on the laptop");
    let pc_b = machine("bbbb-2222", "Laptop");
    let ctx_b = BackupContext { machine: Some(&pc_b), known: &known_b, ..ctx(&f, &provider, None, 10) };
    let g_b = Game { save_folders: vec![saves_b.to_string_lossy().into_owned()], ..g.clone() };
    let theirs = create_backup(&ctx_b, &g_b, BackupKind::Auto, Utc::now() + Duration::minutes(10)).unwrap().backup.unwrap();
    let found = newer_from_elsewhere(&ctx_here, &g, "aaaa-1111", &listed()).unwrap().expect("noticed");
    assert_eq!(found.id, theirs.id);
    assert_eq!(found.machine.unwrap().name, "Laptop");

    // Restored here: the same saves, nothing more to say.
    restore_backup(&ctx_here, &g, &theirs.id, Utc::now() + Duration::minutes(11)).unwrap();
    let after = listed();
    assert!(newer_from_elsewhere(&ctx_here, &g, "aaaa-1111", &after).unwrap().is_none());

    // Saves here written after it was made: not newer.
    let tmp2 = tempfile::tempdir().unwrap();
    let f2 = tmp2.path().join("s");
    write(&f2.join("a.sav"), b"x");
    let g2 = Game { save_folders: vec![f2.to_string_lossy().into_owned()], backup_key: "G2".into(), ..g.clone() };
    let old = create_backup(&ctx_b, &g2, BackupKind::Manual, t(0)).unwrap();
    assert!(old.backup.is_some());
    assert!(newer_from_elsewhere(&ctx_here, &g2, "aaaa-1111", &provider.list("G2").unwrap()).unwrap().is_none(), "dated 2026-03-01, files here are newer");
}

#[test]
fn manifests_say_which_pc_made_them_and_older_ones_still_read() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let pc = machine("aaaa-1111", "Desk\u{0007} PC");
    let ctx = BackupContext { machine: Some(&pc), ..ctx(&f, &provider, None, 10) };
    let g = game(&[&f.saves]);
    let b = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let m = manifest_of(&f, &b);
    assert_eq!(m.machine, Some(machine("aaaa-1111", "Desk PC")), "control characters are dropped when read");
    let mut old = m.clone();
    old.machine = None;
    let text = old.to_json().unwrap();
    assert!(!text.contains("\"pc\""));
    assert!(snapshot::parse_snapshot(&text).is_ok());
    let mut bad = m.clone();
    bad.machine = Some(machine("../../x", "y"));
    assert_eq!(snapshot::parse_snapshot(&bad.to_json().unwrap()).unwrap().machine, None);
}

// ---- data safety ---------------------------------------------------------------------

/// Make every blob at the destination look as if it arrived two days ago.
fn age_dest_blobs(f: &Fixture, key: &str) {
    use std::os::windows::fs::FileTimesExt;
    let past = SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 60 * 60);
    for (hash, _) in snapshot::list_blob_dir(&f.dest.join(key).join(BLOBS_DIR)).unwrap() {
        let file = fs::OpenOptions::new().write(true).open(f.dest.join(key).join(BLOBS_DIR).join(hash)).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(past).set_created(past)).unwrap();
    }
}

fn blob_of(f: &Fixture, b: &BackupSummary, path: &str) -> String {
    manifest_of(f, b).files.iter().find(|x| x.path == path).unwrap().sha256.clone()
}

#[test]
fn cleanup_deletes_nothing_while_a_backup_cannot_be_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    let before = dest_blobs(&f);
    assert_eq!(before.len(), 3);

    // A virus scanner (or a sync client fetching it) holds the newer backup's list of files.
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(f.dest.join("Test Game").join(&second.file_name)).unwrap();
    delete_backup(&ctx, &g, &first.id).unwrap();
    assert_eq!(dest_blobs(&f), before, "nothing is deleted while a backup's list of files cannot be read");
    assert!(collect_garbage(&provider, None, "Test Game").is_err());
    drop(held);

    // Readable again: the clean-up goes ahead, and the newer backup is whole.
    assert_eq!(collect_garbage(&provider, None, "Test Game").unwrap(), 1);
    write(&f.saves.join("slot1.sav"), b"something else");
    restore_backup(&ctx, &g, &second.id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
}

#[test]
fn cleanup_keeps_what_conflict_copies_need_and_waits_for_unreadable_copies() {
    use std::os::windows::fs::FileTimesExt;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    let level2 = blob_of(&f, &second, "slot1.sav");
    let folder = f.dest.join("Test Game");

    // A sync client kept both sides of a conflict: a copy of the second backup under
    // a name of its own. Deleting the backup must not take the copy's content with it.
    let stem = second.file_name.trim_end_matches(SNAPSHOT_SUFFIX);
    fs::copy(folder.join(&second.file_name), folder.join(format!("{stem} (conflicted copy 2026-03-01){SNAPSHOT_SUFFIX}"))).unwrap();
    delete_backup(&ctx, &g, &second.id).unwrap();
    assert!(dest_blobs(&f).contains_key(&level2), "the conflict copy still needs it");

    // A copy cut short (unreadable) stops the clean-up, until it is a day old and plainly dead.
    let partial = folder.join(format!(".{stem}{SNAPSHOT_SUFFIX}.ab12.partial"));
    fs::write(&partial, b"{\"formatVer").unwrap();
    assert!(collect_garbage(&provider, None, "Test Game").is_err());
    let past = SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 60 * 60);
    fs::OpenOptions::new().write(true).open(&partial).unwrap().set_times(fs::FileTimes::new().set_modified(past).set_created(past)).unwrap();
    assert!(collect_garbage(&provider, None, "Test Game").is_ok());
    assert!(dest_blobs(&f).contains_key(&level2));
}

#[test]
fn blobs_stored_within_the_last_day_are_never_collected() {
    let f = fixture();
    set_blob_grace_for_this_thread(BLOB_GRACE);
    let provider = Flaky::new(&f.dest);
    let ctx = ctx(&f, &provider, None, 5);
    let g = game(&[&f.saves]);
    // As if another PC had sent its blobs and not yet its list of files.
    provider.manifests_fail.store(true, Ordering::SeqCst);
    assert!(create_backup(&ctx, &g, BackupKind::Manual, t(0)).is_err());
    assert_eq!(dest_blobs(&f).len(), 2);
    assert_eq!(collect_garbage(&provider, None, "Test Game").unwrap(), 0, "too new to tell whether a backup on its way needs them");
    assert_eq!(dest_blobs(&f).len(), 2);
    age_dest_blobs(&f, "Test Game");
    assert_eq!(collect_garbage(&provider, None, "Test Game").unwrap(), 2, "a day on, unneeded blobs go");
    set_blob_grace_for_this_thread(std::time::Duration::ZERO);
}

/// A destination whose listings do not show the backups stored a moment ago (as Drive's
/// listings can lag behind an upload).
struct Lagging {
    inner: LocalFolderProvider,
    hidden: std::sync::Mutex<Vec<String>>,
}

impl Lagging {
    fn shown(&self, list: Vec<StoredBackup>) -> Vec<StoredBackup> {
        let hidden = self.hidden.lock().unwrap();
        list.into_iter().filter(|b| !hidden.contains(&b.file_name)).collect()
    }
}

impl BackupProvider for Lagging {
    fn label(&self) -> &'static str {
        "Google Drive"
    }
    fn list(&self, k: &str) -> Result<Vec<StoredBackup>> {
        Ok(self.shown(self.inner.list(k)?))
    }
    fn list_for_cleanup(&self, k: &str) -> Result<(Vec<StoredBackup>, BTreeSet<String>)> {
        let (list, extra) = self.inner.list_for_cleanup(k)?;
        Ok((self.shown(list), extra))
    }
    fn upload(&self, k: &str, n: &str, z: &Path, m: &BackupMeta) -> Result<StoredBackup> {
        let stored = self.inner.upload(k, n, z, m)?;
        self.hidden.lock().unwrap().push(n.to_string());
        Ok(stored)
    }
    fn download(&self, k: &str, id: &str, d: &Path) -> Result<()> {
        self.inner.download(k, id, d)
    }
    fn remove(&self, k: &str, id: &str) -> Result<()> {
        self.inner.remove(k, id)
    }
    fn list_blobs(&self, k: &str) -> Result<Vec<StoredBlob>> {
        self.inner.list_blobs(k)
    }
    fn upload_blob(&self, k: &str, hash: &str, path: &Path) -> Result<StoredBlob> {
        self.inner.upload_blob(k, hash, path)
    }
    fn download_blob(&self, k: &str, b: &StoredBlob, d: &Path) -> Result<()> {
        self.inner.download_blob(k, b, d)
    }
    fn remove_blob(&self, k: &str, b: &StoredBlob) -> Result<()> {
        self.inner.remove_blob(k, b)
    }
}

#[test]
fn cleanup_after_a_backup_counts_that_backup_even_if_the_listing_does_not_show_it_yet() {
    let f = fixture();
    let provider = Lagging { inner: LocalFolderProvider::new(&f.dest).unwrap(), hidden: Default::default() };
    let ctx = ctx(&f, &provider, None, 1);
    let g = game(&[&f.saves]);
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    provider.hidden.lock().unwrap().clear();
    write(&f.saves.join("slot1.sav"), b"level 2");
    // Retention 1: storing this one prunes the first, and cleans up after it.
    let second = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    provider.hidden.lock().unwrap().clear();
    let list = provider.list("Test Game").unwrap();
    assert_eq!(list.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), [second.id.as_str()]);
    for h in manifest_of(&f, &second).blob_hashes() {
        assert!(dest_blobs(&f).contains_key(&h), "a blob of the backup just stored was deleted");
    }
    write(&f.saves.join("slot1.sav"), b"x");
    restore_backup(&ctx, &g, &second.id, t(2)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
}

#[test]
fn a_blob_removed_elsewhere_after_the_listing_is_caught_before_the_manifest_goes_up() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Vanished Blob Game".into();
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx };
    let key = g.backup_key.clone();
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let settings = manifest_of_key(&f, &key, &first).files.iter().find(|x| x.path == "profile/settings.ini").unwrap().sha256.clone();

    // Built from a listing that shows settings.ini's blob: the backup counts on it...
    write(&f.saves.join("slot1.sav"), b"level 2");
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(1), remote_view(&provider, &key)).unwrap() else { panic!() };
    // ...and before it is sent, another PC's clean-up removes that blob.
    fs::remove_file(f.dest.join(&key).join(BLOBS_DIR).join(&settings)).unwrap();
    let err = send_queued(&ctx, &key, queued);
    assert!(matches!(&err, Err(Error::MissingBlobs(_))), "{err:?}");
    assert_eq!(provider.list(&key).unwrap().len(), 1, "no list of files was stored that names a missing blob");
    assert_eq!(queue.count(), 1, "the backup is kept on this PC");

    // The upload round says which game needs putting right; the file is unchanged here,
    // so its content is found again and the backup goes up as it was made.
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!(report.stale_keys, std::slice::from_ref(&key));
    let repair = repair_queued(&ctx, &g, t(2)).unwrap();
    assert_eq!((repair.recovered, repair.incomplete.len(), repair.held), (1, 0, None));
    let report = flush_queue(&provider, &queue, 5);
    assert_eq!((report.uploaded, report.remaining), (1, 0), "{:?}", report.error);
    let newest = &list_backups(&ctx, &g).0[0];
    write(&f.saves.join("profile/settings.ini"), b"volume=0");
    restore_backup(&ctx, &g, &newest.id, t(3)).unwrap();
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=5");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
}

/// A queued backup (pinned and labelled) that counts on a blob another PC's clean-up
/// removed, whose content is not in the save files any more either. Returns the fixture,
/// the destination, the queue, the game, and the queued backup's file name.
fn stale_queued_backup(key: &str) -> (Fixture, Flaky, PendingQueue, Game, String) {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let mut g = game(&[&f.saves]);
    g.backup_key = key.into();
    let name = {
        let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
        let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
        let settings = manifest_of_key(&f, key, &first).files.iter().find(|x| x.path == "profile/settings.ini").unwrap().sha256.clone();
        write(&f.saves.join("slot1.sav"), b"level 2");
        let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(1), remote_view(&provider, key)).unwrap() else { panic!() };
        let name = queued.pending.file_name.clone();
        queue.set_note(key, &name, &BackupNote { pinned: true, label: "Keep".into() }).unwrap();
        fs::remove_file(f.dest.join(key).join(BLOBS_DIR).join(&settings)).unwrap();
        assert!(send_queued(&ctx, key, queued).is_err());
        name
    };
    // The settings changed since, so the old content is nowhere any more.
    write(&f.saves.join("profile/settings.ini"), b"volume=7");
    (f, provider, queue, g, name)
}

#[test]
fn a_queued_backup_whose_content_is_gone_everywhere_is_kept_incomplete_and_replaced() {
    let key = "Gone Blob Game";
    let (f, provider, queue, g, pending_name) = stale_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    for _ in 0..2 {
        let report = flush_queue(&provider, &queue, 5);
        assert_eq!((report.uploaded, report.stale_keys.len()), (0, 1), "as it is, it can never go up");
    }
    let repair = repair_queued(&ctx, &g, t(2)).unwrap();
    assert_eq!((repair.recovered, repair.incomplete.len(), repair.held), (0, 1, None));
    let Replacement::Queued(rebuilt) = repair.replacement else { panic!("the current saves are queued in its place: {:?}", repair.replacement) };
    // The broken one is never deleted: it stays, pinned and labelled, marked incomplete.
    let kept = queue.list(key).unwrap().into_iter().find(|b| b.file_name == pending_name).expect("the broken backup is kept");
    assert!(kept.meta.incomplete && kept.meta.pinned && kept.meta.label == "Keep");
    assert_eq!(queue.count(), 1, "only the replacement is waiting to go up");

    let report = flush_queue(&provider, &queue, 5);
    assert_eq!((report.uploaded, report.remaining, report.stale_keys.len()), (1, 0, 0), "{:?}", report.error);
    for _ in 0..2 {
        assert_eq!(flush_queue(&provider, &queue, 5).uploaded, 0, "the incomplete one is never sent");
    }
    let (listed, _) = list_backups(&ctx, &g);
    let up = listed.iter().find(|b| b.hash == rebuilt.meta.hash && !b.pending).unwrap();
    assert!(!up.pinned && up.label.is_empty(), "the replacement holds other saves: it does not take the old pin or label");
    let broken = listed.iter().find(|b| b.file_name == pending_name).unwrap();
    assert!(broken.pending && broken.incomplete && broken.pinned);

    // What it does have can still be browsed, restored and exported.
    let contents = backup_contents(&ctx, &g, &broken.id).unwrap();
    assert_eq!(contents.files.len(), 2);
    let whole = restore_backup(&ctx, &g, &broken.id, t(3));
    assert!(matches!(&whole, Err(Error::Archive(m)) if m.contains("Nothing was changed")), "{whole:?}");
    write(&f.saves.join("slot1.sav"), b"x");
    restore_files(&ctx, &g, &broken.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], t(4)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=7");
    let out = f.home.join("exports");
    fs::create_dir_all(&out).unwrap();
    let exported = export_backup(&ctx, &g, &broken.id, &out, ExportFormat::Folder).unwrap();
    assert_eq!((exported.files, exported.skipped), (1, 1), "the missing file is counted as skipped");
    assert_eq!(fs::read(Path::new(&exported.path).join("slot1.sav")).unwrap(), b"level 2");

    // The replacement restores whole.
    write(&f.saves.join("slot1.sav"), b"y");
    restore_backup(&ctx, &g, &up.id, t(5)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=7");
}

#[test]
fn a_broken_queued_backup_is_kept_even_when_the_current_saves_are_already_stored() {
    let key = "Already Stored Game";
    let (f, provider, queue, g, pending_name) = stale_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    // The saves as they are now went up meanwhile.
    let now = create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap();
    assert_eq!(now.state, BackupState::Ok, "{}", now.message);
    let repair = repair_queued(&ctx, &g, t(3)).unwrap();
    assert_eq!(repair.replacement, Replacement::AlreadyStored);
    assert_eq!(repair.incomplete.iter().map(|b| b.file_name.as_str()).collect::<Vec<_>>(), [pending_name.as_str()]);
    assert!(queue.list(key).unwrap().iter().any(|b| b.file_name == pending_name && b.meta.incomplete), "kept, not deleted");
    assert_eq!(queue.count(), 0);
}

#[test]
fn repair_touches_nothing_without_save_folders_mid_restore_or_for_another_destination() {
    let key = "Held Repair Game";
    let (f, provider, queue, g, pending_name) = stale_queued_backup(key);
    let untouched = |queue: &PendingQueue| {
        let list = queue.list(key).unwrap();
        list.len() == 1 && list[0].file_name == pending_name && !list[0].meta.incomplete
    };
    // The destination was changed since the backup was queued (or it is not known which).
    for here in [Some("folder:elsewhere"), None] {
        let other = BackupContext { destination: here, ..ctx(&f, &provider, Some(&queue), 5) };
        let repair = repair_queued(&other, &g, t(2)).unwrap();
        assert_eq!(repair.held, Some(RepairHeld::OtherDestination));
        assert!(untouched(&queue));
    }
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    // No save folders.
    let mut none = g.clone();
    none.save_folders.clear();
    assert_eq!(repair_queued(&ctx, &none, t(2)).unwrap().held, Some(RepairHeld::NoSaveFolders));
    assert!(untouched(&queue));
    // An interrupted restore is not settled.
    let stage = fs::canonicalize(f.saves.parent().unwrap()).unwrap().join(format!("{}abcdef123456", archive::STAGING_PREFIX));
    fs::create_dir_all(stage.join("old")).unwrap();
    let journal = serde_json::json!({ "version": 2, "done": false, "folders": [{
        "root": fs::canonicalize(&f.saves).unwrap().to_string_lossy(), "stage": stage.to_string_lossy(), "originals": [], "incoming": [] }] });
    fs::write(stage.join("journal.json"), journal.to_string()).unwrap();
    assert_eq!(repair_queued(&ctx, &g, t(2)).unwrap().held, Some(RepairHeld::UnfinishedRestore));
    assert!(untouched(&queue));
    assert_eq!(archive::abandon_interrupted(&f.saves).len(), 1);
    // Settled, at the destination it was made for: put right.
    let repair = repair_queued(&ctx, &g, t(3)).unwrap();
    assert_eq!((repair.held, repair.incomplete.len()), (None, 1));
}

#[test]
fn restoring_a_queued_backup_never_prunes_it_from_the_queue() {
    let f = fixture();
    let nowhere = crate::provider::Unconfigured::new("Google Drive", "not connected");
    let queue = PendingQueue::new(f.home.join("queue"));
    let roomy = ctx(&f, &nowhere, Some(&queue), 3);
    let g = game(&[&f.saves]);
    let oldest = create_backup(&roomy, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    for i in 1..=2 {
        write(&f.saves.join("slot1.sav"), format!("level {}", i + 1).as_bytes());
        create_backup(&roomy, &g, BackupKind::Manual, t(i)).unwrap();
    }
    // Retention was lowered meanwhile; the restore's safety backup is the next thing queued.
    let tight = ctx(&f, &nowhere, Some(&queue), 1);
    write(&f.saves.join("slot1.sav"), b"level 9");
    restore_backup(&tight, &g, &oldest.id, t(5)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    let names: Vec<String> = queue.list(&g.backup_key).unwrap().into_iter().map(|b| b.id).collect();
    assert!(names.contains(&oldest.id), "the backup just restored is still there: {names:?}");
    // And it still restores.
    write(&f.saves.join("slot1.sav"), b"level 10");
    restore_backup(&tight, &g, &oldest.id, t(6)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn retention_never_removes_the_newest_backup_of_another_pc() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let (pc_a, pc_b) = (machine("aaaa-1111", "Desk PC"), machine("bbbb-2222", "Laptop"));
    let ctx_a = BackupContext { machine: Some(&pc_a), ..ctx(&f, &provider, None, 2) };
    let ctx_b = BackupContext { machine: Some(&pc_b), ..ctx(&f, &provider, None, 2) };
    let g = game(&[&f.saves]);
    let from_a = create_backup(&ctx_a, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let mut from_b = Vec::new();
    for i in 1..=4 {
        write(&f.saves.join("slot1.sav"), format!("laptop {i}").as_bytes());
        from_b.push(create_backup(&ctx_b, &g, BackupKind::Manual, t(i)).unwrap().backup.unwrap());
    }
    let ids: Vec<String> = provider.list("Test Game").unwrap().into_iter().map(|b| b.id).collect();
    assert!(ids.contains(&from_a.id), "the desk PC's only backup stays: {ids:?}");
    assert!(ids.contains(&from_b[3].id));
    assert_eq!(ids.len(), 2, "retention still holds");
}

#[test]
fn a_partial_restore_leaves_the_other_save_folders_alone() {
    let f = fixture();
    let other = f.home.join("Documents\\My Games\\Test Game");
    write(&other.join("config.ini"), b"fov=90");
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves, &other]);
    let old = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&other.join("config.ini"), b"fov=100");
    let untouched = FileStamp::of_path(&other.join("config.ini")).unwrap();

    let out = restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], t(1)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(other.join("config.ini")).unwrap(), b"fov=100");
    assert_eq!(out.restored_folders, [f.saves.to_string_lossy().into_owned()]);
    assert_eq!(FileStamp::of_path(&other.join("config.ini")).unwrap(), untouched, "the other folder was neither staged nor swapped");
    assert!(no_staging_left(&other));
}

#[test]
fn two_names_of_one_file_are_never_both_linked_into_a_restore() {
    let f = fixture();
    write(&f.saves.join("a.sav"), b"same bytes");
    write(&f.saves.join("b.sav"), b"same bytes");
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // Now the two are two names of one file.
    fs::remove_file(f.saves.join("b.sav")).unwrap();
    fs::hard_link(f.saves.join("a.sav"), f.saves.join("b.sav")).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 3");
    restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    let (a, b) = (FileStamp::of_path(&f.saves.join("a.sav")).unwrap(), FileStamp::of_path(&f.saves.join("b.sav")).unwrap());
    assert_ne!(a.file_id(), b.file_id(), "restored files never share their data");
    write(&f.saves.join("a.sav"), b"changed");
    assert_eq!(fs::read(f.saves.join("b.sav")).unwrap(), b"same bytes");
}

#[test]
fn without_change_times_partial_restores_and_session_backups_still_work() {
    // As on a FAT or exFAT drive, where Windows keeps no change time.
    crate::hashcache::testing::set_no_change_time(true);
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 10);
    let g = game(&[&f.saves]);
    let old = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&f.saves.join("profile\\settings.ini"), b"volume=9");
    restore_files(&ctx, &g, &old.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], t(1)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(f.saves.join("profile\\settings.ini")).unwrap(), b"volume=9", "copied over as it was, every byte checked");

    // A backup during play of saves left alone goes ahead.
    write(&f.saves.join("slot1.sav"), b"level 8");
    std::thread::sleep(std::time::Duration::from_millis(50));
    let prepared = prepare_backup(&ctx, &g, BackupKind::Session, t(2), remote_view(&provider, &g.backup_key)).unwrap();
    assert!(matches!(prepared, Prepared::Queued(_)), "{:?}", match prepared { Prepared::Skipped(o) => o.message, _ => String::new() });
    crate::hashcache::testing::set_no_change_time(false);
}

#[test]
fn an_export_never_lands_in_a_save_folder_however_the_path_leads_there() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let b = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    // A junction elsewhere that leads into the save folder.
    let link = f.home.join("Desktop").join("shortcut to saves");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&f.saves).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let before = rels(&f.saves);
    let err = export_backup(&ctx, &g, &b.id, &link, ExportFormat::Folder).unwrap_err();
    assert!(err.to_string().contains("outside the games' save folders"), "{err}");
    assert_eq!(rels(&f.saves), before, "nothing was written into the save folder");
    assert!(check_export_outside(&f.saves.join("sub"), &[f.saves.to_string_lossy().into_owned()]).is_err());
    assert!(check_export_outside(&f.home.join("Desktop"), &[f.saves.to_string_lossy().into_owned()]).is_ok());
}

#[test]
fn a_queued_backup_exports_with_the_content_it_counts_on_at_the_destination() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 5);
    let mut g = game(&[&f.saves]);
    g.backup_key = "Queued Export Game".into();
    create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap();
    // Queued while online: only its new file is kept here; settings.ini is counted on at the destination.
    write(&f.saves.join("slot1.sav"), b"level 2");
    provider.manifests_fail.store(true, Ordering::SeqCst);
    let queued = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    provider.manifests_fail.store(false, Ordering::SeqCst);
    assert!(queued.pending);
    let into = f.home.join("exports");
    fs::create_dir_all(&into).unwrap();
    let out = export_backup(&ctx, &g, &queued.id, &into, ExportFormat::Folder).unwrap();
    assert_eq!(fs::read(Path::new(&out.path).join("slot1.sav")).unwrap(), b"level 2");
    assert_eq!(fs::read(Path::new(&out.path).join("profile").join("settings.ini")).unwrap(), b"volume=5");
}

#[test]
fn zip_backups_stay_listed_after_a_cleanup_and_never_stop_one() {
    use std::os::windows::fs::FileTimesExt;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let g = game(&[&f.saves]);
    let zip = legacy_zip_backup(&f, &provider, &g, t(0));
    provider.set_note("Test Game", &zip.id, &BackupNote { pinned: true, label: "Old".into() }).unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    let snap = create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 3");
    create_backup(&ctx, &g, BackupKind::Manual, t(2)).unwrap();
    // Deleting a backup cleans up, and what that listed is what is shown next.
    delete_backup(&ctx, &g, &snap.id).unwrap();
    let (shown, err, _) = backups_overview(&ctx, &g, false);
    assert!(err.is_none());
    let old = shown.iter().find(|b| b.id == zip.id).expect("the old zip backup is still shown");
    assert!(old.pinned && old.label == "Old");
    assert_eq!(shown.len(), 2);

    let folder = f.dest.join("Test Game");
    // An unreadable zip needs no blob: it never stops a clean-up.
    fs::write(folder.join("20260101T000000Z_manual_deadbeef.zip"), b"not a zip").unwrap();
    assert!(collect_garbage(&provider, None, "Test Game").is_ok());
    // Nor does a dead copy, however its ending is written.
    let partial = folder.join(format!(".20260101T000000Z_manual_cafe{SNAPSHOT_SUFFIX}.ab12.PARTIAL"));
    fs::write(&partial, b"{\"formatVer").unwrap();
    assert!(matches!(collect_garbage(&provider, None, "Test Game"), Err(Error::UnreadableBackup(_))), "a fresh one does stop it");
    let past = SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 60 * 60);
    fs::OpenOptions::new().write(true).open(&partial).unwrap().set_times(fs::FileTimes::new().set_modified(past).set_created(past)).unwrap();
    assert!(collect_garbage(&provider, None, "Test Game").is_ok());
}

#[test]
fn blobs_left_for_being_new_are_collected_once_they_are_old_enough() {
    let f = fixture();
    set_blob_grace_for_this_thread(BLOB_GRACE);
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = BackupContext { retention: 1, ..cached_ctx(&f, &provider, None, &caches, &views) };
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let level1 = blob_of(&f, &first, "slot1.sav");
    write(&f.saves.join("slot1.sav"), b"level 2");
    // Retention 1: the first goes, and its blob is too new to collect yet.
    create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap();
    assert!(dest_blobs(&f).contains_key(&level1));
    let now = SystemTime::now();
    let day = std::time::Duration::from_secs(25 * 60 * 60);
    assert_eq!(collect_garbage_if_due(&ctx, "Test Game", now, &[]).unwrap(), None, "not due yet");
    assert_eq!(caches.cleanup.due_keys(now + day), ["Test Game"], "come back to once it is old enough");
    // A day on (the next backup, round of uploads or start), with no backup pruned meanwhile.
    age_dest_blobs(&f, "Test Game");
    assert_eq!(collect_garbage_if_due(&ctx, "Test Game", now + day, &[]).unwrap(), Some(1));
    assert!(!dest_blobs(&f).contains_key(&level1));
    assert!(caches.cleanup.due_keys(now + 1000 * day).is_empty(), "nothing left for later");
    set_blob_grace_for_this_thread(std::time::Duration::ZERO);
}

#[test]
fn a_cleanup_stopped_by_an_unreadable_backup_file_names_it_once() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(&ctx, &g, BackupKind::Manual, t(1)).unwrap();
    let damaged = "20260301T130000Z_manual_deadbeef.snapshot.json";
    fs::write(f.dest.join("Test Game").join(damaged), b"{ not json").unwrap();
    let before = dest_blobs(&f);
    delete_backup(&ctx, &g, &first.id).unwrap();
    assert_eq!(dest_blobs(&f), before, "nothing deleted while it cannot be read");
    let named = format!("Test Game/{damaged}");
    assert_eq!(caches.cleanup.take_new_blocks(), [("Test Game".to_string(), named.clone())]);
    let err = collect_garbage(&provider, None, "Test Game").unwrap_err();
    assert!(matches!(&err, Error::UnreadableBackup(p) if *p == named) && err.to_string().contains(&named), "{err}");
    // Tried again later: not named again.
    let later = SystemTime::now() + std::time::Duration::from_secs(2 * 60 * 60);
    assert!(collect_garbage_if_due(&ctx, "Test Game", later, &[]).is_err());
    assert!(caches.cleanup.take_new_blocks().is_empty());
    // Removed by the user: the next try goes through.
    fs::remove_file(f.dest.join("Test Game").join(damaged)).unwrap();
    assert_eq!(collect_garbage_if_due(&ctx, "Test Game", later, &[]).unwrap(), Some(1));
}

#[test]
fn restore_refuses_when_a_replaced_file_was_rewritten_while_the_safety_backup_read_it() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let plain = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&plain, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(&plain, &g, BackupKind::Manual, t(1)).unwrap();

    // While the safety backup reads the last file, the game rewrites it: same size, and
    // its last-write time put back, so only the file's own change stamp tells.
    let slot = f.saves.join("slot1.sav");
    let poked = AtomicBool::new(false);
    let poke = |p: Progress| {
        if p.stage == Stage::Zipping && p.done > 0 && p.done == p.total && !poked.swap(true, Ordering::SeqCst) {
            let was = fs::metadata(&slot).unwrap().modified().unwrap();
            fs::write(&slot, b"level 9").unwrap();
            fs::OpenOptions::new().write(true).open(&slot).unwrap().set_times(fs::FileTimes::new().set_modified(was)).unwrap();
        }
    };
    let ctx = BackupContext { progress: Some(&poke), ..ctx(&f, &provider, None, 10) };
    let err = restore_backup(&ctx, &g, &first.id, t(2));
    assert!(poked.load(Ordering::SeqCst));
    assert!(matches!(&err, Err(Error::Other(m)) if m.contains("changed while the restore was being prepared")), "{err:?}");
    assert_eq!(fs::read(&slot).unwrap(), b"level 9", "what the game wrote is not replaced by a restore whose safety backup never read it");
    assert!(no_staging_left(&f.saves));
}

/// A destination whose listings lag behind, like Drive's can: the next listing (for a
/// clean-up) leaves out the newest backup file, once.
struct LagsOnce {
    inner: LocalFolderProvider,
    hide_newest_once: AtomicBool,
}

impl LagsOnce {
    fn hide(&self, list: &mut Vec<StoredBackup>) {
        if self.hide_newest_once.swap(false, Ordering::SeqCst) {
            newest_first(list);
            list.remove(0);
        }
    }
}

impl BackupProvider for LagsOnce {
    fn label(&self) -> &'static str {
        "Google Drive"
    }
    fn list(&self, k: &str) -> Result<Vec<StoredBackup>> {
        self.inner.list(k)
    }
    fn list_for_cleanup(&self, k: &str) -> Result<(Vec<StoredBackup>, BTreeSet<String>)> {
        let (mut list, unlisted) = self.inner.list_for_cleanup(k)?;
        self.hide(&mut list);
        Ok((list, unlisted))
    }
    fn upload(&self, k: &str, n: &str, z: &Path, m: &BackupMeta) -> Result<StoredBackup> {
        self.inner.upload(k, n, z, m)
    }
    fn download(&self, k: &str, id: &str, d: &Path) -> Result<()> {
        self.inner.download(k, id, d)
    }
    fn remove(&self, k: &str, id: &str) -> Result<()> {
        self.inner.remove(k, id)
    }
    fn list_blobs(&self, k: &str) -> Result<Vec<StoredBlob>> {
        self.inner.list_blobs(k)
    }
    fn upload_blob(&self, k: &str, hash: &str, path: &Path) -> Result<StoredBlob> {
        self.inner.upload_blob(k, hash, path)
    }
    fn download_blob(&self, k: &str, b: &StoredBlob, d: &Path) -> Result<()> {
        self.inner.download_blob(k, b, d)
    }
    fn remove_blob(&self, k: &str, b: &StoredBlob) -> Result<()> {
        self.inner.remove_blob(k, b)
    }
}

/// B1 holds "level 1"; deleting it leaves its blob (too new), marked due. A day later the
/// saves are back at "level 1": B2 counts on that old orphan blob instead of sending it
/// again. The clean-up that is due runs right after B2 goes up, and the destination's
/// listing does not show B2 yet.
/// Its own folder name: the clean-up generation is kept per game, across tests.
const KEY: &str = "Lagging Listing Game";

fn key_blobs(f: &Fixture) -> BTreeMap<String, u64> {
    snapshot::list_blob_dir(&f.dest.join(KEY).join(BLOBS_DIR)).unwrap()
}

fn lagging_cleanup_setup(f: &Fixture, provider: &LagsOnce, ctx: &BackupContext, queue: &PendingQueue, caches: &Caches) -> (String, Vec<StoredBackup>) {
    let mut g = game(&[&f.saves]);
    g.backup_key = KEY.into();
    let first = create_backup(ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let level1 = manifest_of_key(f, KEY, &first).files.iter().find(|x| x.path == "slot1.sav").unwrap().sha256.clone();
    write(&f.saves.join("slot1.sav"), b"level 2");
    create_backup(ctx, &g, BackupKind::Manual, t(1)).unwrap();
    delete_backup(ctx, &g, &first.id).unwrap();
    assert!(key_blobs(f).contains_key(&level1), "too new to collect yet");
    age_dest_blobs(f, KEY);
    write(&f.saves.join("slot1.sav"), b"level 1");
    let Prepared::Queued(queued) = prepare_backup(ctx, &g, BackupKind::Manual, t(2), remote_view(provider, KEY)).unwrap() else { panic!() };
    assert!(queue.blobs_dir(KEY).unwrap().read_dir().map_or(true, |mut d| d.next().is_none()), "B2 counts on the stored blob");
    let (outcome, known) = send_queued_known(ctx, KEY, queued).unwrap();
    assert_eq!(outcome.state, BackupState::Ok);
    let later = SystemTime::now() + std::time::Duration::from_secs(25 * 60 * 60);
    assert!(caches.cleanup.due(KEY, later));
    provider.hide_newest_once.store(true, Ordering::SeqCst);
    (level1, known)
}

#[test]
fn a_due_cleanup_right_after_an_upload_keeps_the_blobs_an_unlisted_new_backup_needs() {
    set_blob_grace_for_this_thread(BLOB_GRACE);
    let later = SystemTime::now() + std::time::Duration::from_secs(25 * 60 * 60);
    // Given what the upload knows is stored.
    {
        let f = fixture();
        let provider = LagsOnce { inner: LocalFolderProvider::new(&f.dest).unwrap(), hide_newest_once: AtomicBool::new(false) };
        let queue = PendingQueue::new(f.home.join("queue"));
        let caches = Caches::new(&f.home.join("cache"));
        let ctx = BackupContext { queue: Some(&queue), ..ctx(&f, &provider, None, 10) };
        let ctx = BackupContext { caches: Some(&caches), ..ctx };
        let (level1, known) = lagging_cleanup_setup(&f, &provider, &ctx, &queue, &caches);
        collect_garbage_if_due(&ctx, KEY, later, &known).unwrap();
        assert!(key_blobs(&f).contains_key(&level1), "the blob the new backup counts on survives");
    }
    // Given nothing but the listing the upload left behind.
    {
        let f = fixture();
        let provider = LagsOnce { inner: LocalFolderProvider::new(&f.dest).unwrap(), hide_newest_once: AtomicBool::new(false) };
        let queue = PendingQueue::new(f.home.join("queue"));
        let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
        let ctx = BackupContext { queue: Some(&queue), ..cached_ctx(&f, &provider, None, &caches, &views) };
        let (level1, _) = lagging_cleanup_setup(&f, &provider, &ctx, &queue, &caches);
        collect_garbage_if_due(&ctx, KEY, later, &[]).unwrap();
        assert!(key_blobs(&f).contains_key(&level1), "the remembered listing counts too");
        // A delete right after, with the listing still behind: the same.
        let mut g = game(&[&f.saves]);
        g.backup_key = KEY.into();
        let (list, _) = list_backups(&ctx, &g);
        let level2 = list.iter().find(|b| b.created_at == iso(t(1))).unwrap().id.clone();
        provider.hide_newest_once.store(true, Ordering::SeqCst);
        delete_backup(&ctx, &g, &level2).unwrap();
        assert!(key_blobs(&f).contains_key(&level1), "nor does a delete's clean-up drop it");
    }
    set_blob_grace_for_this_thread(std::time::Duration::ZERO);
}

#[test]
fn incomplete_queued_backups_take_no_part_in_retention() {
    let f = fixture();
    let provider = Flaky::new(&f.dest);
    provider.offline.store(true, Ordering::SeqCst);
    let queue = PendingQueue::new(f.home.join("queue"));
    let ctx = ctx(&f, &provider, Some(&queue), 2);
    let g = game(&[&f.saves]);
    let healthy = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();
    let mut broken = Vec::new();
    for i in 1..4 {
        write(&f.saves.join("slot1.sav"), format!("level {}", i + 10).as_bytes());
        let b = create_backup(&ctx, &g, BackupKind::Manual, t(i)).unwrap().backup.unwrap();
        if i < 3 {
            queue.mark_incomplete("Test Game", &b.file_name).unwrap();
            broken.push(b.file_name);
        }
    }
    let names: Vec<String> = queue.list("Test Game").unwrap().into_iter().map(|b| b.file_name).collect();
    assert!(names.contains(&healthy.file_name), "a healthy waiting backup is not pushed out by incomplete ones: {names:?}");
    for b in &broken {
        assert!(names.contains(b), "an incomplete backup is never pruned: {names:?}");
    }
    assert_eq!(names.len(), 4, "{names:?}");
    assert_eq!(queue.count(), 2, "two healthy backups wait");
}

#[test]
fn an_old_zip_restore_refuses_when_a_replaced_file_was_rewritten_while_the_safety_backup_read_it() {
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let g = game(&[&f.saves]);
    let zip = legacy_zip_backup(&f, &provider, &g, t(0));
    write(&f.saves.join("slot1.sav"), b"level 2");
    let slot = f.saves.join("slot1.sav");
    let poked = AtomicBool::new(false);
    let poke = |p: Progress| {
        if p.stage == Stage::Zipping && p.done > 0 && p.done == p.total && !poked.swap(true, Ordering::SeqCst) {
            let was = fs::metadata(&slot).unwrap().modified().unwrap();
            fs::write(&slot, b"level 9").unwrap();
            fs::OpenOptions::new().write(true).open(&slot).unwrap().set_times(fs::FileTimes::new().set_modified(was)).unwrap();
        }
    };
    let ctx = BackupContext { progress: Some(&poke), ..ctx(&f, &provider, None, 10) };
    let err = restore_backup(&ctx, &g, &zip.id, t(2));
    assert!(poked.load(Ordering::SeqCst));
    assert!(matches!(&err, Err(Error::Other(m)) if m.contains("changed while the restore was being prepared")), "{err:?}");
    assert_eq!(fs::read(&slot).unwrap(), b"level 9", "what the game wrote is not replaced");
    assert!(no_staging_left(&f.saves));
}

/// [`stale_queued_backup`], put right: the queued backup is kept as incomplete.
fn incomplete_queued_backup(key: &str) -> (Fixture, Flaky, PendingQueue, Game, String) {
    let (f, provider, queue, g, name) = stale_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    assert_eq!(repair_queued(&ctx, &g, t(2)).unwrap().incomplete.len(), 1);
    (f, provider, queue, g, name)
}

#[test]
fn an_incomplete_backup_is_refused_whole_before_any_safety_backup() {
    let key = "Refused Whole Game";
    let (f, provider, queue, g, name) = incomplete_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    write(&f.saves.join("slot1.sav"), b"level 5, never backed up");
    let (queued, stored) = (queue.list(key).unwrap().len(), provider.list(key).unwrap().len());
    let id = format!("{PENDING_PREFIX}{name}");
    let err = restore_backup(&ctx, &g, &id, t(3)).unwrap_err().to_string();
    assert!(err.contains("Browse files") && err.contains("Nothing was changed"), "{err}");
    assert_eq!((queue.list(key).unwrap().len(), provider.list(key).unwrap().len()), (queued, stored), "no safety backup was taken");
    // Choosing a file it no longer has: the same.
    let err = restore_files(&ctx, &g, &id, &[RestorePick { source: 0, path: "profile/settings.ini".into() }], t(4)).unwrap_err().to_string();
    assert!(err.contains("missing from this incomplete backup"), "{err}");
    assert_eq!((queue.list(key).unwrap().len(), provider.list(key).unwrap().len()), (queued, stored));
    // A file it does have restores.
    restore_files(&ctx, &g, &id, &[RestorePick { source: 0, path: "slot1.sav".into() }], t(5)).unwrap();
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 2");
}

#[test]
fn an_incomplete_backup_exports_every_file_it_still_has() {
    let key = "Export Incomplete Game";
    let (f, provider, queue, g, name) = incomplete_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    let id = format!("{PENDING_PREFIX}{name}");
    let contents = backup_contents(&ctx, &g, &id).unwrap();
    assert_eq!(contents.files.iter().map(|c| (c.path.as_str(), c.missing)).collect::<Vec<_>>(), [("profile/settings.ini", true), ("slot1.sav", false)]);
    let into = export_dir(&f);
    let folder = export_backup(&ctx, &g, &id, &into, ExportFormat::Folder).unwrap();
    assert_eq!(folder.files, 1);
    assert_eq!(fs::read(Path::new(&folder.path).join("slot1.sav")).unwrap(), b"level 2");
    assert!(!Path::new(&folder.path).join("profile").exists());
    let zipped = export_backup(&ctx, &g, &id, &into, ExportFormat::Zip).unwrap();
    assert_eq!(zipped.files, 1);
    let archive = zip::ZipArchive::new(fs::File::open(&zipped.path).unwrap()).unwrap();
    assert_eq!(archive.len(), 1);
}

#[test]
fn a_backup_deleted_elsewhere_does_not_come_back_through_a_remembered_listing() {
    let f = fixture();
    let provider = Lagging { inner: LocalFolderProvider::new(&f.dest).unwrap(), hidden: Default::default() };
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let g = game(&[&f.saves]);
    let mut made = Vec::new();
    for (i, level) in ["level 1", "level 2", "level 3"].iter().enumerate() {
        write(&f.saves.join("slot1.sav"), level.as_bytes());
        made.push(create_backup(&ctx, &g, BackupKind::Manual, t(i as i64)).unwrap().backup.unwrap());
        provider.hidden.lock().unwrap().clear();
    }
    let (a, b, c) = (&made[0], &made[1], &made[2]);
    let level2 = blob_of(&f, b, "slot1.sav");
    // B is deleted on another PC: no longer listed, though (as in Drive's trash) its
    // list of files can still be read for a while.
    provider.hidden.lock().unwrap().push(b.file_name.clone());
    delete_backup(&ctx, &g, &a.id).unwrap();
    let shown: Vec<String> = backups_overview(&ctx, &g, false).0.into_iter().map(|x| x.id).collect();
    assert_eq!(shown, vec![c.id.clone()], "the remembered listing protects B's blobs but does not show B again");
    assert!(dest_blobs(&f).contains_key(&level2), "still kept: B was listed lately");
}

#[test]
fn a_remembered_backup_whose_file_is_gone_neither_stops_the_cleanup_nor_is_shown() {
    let f = fixture();
    let provider = Lagging { inner: LocalFolderProvider::new(&f.dest).unwrap(), hidden: Default::default() };
    let (caches, views) = (Caches::new(&f.home.join("cache")), ViewCache::new());
    let ctx = cached_ctx(&f, &provider, None, &caches, &views);
    let g = game(&[&f.saves]);
    let mut made = Vec::new();
    for (i, level) in ["level 1", "level 2", "level 3"].iter().enumerate() {
        write(&f.saves.join("slot1.sav"), level.as_bytes());
        made.push(create_backup(&ctx, &g, BackupKind::Manual, t(i as i64)).unwrap().backup.unwrap());
        provider.hidden.lock().unwrap().clear();
    }
    let (a, b, c) = (&made[0], &made[1], &made[2]);
    let level1 = blob_of(&f, a, "slot1.sav");
    // B is gone from the destination for good.
    fs::remove_file(f.dest.join("Test Game").join(&b.file_name)).unwrap();
    delete_backup(&ctx, &g, &a.id).unwrap();
    assert!(!dest_blobs(&f).contains_key(&level1), "the clean-up after the delete went through");
    let shown: Vec<String> = backups_overview(&ctx, &g, false).0.into_iter().map(|x| x.id).collect();
    assert_eq!(shown, vec![c.id.clone()]);

    // One that is still there but cannot be read stops the clean-up, as ever.
    write(&f.saves.join("slot1.sav"), b"level 4");
    let d = create_backup(&ctx, &g, BackupKind::Manual, t(3)).unwrap().backup.unwrap();
    provider.hidden.lock().unwrap().clear();
    let level3 = blob_of(&f, c, "slot1.sav");
    provider.hidden.lock().unwrap().push(d.file_name.clone());
    fs::write(f.dest.join("Test Game").join(&d.file_name), b"{ not json").unwrap();
    delete_backup(&ctx, &g, &c.id).unwrap();
    assert!(dest_blobs(&f).contains_key(&level3), "nothing deleted while a remembered backup cannot be read");
}

#[test]
fn an_incomplete_backup_offline_says_the_destination_cannot_be_reached_not_that_files_are_gone() {
    let key = "Offline Incomplete Game";
    let (f, provider, queue, g, pending_name) = stale_queued_backup(key);
    let ctx = BackupContext { destination: Some("folder:dest"), ..ctx(&f, &provider, Some(&queue), 5) };
    assert_eq!(flush_queue(&provider, &queue, 5).stale_keys.len(), 1);
    let repair = repair_queued(&ctx, &g, t(2)).unwrap();
    assert_eq!(repair.incomplete.len(), 1);
    assert_eq!(flush_queue(&provider, &queue, 5).uploaded, 1, "the replacement goes up");
    let broken = format!("{PENDING_PREFIX}{pending_name}");

    provider.offline.store(true, Ordering::SeqCst);
    let browsed = backup_contents(&ctx, &g, &broken);
    assert!(matches!(&browsed, Err(Error::Network(_))), "{browsed:?}");
    let whole = restore_backup(&ctx, &g, &broken, t(3));
    assert!(matches!(&whole, Err(Error::Network(_))), "{whole:?}");
    let picked = restore_files(&ctx, &g, &broken, &[RestorePick { source: 0, path: "profile/settings.ini".into() }], t(4));
    assert!(matches!(&picked, Err(Error::Network(_))), "{picked:?}");
    assert_eq!(fs::read(f.saves.join("profile/settings.ini")).unwrap(), b"volume=7", "nothing was changed");

    // Reachable again: what is really gone is said.
    provider.offline.store(false, Ordering::SeqCst);
    let contents = backup_contents(&ctx, &g, &broken).unwrap();
    assert_eq!(contents.files.iter().filter(|x| x.missing).count(), 1);
}
