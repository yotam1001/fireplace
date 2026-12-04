use super::*;
use crate::provider::LocalFolderProvider;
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
    }
}

/// A destination that can be switched "offline", or made to refuse uploads.
struct Flaky {
    inner: LocalFolderProvider,
    offline: AtomicBool,
    uploads_broken: AtomicBool,
}

impl Flaky {
    fn new(dest: &Path) -> Self {
        Flaky {
            inner: LocalFolderProvider::new(dest).unwrap(),
            offline: AtomicBool::new(false),
            uploads_broken: AtomicBool::new(false),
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
    fn upload(&self, k: &str, n: &str, z: &Path, m: &BackupMeta) -> Result<StoredBackup> {
        self.check()?;
        if self.uploads_broken.load(Ordering::SeqCst) {
            return Err(Error::Other("disk full".into()));
        }
        self.inner.upload(k, n, z, m)
    }
    fn download(&self, k: &str, id: &str, d: &Path) -> Result<()> {
        self.check()?;
        self.inner.download(k, id, d)
    }
    fn remove(&self, k: &str, id: &str) -> Result<()> {
        self.check()?;
        self.inner.remove(k, id)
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
    BackupContext { provider, queue, known: &f.known, work_dir: &f.work, retention, progress: None }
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
    let manifest = archive::read_manifest(&stored).unwrap();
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
    let ctx_b = BackupContext { provider: &provider, queue: None, known: &known_b, work_dir: &f.work, retention: 10, progress: None };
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

    // Bit rot at the destination.
    let stored = f.dest.join("Test Game").join(&first.file_name);
    let mut bytes = fs::read(&stored).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0xFF;
    fs::write(&stored, bytes).unwrap();

    write(&f.saves.join("slot1.sav"), b"level 7");
    write(&f.saves.join("slot9.sav"), b"new");
    let before = rels(&f.saves);
    let err = restore_backup(&ctx, &g, &first.id, t(1));
    assert!(matches!(&err, Err(Error::Archive(_))), "{err:?}");
    assert_eq!(fs::read(f.saves.join("slot1.sav")).unwrap(), b"level 7", "not one file was replaced");
    assert_eq!(rels(&f.saves), before);
    assert!(no_staging_left(&f.saves) && work_is_clean(&f.work));
    assert_eq!(provider.list("Test Game").unwrap().len(), 1, "it failed before a safety backup was even needed");
}

#[test]
fn a_backup_whose_files_do_not_match_its_manifest_hash_is_rejected() {
    use std::io::Write as _;
    let f = fixture();
    let provider = LocalFolderProvider::new(&f.dest).unwrap();
    let ctx = ctx(&f, &provider, None, 10);
    let g = game(&[&f.saves]);
    let first = create_backup(&ctx, &g, BackupKind::Manual, t(0)).unwrap().backup.unwrap();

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
    let manifest = archive::read_manifest(&f.dest.join("Test Game").join(&backup.file_name)).unwrap();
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
    let ctx = BackupContext { provider: &provider, queue: Some(&queue), known: &f.known, work_dir: &f.work, retention: 5, progress: Some(&record) };
    let g = game(&[&f.saves]);

    // Phase one touches no network: the zip lands in the local queue.
    let remote = provider.list("Test Game");
    provider.offline.store(true, Ordering::SeqCst);
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Auto, t(0), remote).unwrap() else { panic!("expected a queued backup") };
    assert!(queued.pending.id.starts_with(PENDING_PREFIX));
    assert_eq!(queue.count(), 1);
    assert!(work_is_clean(&f.work));
    assert!(seen.lock().unwrap().iter().all(|p| p.stage == Stage::Zipping));
    let zipped = seen.lock().unwrap().last().copied().unwrap();
    assert_eq!((zipped.done, zipped.total), (15, 15), "bytes of save data read");

    // Phase two, destination down: still queued, with the reason.
    let out = send_queued(&ctx, "Test Game", queued).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::Unreachable)));
    assert_eq!(queue.count(), 1);

    // Unchanged saves are recognised against the queued copy.
    let remote = provider.list("Test Game");
    assert!(matches!(prepare_backup(&ctx, &g, BackupKind::Auto, t(1), remote).unwrap(), Prepared::Skipped(o) if o.state == BackupState::Skipped));

    // Destination back: phase two uploads and empties the queue.
    provider.offline.store(false, Ordering::SeqCst);
    write(&f.saves.join("slot1.sav"), b"level 2");
    seen.lock().unwrap().clear();
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(2), provider.list("Test Game")).unwrap() else { panic!() };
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
    let Prepared::Queued(queued) = prepare_backup(&ctx, &g, BackupKind::Manual, t(3), provider.list("Test Game")).unwrap() else { panic!() };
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
    let ctx = BackupContext { provider: &provider, queue: None, known: &f.known, work_dir: &f.work, retention: 5, progress: Some(&record) };
    restore_backup(&ctx, &g, &first.id, t(1)).unwrap();
    let seen = seen.into_inner().unwrap();
    let order: Vec<Stage> = seen.iter().map(|p| p.stage).fold(Vec::new(), |mut acc, s| {
        if acc.last() != Some(&s) {
            acc.push(s);
        }
        acc
    });
    assert_eq!(order, vec![Stage::Downloading, Stage::Verifying, Stage::Zipping, Stage::Uploading]);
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
