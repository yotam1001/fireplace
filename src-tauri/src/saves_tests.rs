//! Tests of the save-protection features as the app runs them: a real process stands
//! in for the game, the destination is a local folder in a temp dir.

use super::*;
use fireplace_core::backup::{ExportFormat, RestorePick};
use fireplace_core::oauth::MemorySecretStore;

struct Rig {
    tmp: tempfile::TempDir,
    ctx: Arc<AppCtx>,
    known: KnownDirs,
    saves: PathBuf,
    dest: PathBuf,
    id: String,
}

fn known_for(home: &Path) -> KnownDirs {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    KnownDirs {
        user_profile: Some(text(home)),
        app_data: Some(text(&home.join("AppData").join("Roaming"))),
        local_app_data: Some(text(&home.join("AppData").join("Local"))),
        documents: Some(text(&home.join("Documents"))),
        system_root: std::env::var("SystemRoot").ok(),
        ..Default::default()
    }
}

/// An app on its own data folder, backing up to `dest`.
fn app(data: &Path, known: &KnownDirs, dest: &Path) -> Arc<AppCtx> {
    let fake = Arc::new(fireplace_core::fake_drive::FakeDrive::new());
    let ctx = Arc::new(AppCtx::new(data.to_path_buf(), known.clone(), fake, Arc::new(MemorySecretStore::default())));
    let patch = SettingsPatch {
        auto_artwork: Some(false),
        destination: Some(Destination::Local),
        local_folder: Some(dest.to_string_lossy().into_owned()),
        ..Default::default()
    };
    ctx.update_settings(&patch).unwrap();
    ctx
}

/// One game whose "executable" is a copy of cmd.exe started with `args`.
fn rig(args: &str) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let known = known_for(&home);
    let saves = home.join("AppData").join("Roaming").join("Studio").join("Test Game");
    fs::create_dir_all(&saves).unwrap();
    fs::write(saves.join("slot1.sav"), b"level 1").unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let game_dir = tmp.path().join("games").join("Test Game");
    fs::create_dir_all(&game_dir).unwrap();
    let exe = game_dir.join("game.exe");
    fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();
    let ctx = app(&tmp.path().join("data"), &known, &dest);
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let game = ctx
        .add_game(&GameInput { name: "Test Game".into(), exe_path: text(&exe), args: Some(args.into()), cwd: None, save_folders: Some(vec![text(&saves)]) })
        .unwrap();
    Rig { tmp, ctx, known, saves, dest, id: game.id }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Rig {
    fn backups(&self) -> Vec<BackupSummary> {
        self.ctx.refresh_backups(&self.id).unwrap().backups
    }
    fn running(&self) -> bool {
        self.ctx.snapshot().running.contains(&self.id)
    }
}

#[test]
fn this_pc_keeps_one_id_and_every_new_backup_carries_it() {
    let r = rig("/c exit");
    let id = r.ctx.machine_tag().id.clone();
    assert_eq!(id.len(), 16);
    let again = app(&r.tmp.path().join("data"), &r.known, &r.dest);
    assert_eq!(again.machine_tag().id, id, "the same PC, the same id");
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    assert!(b.machine.is_none(), "the interface is only told about other PCs");
    let stored = fireplace_core::provider::LocalFolderProvider::new(&r.dest).unwrap().list("Test Game").unwrap();
    assert_eq!(stored[0].meta.machine.as_ref().unwrap().id, id, "but the backup says which PC made it");
}

#[test]
fn backups_are_taken_during_a_long_session_only_when_turned_on_and_quiet() {
    let r = rig("/c ping -n 9 127.0.0.1 >nul");
    r.ctx.set_session_timing(saves::SessionTiming { poll: Duration::from_millis(200), quiet: Duration::from_millis(400), interval: Some(Duration::from_millis(600)) });

    // Off (the default): nothing during play.
    r.ctx.launch_game(&r.id).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert!(r.backups().iter().all(|b| b.kind != BackupKind::Session));
    wait_until("the game to exit", || !r.running());
    wait_until("the exit backup", || r.ctx.snapshot().busy.is_empty());

    // On: backups during play, each only once the saves were left alone.
    r.ctx.update_settings(&SettingsPatch { session_backups: Some(true), ..Default::default() }).unwrap();
    r.ctx.launch_game(&r.id).unwrap();
    let saves = r.saves.clone();
    let writer = std::thread::spawn(move || {
        for i in 0..6 {
            fs::write(saves.join("slot1.sav"), format!("level {}", i + 2)).unwrap();
            std::thread::sleep(Duration::from_millis(900));
        }
    });
    wait_until("a backup during the session", || r.backups().iter().any(|b| b.kind == BackupKind::Session));
    writer.join().unwrap();
    wait_until("the game to exit", || !r.running());
    wait_until("the exit backup", || r.ctx.snapshot().busy.is_empty());
    let list = r.backups();
    let sessions = list.iter().filter(|b| b.kind == BackupKind::Session).count();
    assert!((1..=fireplace_core::backup::SESSION_BACKUPS_KEPT).contains(&sessions), "{list:?}");
    assert!(list.iter().any(|b| b.kind == BackupKind::Manual || b.kind == BackupKind::Auto), "after-play backups are still there");
}

#[test]
fn pins_and_labels_go_through_the_app() {
    let r = rig("/c exit");
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    let pinned = r.ctx.set_backup_note(&r.id, &b.id, true, "Before chapter 3").unwrap();
    assert!(pinned.pinned);
    let listed = r.ctx.list_backups(&r.id).unwrap().backups;
    assert!(listed[0].pinned && listed[0].label == "Before chapter 3", "the remembered listing shows it at once");
    assert!(r.backups()[0].pinned, "and so does the destination");
}

#[test]
fn files_from_a_backup_are_restored_and_exported_through_the_app() {
    let r = rig("/c exit");
    fs::write(r.saves.join("options.ini"), b"vsync=1").unwrap();
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    fs::write(r.saves.join("slot1.sav"), b"level 9").unwrap();
    fs::write(r.saves.join("options.ini"), b"vsync=0").unwrap();
    let contents = r.ctx.backup_contents(&r.id, &b.id).unwrap();
    assert_eq!(contents.files.len(), 2);
    assert!(r.ctx.restore_files(&r.id, &b.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], false).is_err(), "must be confirmed");
    let out = r.ctx.restore_files(&r.id, &b.id, &[RestorePick { source: 0, path: "slot1.sav".into() }], true).unwrap();
    assert_eq!(out.files_written, 1);
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(r.saves.join("options.ini")).unwrap(), b"vsync=0");
    assert!(r.ctx.game(&r.id).unwrap().last_backup.unwrap().message.starts_with("Restored files"));

    let into = r.tmp.path().join("exports");
    fs::create_dir_all(&into).unwrap();
    let e = r.ctx.export_backup(&r.id, &b.id, &into.to_string_lossy(), ExportFormat::Zip).unwrap();
    assert!(Path::new(&e.path).is_file() && e.path.ends_with(".zip"));
    assert!(r.ctx.export_backup(&r.id, &b.id, "relative\\folder", ExportFormat::Folder).is_err());

    let stats = r.ctx.save_folder_stats(&r.id).unwrap();
    assert_eq!((stats[0].files, stats[0].bytes), (2, 7 + 7));
    assert_eq!(stats[0].display_path, "%APPDATA%\\Studio\\Test Game");
    assert!(stats[0].last_modified.is_some());

    let changes = r.ctx.backup_changes(&r.id).unwrap();
    assert_eq!(changes.iter().filter(|c| c.files.is_some()).count(), 1, "the safety backup against the one restored: {changes:?}");
    assert!(changes.iter().all(|c| c.machine.is_none()), "this PC's own backups are not named");
}

#[test]
fn a_new_pc_sets_games_up_from_the_destination_and_restores_them() {
    let r = rig("/c exit");
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();

    // Another PC: its own data folder and user profile, the same backup folder.
    let home_b = r.tmp.path().join("pc-b");
    let known_b = known_for(&home_b);
    let pc_b = app(&r.tmp.path().join("data-b"), &known_b, &r.dest);
    let found = pc_b.find_restorable_games().unwrap();
    assert_eq!(found.len(), 1);
    let g = &found[0];
    assert_eq!((g.name.as_str(), g.backup_key.as_str()), ("Test Game", "Test Game"));
    let expected = home_b.join("AppData").join("Roaming").join("Studio").join("Test Game");
    assert_eq!(g.folders[0].path.as_deref(), Some(expected.to_string_lossy().as_ref()));

    // Saves only: no executable yet.
    let input = saves::AdoptInput { backup_key: g.backup_key.clone(), name: g.name.clone(), exe_path: String::new(), folders: g.folders.iter().map(|f| f.stored.clone()).collect() };
    let game = pc_b.adopt_game(&input).unwrap();
    assert_eq!(game.save_folders, [expected.to_string_lossy().into_owned()]);
    assert!(pc_b.find_restorable_games().unwrap().is_empty(), "it is in the library now");
    assert!(pc_b.adopt_game(&input).is_err(), "not twice");
    assert_eq!(pc_b.launch_game(&game.id).unwrap_err().to_string(), EXE_NOT_SET);

    // The normal restore fills the new folder.
    let latest = pc_b.list_backups(&game.id).unwrap().backups[0].clone();
    let out = pc_b.restore_backup(&game.id, &latest.id, true).unwrap();
    assert_eq!(out.files_written, 1);
    assert_eq!(fs::read(expected.join("slot1.sav")).unwrap(), b"level 1");
}

#[test]
fn a_newer_save_from_another_pc_is_offered_before_play_and_never_restored_by_itself() {
    let r = rig("/c exit");
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert!(r.ctx.check_newer_save(&r.id).unwrap().is_none(), "the newest backup is this PC's own");

    // The other PC plays later and backs up.
    let home_b = r.tmp.path().join("pc-b");
    let known_b = known_for(&home_b);
    let pc_b = app(&r.tmp.path().join("data-b"), &known_b, &r.dest);
    let found = &pc_b.find_restorable_games().unwrap()[0];
    let input = saves::AdoptInput { backup_key: found.backup_key.clone(), name: found.name.clone(), exe_path: String::new(), folders: found.folders.iter().map(|f| f.stored.clone()).collect() };
    let game_b = pc_b.adopt_game(&input).unwrap();
    let folder_b = PathBuf::from(&game_b.save_folders[0]);
    fs::create_dir_all(&folder_b).unwrap();
    // Made "later" than the files here, as the other PC's clock would have it.
    std::thread::sleep(Duration::from_millis(1100));
    fs::write(folder_b.join("slot1.sav"), b"level 20 on the laptop").unwrap();
    pc_b.backup(&game_b.id, BackupKind::Auto).unwrap();

    r.ctx.refresh_backups(&r.id).unwrap();
    let newer = r.ctx.check_newer_save(&r.id).unwrap().expect("offered");
    assert_eq!(newer.backup.machine.as_ref().unwrap().id, pc_b.machine_tag().id);
    assert!(!newer.machine_name.is_empty());
    assert_eq!(fs::read(r.saves.join("slot1.sav")).unwrap(), b"level 1", "nothing restored by itself");

    // Restore it first: then nothing more to offer.
    r.ctx.restore_backup(&r.id, &newer.backup.id, true).unwrap();
    assert!(r.ctx.check_newer_save(&r.id).unwrap().is_none());
    // Play anyway and save: the saves here are newer now.
    fs::write(r.saves.join("slot1.sav"), b"level 21 here").unwrap();
    assert!(r.ctx.check_newer_save(&r.id).unwrap().is_none());
}

#[test]
fn exports_go_to_everyday_folders_but_never_into_save_folders_or_windows() {
    let r = rig("/c exit");
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    // The Desktop (or Downloads, Documents, the user's own folder) is a fine place for an export.
    let desktop = r.tmp.path().join("home").join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    let e = r.ctx.export_backup(&r.id, &b.id, &desktop.to_string_lossy(), ExportFormat::Folder).unwrap();
    assert!(Path::new(&e.path).starts_with(&desktop) && Path::new(&e.path).join("slot1.sav").is_file(), "{e:?}");

    // Never into any game's save folder, not even another game's.
    let other_saves = r.tmp.path().join("home").join("Saved Games").join("Other");
    fs::create_dir_all(other_saves.join("sub")).unwrap();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let other_exe = r.tmp.path().join("games").join("Other").join("other.exe");
    fs::create_dir_all(other_exe.parent().unwrap()).unwrap();
    fs::copy(std::env::var("ComSpec").unwrap(), &other_exe).unwrap();
    r.ctx.add_game(&GameInput { name: "Other".into(), exe_path: text(&other_exe), args: None, cwd: None, save_folders: Some(vec![text(&other_saves)]) }).unwrap();
    for inside in [other_saves.join("sub"), r.saves.clone()] {
        let err = r.ctx.export_backup(&r.id, &b.id, &text(&inside), ExportFormat::Folder).unwrap_err();
        assert!(err.to_string().contains("outside the games' save folders"), "{err}");
    }
    let windows = std::env::var("SystemRoot").unwrap();
    assert!(r.ctx.export_backup(&r.id, &b.id, &windows, ExportFormat::Folder).is_err());
}

#[test]
fn a_copied_data_folder_gives_the_new_pc_an_id_of_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let here = saves::load_machine_with(tmp.path(), Some("{guid-of-this-pc}"));
    assert_eq!(saves::load_machine_with(tmp.path(), Some("{guid-of-this-pc}")).id, here.id, "the same PC keeps its id");
    let stored = fs::read_to_string(tmp.path().join("machine.json")).unwrap();
    assert!(!stored.contains("guid-of-this-pc"), "only a hash of Windows' id is kept: {stored}");
    // The data folder copied to another PC: that PC is told apart.
    let there = saves::load_machine_with(tmp.path(), Some("{guid-of-another-pc}"));
    assert_ne!(there.id, here.id);
    assert_eq!(saves::load_machine_with(tmp.path(), Some("{guid-of-another-pc}")).id, there.id);
    // An id from before the hash was kept is taken to be this PC's, and from then on checked.
    fs::write(tmp.path().join("machine.json"), br#"{"id":"0123456789abcdef"}"#).unwrap();
    assert_eq!(saves::load_machine_with(tmp.path(), Some("{guid-a}")).id, "0123456789abcdef");
    assert_ne!(saves::load_machine_with(tmp.path(), Some("{guid-b}")).id, "0123456789abcdef");
    // Without a Windows id to go by, the stored id stands.
    let kept = saves::load_machine_with(tmp.path(), None).id;
    assert_eq!(saves::load_machine_with(tmp.path(), None).id, kept);
}

#[test]
fn a_failed_backup_during_play_leaves_the_games_status_alone() {
    use std::os::windows::fs::OpenOptionsExt;
    let r = rig("/c exit");
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    let before = r.ctx.game(&r.id).unwrap().last_backup.unwrap();
    assert_eq!(before.state, BackupState::Ok);
    fs::write(r.saves.join("slot1.sav"), b"level 2").unwrap();
    // The game holds its save open while it plays.
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(r.saves.join("slot1.sav")).unwrap();
    assert!(r.ctx.backup(&r.id, BackupKind::Session).is_err());
    drop(held);
    let after = r.ctx.game(&r.id).unwrap().last_backup.unwrap();
    assert_eq!((after.state, after.message), (before.state, before.message), "the saves are as safe as before");
    assert!(r.ctx.snapshot().notices.iter().any(|n| n.kind == "sessionBackupFailed"), "told quietly instead");
}
