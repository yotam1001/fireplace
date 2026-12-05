//! The Tauri command surface. Thin on purpose: each command validates what the web
//! view sent, then runs the blocking operation off the UI thread.

use std::path::PathBuf;
use std::sync::Arc;

use fireplace_core::backup::{BackupOutcome, FlushReport, RestoreOutcome};
use fireplace_core::library::{clean_exe_path, default_game_name};
use fireplace_core::model::{AchievementList, BackupKind, Game, GameInput, GamePatch, SaveSuggestion, ScanCandidate, Settings, SettingsPatch};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::app::{AppCtx, AppState, ArtworkMatch, BackupList, DriveStatus};
use crate::updates::{UpdateStatus, Updates};

type CmdResult<T> = Result<T, String>;

fn ctx(app: &AppHandle) -> Arc<AppCtx> {
    app.state::<Arc<AppCtx>>().inner().clone()
}

/// Run blocking work on the blocking pool and flatten errors to text for the UI.
async fn run<T, F>(app: &AppHandle, work: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(Arc<AppCtx>) -> fireplace_core::Result<T> + Send + 'static,
{
    let ctx = ctx(app);
    tauri::async_runtime::spawn_blocking(move || {
        work(ctx).map_err(|e| {
            // Every failure the user is shown also goes to fireplace.log (redacted), for bug reports.
            let text = e.to_string();
            crate::logging::warn(&text);
            text
        })
    })
        .await
        .map_err(|e| format!("Internal error: {e}"))?
}

/// Ids are opaque to the UI, but anything from the web view is checked before use.
fn check_id(id: &str) -> CmdResult<()> {
    if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(())
    } else {
        Err("Invalid game id.".into())
    }
}

fn check_text(value: &str, max: usize, what: &str) -> CmdResult<()> {
    if value.len() > max || value.chars().any(|c| c.is_control()) {
        Err(format!("Invalid {what}."))
    } else {
        Ok(())
    }
}

/// A native file dialog that belongs to the main window: it opens centred on it,
/// stays in front of it, and blocks it while open, instead of floating free where it
/// can end up hidden behind the app.
fn file_dialog(app: &AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    let dialog = app.dialog().file();
    match app.get_webview_window("main") {
        Some(window) => dialog.set_parent(&window),
        None => dialog,
    }
}

#[tauri::command]
pub async fn get_state(app: AppHandle) -> CmdResult<AppState> {
    run(&app, |c| Ok(c.state_for_ui())).await
}

#[tauri::command]
pub async fn pick_exe(app: AppHandle) -> CmdResult<Option<String>> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        file_dialog(&app).set_title("Choose the game's executable").add_filter("Programs", &["exe"]).blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle, title: Option<String>) -> CmdResult<Option<String>> {
    let title = title.unwrap_or_else(|| "Choose a folder".into());
    check_text(&title, 120, "title")?;
    let picked = tauri::async_runtime::spawn_blocking(move || file_dialog(&app).set_title(title).blocking_pick_folder())
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn default_name_for_exe(exe_path: String) -> CmdResult<String> {
    let exe = clean_exe_path(&exe_path).map_err(|e| e.to_string())?;
    Ok(default_game_name(&exe))
}

#[tauri::command]
pub async fn add_game(app: AppHandle, input: GameInput) -> CmdResult<Game> {
    run(&app, move |c| c.add_game(&input)).await
}

#[tauri::command]
pub async fn update_game(app: AppHandle, id: String, patch: GamePatch) -> CmdResult<Game> {
    check_id(&id)?;
    run(&app, move |c| c.update_game(&id, &patch)).await
}

#[tauri::command]
pub async fn remove_game(app: AppHandle, id: String) -> CmdResult<()> {
    check_id(&id)?;
    run(&app, move |c| c.remove_game(&id)).await
}

#[tauri::command]
pub async fn scan_folder(app: AppHandle, folder: String) -> CmdResult<Vec<ScanCandidate>> {
    check_text(&folder, 1024, "folder")?;
    run(&app, move |c| c.scan_folder(&folder)).await
}

#[tauri::command]
pub async fn suggest_save_folders(app: AppHandle, id: String) -> CmdResult<Vec<SaveSuggestion>> {
    check_id(&id)?;
    run(&app, move |c| c.suggest_save_folders(&id)).await
}

/// The image is chosen in a native dialog opened here, so the web view never gets to
/// name an arbitrary file to read.
#[tauri::command]
pub async fn pick_cover(app: AppHandle, id: String) -> CmdResult<Option<Game>> {
    check_id(&id)?;
    let dialog_app = app.clone();
    let picked: Option<PathBuf> = tauri::async_runtime::spawn_blocking(move || {
        file_dialog(&dialog_app)
            .set_title("Choose cover art")
            .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?
    .and_then(|p| p.into_path().ok());
    let Some(path) = picked else { return Ok(None) };
    run(&app, move |c| c.set_cover_from(&id, &path).map(Some)).await
}

#[tauri::command]
pub async fn clear_cover(app: AppHandle, id: String) -> CmdResult<Game> {
    check_id(&id)?;
    run(&app, move |c| c.clear_cover(&id)).await
}

/// Search Steam for artwork. The title the user typed is the only thing sent.
#[tauri::command]
pub async fn search_artwork(app: AppHandle, query: String) -> CmdResult<Vec<ArtworkMatch>> {
    check_text(&query, 200, "search")?;
    run(&app, move |c| c.search_artwork(&query)).await
}

#[tauri::command]
pub async fn apply_artwork(app: AppHandle, game_id: String, app_id: u32) -> CmdResult<Game> {
    check_id(&game_id)?;
    run(&app, move |c| c.apply_artwork(&game_id, app_id)).await
}

#[tauri::command]
pub async fn clear_artwork(app: AppHandle, game_id: String) -> CmdResult<Game> {
    check_id(&game_id)?;
    run(&app, move |c| c.clear_artwork(&game_id)).await
}

/// Look up artwork for every game that has none. Returns how many were queued.
#[tauri::command]
pub async fn match_all_artwork(app: AppHandle) -> CmdResult<usize> {
    run(&app, |c| Ok(c.match_all_artwork())).await
}

#[tauri::command]
pub async fn list_sessions(app: AppHandle, game_id: String) -> CmdResult<Vec<crate::history::PlaySession>> {
    check_id(&game_id)?;
    run(&app, move |c| c.list_sessions(&game_id)).await
}

#[tauri::command]
pub async fn get_achievements(app: AppHandle, game_id: String) -> CmdResult<AchievementList> {
    check_id(&game_id)?;
    run(&app, move |c| c.get_achievements(&game_id)).await
}

#[tauri::command]
pub async fn refresh_achievements(app: AppHandle, game_id: String) -> CmdResult<AchievementList> {
    check_id(&game_id)?;
    run(&app, move |c| c.refresh_achievements(&game_id)).await
}

/// The pop-up window takes the pop-ups waiting for it.
#[tauri::command]
pub async fn take_popups(app: AppHandle) -> Vec<crate::app::achievements::Popup> {
    ctx(&app).take_popups()
}

/// The pop-up window has nothing left on screen.
#[tauri::command]
pub async fn popups_done(app: AppHandle) {
    ctx(&app).popups_done()
}

#[tauri::command]
pub fn play_chime(app: AppHandle, chime: crate::app::achievements::Chime) {
    ctx(&app).play_chime(chime)
}

#[tauri::command]
pub async fn preview_popups(app: AppHandle) -> CmdResult<()> {
    run(&app, move |c| c.preview_popups()).await
}

#[tauri::command]
pub async fn launch_game(app: AppHandle, id: String, profile: Option<String>) -> CmdResult<()> {
    check_id(&id)?;
    if let Some(p) = &profile {
        check_text(p, 64, "launch profile")?;
    }
    run(&app, move |c| c.launch_game_with(&id, profile.as_deref())).await
}

#[tauri::command]
pub async fn stop_game(app: AppHandle, game_id: String) -> CmdResult<()> {
    check_id(&game_id)?;
    run(&app, move |c| c.stop_game(&game_id)).await
}

#[tauri::command]
pub async fn set_favorite(app: AppHandle, game_id: String, favorite: bool) -> CmdResult<Game> {
    check_id(&game_id)?;
    run(&app, move |c| c.set_favorite(&game_id, favorite)).await
}

#[tauri::command]
pub fn dismiss_notice(app: AppHandle, id: String) -> CmdResult<()> {
    check_text(&id, 64, "notice id")?;
    ctx(&app).dismiss_notice(&id);
    Ok(())
}

/// Give up on undoing an interrupted restore of this game: its saves stay as they are
/// now, and what the restore left behind is set aside (not deleted). Returns where.
#[tauri::command]
pub async fn abandon_interrupted_restore(app: AppHandle, game_id: String) -> CmdResult<Vec<String>> {
    check_id(&game_id)?;
    run(&app, move |c| c.abandon_interrupted_restore(&game_id)).await
}

#[tauri::command]
pub async fn open_game_folder(app: AppHandle, id: String) -> CmdResult<()> {
    check_id(&id)?;
    run(&app, move |c| c.open_game_folder(&id)).await
}

#[tauri::command]
pub async fn open_save_folder(app: AppHandle, id: String, index: usize) -> CmdResult<()> {
    check_id(&id)?;
    run(&app, move |c| c.open_save_folder(&id, index)).await
}

#[tauri::command]
pub async fn backup_now(app: AppHandle, id: String) -> CmdResult<BackupOutcome> {
    check_id(&id)?;
    run(&app, move |c| c.backup(&id, BackupKind::Manual)).await
}

#[tauri::command]
pub async fn list_backups(app: AppHandle, id: String) -> CmdResult<BackupList> {
    check_id(&id)?;
    run(&app, move |c| c.list_backups(&id)).await
}

#[tauri::command]
pub async fn restore_backup(app: AppHandle, id: String, backup_id: String, confirmed: bool) -> CmdResult<RestoreOutcome> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    run(&app, move |c| c.restore_backup(&id, &backup_id, confirmed)).await
}

#[tauri::command]
pub async fn delete_backup(app: AppHandle, id: String, backup_id: String) -> CmdResult<()> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    run(&app, move |c| c.delete_backup(&id, &backup_id)).await
}

#[tauri::command]
pub async fn retry_uploads(app: AppHandle) -> CmdResult<FlushReport> {
    run(&app, |c| c.flush_uploads()).await
}

#[tauri::command]
pub async fn update_settings(app: AppHandle, patch: SettingsPatch) -> CmdResult<Settings> {
    run(&app, move |c| c.update_settings(&patch)).await
}

#[tauri::command]
pub async fn set_drive_secret(app: AppHandle, secret: String) -> CmdResult<DriveStatus> {
    run(&app, move |c| c.set_drive_secret(&secret)).await
}

#[tauri::command]
pub async fn connect_drive(app: AppHandle) -> CmdResult<DriveStatus> {
    run(&app, |c| c.connect_drive()).await
}

#[tauri::command]
pub fn cancel_connect_drive(app: AppHandle) {
    ctx(&app).cancel_connect_drive();
}

// ---- updates ----------------------------------------------------------------------

fn updates(app: &AppHandle) -> Arc<Updates> {
    app.state::<Arc<Updates>>().inner().clone()
}

#[tauri::command]
pub fn get_update_status(app: AppHandle) -> UpdateStatus {
    updates(&app).status()
}

/// Look for a newer version now (and download it if there is one). Never installs.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> UpdateStatus {
    updates(&app).check().await
}

/// Install the downloaded update, which restarts Fireplace. Refused with the reason while
/// a game runs or a backup, restore or upload is in flight, unless `when_idle`: then it
/// happens by itself as soon as that is done.
#[tauri::command]
pub async fn install_update(app: AppHandle, when_idle: bool) -> CmdResult<UpdateStatus> {
    let updates = updates(&app);
    tauri::async_runtime::spawn_blocking(move || updates.install(when_idle)).await.map_err(|e| format!("Internal error: {e}"))?
}

#[tauri::command]
pub fn cancel_update_when_idle(app: AppHandle) -> UpdateStatus {
    updates(&app).cancel_when_idle()
}

#[tauri::command]
pub async fn disconnect_drive(app: AppHandle) -> CmdResult<DriveStatus> {
    run(&app, |c| c.disconnect_drive()).await
}

// ---- Batch C: import, save detection, launch profiles ----------------------------

/// Save folders for a game that is not in the library yet (the add and scan dialogs).
#[tauri::command]
pub async fn suggest_save_folders_for_exe(app: AppHandle, name: String, exe_path: String) -> CmdResult<Vec<SaveSuggestion>> {
    check_text(&name, 800, "name")?;
    check_text(&exe_path, 1024, "executable path")?;
    run(&app, move |c| c.suggest_save_folders_for_exe(&name, &exe_path)).await
}

/// Steam's name and capsule image for an app id found in a game's files.
#[tauri::command]
pub async fn steam_app_preview(app: AppHandle, app_id: u32) -> CmdResult<Option<ArtworkMatch>> {
    run(&app, move |c| c.steam_app_preview(app_id)).await
}

#[tauri::command]
pub async fn set_launch_options(
    app: AppHandle,
    id: String,
    profiles: Vec<fireplace_core::model::LaunchProfileInput>,
    pre_launch: Option<fireplace_core::model::LaunchCommandInput>,
) -> CmdResult<Game> {
    check_id(&id)?;
    run(&app, move |c| c.set_launch_options(&id, &profiles, pre_launch.as_ref())).await
}

/// The Steam app id named by the files around an executable (the add dialog), or null.
#[tauri::command]
pub fn detect_steam_app(exe_path: String) -> CmdResult<Option<fireplace_core::model::DetectedApp>> {
    let exe = clean_exe_path(&exe_path).map_err(|e| e.to_string())?;
    Ok(fireplace_core::gamefiles::detect_app_id(std::path::Path::new(&exe), None))
}

/// What "Copy diagnostics" copies (Settings → About, and the error screen). Redacted.
#[tauri::command]
pub async fn get_diagnostics(app: AppHandle) -> CmdResult<crate::logging::Diagnostics> {
    let ctx = ctx(&app);
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || crate::logging::diagnostics(&ctx, &version)).await.map_err(|e| format!("Internal error: {e}"))
}

/// An error the interface caught (a crashed view, an unhandled promise), for fireplace.log.
#[tauri::command]
pub fn log_client_error(message: String) -> CmdResult<()> {
    // The log cuts long entries itself; this only refuses something absurd.
    if message.len() > 64 * 1024 {
        return Err("Message too long.".into());
    }
    crate::logging::error(format!("interface: {message}"));
    Ok(())
}

/// The Google Cloud pages the Drive setup steps link to. Only these exact addresses can be opened:
/// the web view cannot use this to open anything else.
pub const HELP_LINKS: &[&str] = &[
    "https://console.cloud.google.com/projectcreate",
    "https://console.cloud.google.com/apis/library/drive.googleapis.com",
    "https://console.cloud.google.com/auth/overview",
    "https://console.cloud.google.com/auth/audience",
    "https://console.cloud.google.com/auth/clients/create",
];

#[tauri::command]
pub fn open_help_link(url: String) -> CmdResult<()> {
    if !HELP_LINKS.contains(&url.as_str()) {
        return Err("That address cannot be opened from Fireplace.".into());
    }
    open::that_detached(&url).map_err(|e| format!("Could not open your browser: {e}"))
}

/// The game's backups, listed afresh at the destination (`list_backups` may show what
/// was listed in the last few minutes).
#[tauri::command]
pub async fn refresh_backups(app: AppHandle, id: String) -> CmdResult<BackupList> {
    check_id(&id)?;
    run(&app, move |c| c.refresh_backups(&id)).await
}

// ---- v0.2 batch E: save protection ----------------------------------------------------

#[tauri::command]
pub async fn set_backup_note(app: AppHandle, id: String, backup_id: String, pinned: bool, label: String) -> CmdResult<fireplace_core::model::BackupSummary> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    check_text(&label, 200, "label")?;
    run(&app, move |c| c.set_backup_note(&id, &backup_id, pinned, &label)).await
}

#[tauri::command]
pub async fn backup_contents(app: AppHandle, id: String, backup_id: String) -> CmdResult<fireplace_core::backup::BackupContents> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    run(&app, move |c| c.backup_contents(&id, &backup_id)).await
}

#[tauri::command]
pub async fn restore_files(app: AppHandle, id: String, backup_id: String, picks: Vec<fireplace_core::backup::RestorePick>, confirmed: bool) -> CmdResult<RestoreOutcome> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    if picks.len() > 10_000 {
        return Err("Too many files chosen.".into());
    }
    for p in &picks {
        check_text(&p.path, 1024, "file")?;
    }
    run(&app, move |c| c.restore_files(&id, &backup_id, &picks, confirmed)).await
}

#[tauri::command]
pub async fn export_backup(app: AppHandle, id: String, backup_id: String, dest: String, format: fireplace_core::backup::ExportFormat) -> CmdResult<fireplace_core::backup::ExportOutcome> {
    check_id(&id)?;
    check_text(&backup_id, 300, "backup id")?;
    check_text(&dest, 1024, "folder")?;
    run(&app, move |c| c.export_backup(&id, &backup_id, &dest, format)).await
}

#[tauri::command]
pub async fn backup_changes(app: AppHandle, id: String) -> CmdResult<Vec<fireplace_core::backup::BackupChange>> {
    check_id(&id)?;
    run(&app, move |c| c.backup_changes(&id)).await
}

#[tauri::command]
pub async fn save_folder_stats(app: AppHandle, id: String) -> CmdResult<Vec<crate::app::saves::FolderStats>> {
    check_id(&id)?;
    run(&app, move |c| c.save_folder_stats(&id)).await
}

#[tauri::command]
pub async fn find_restorable_games(app: AppHandle) -> CmdResult<Vec<fireplace_core::backup::RestorableGame>> {
    run(&app, |c| c.find_restorable_games()).await
}

#[tauri::command]
pub async fn adopt_game(app: AppHandle, input: crate::app::saves::AdoptInput) -> CmdResult<Game> {
    check_text(&input.backup_key, 200, "backup folder")?;
    check_text(&input.name, 200, "name")?;
    check_text(&input.exe_path, 1024, "executable")?;
    for f in &input.folders {
        check_text(f, 1024, "folder")?;
    }
    run(&app, move |c| c.adopt_game(&input)).await
}

#[tauri::command]
pub async fn check_newer_save(app: AppHandle, id: String) -> CmdResult<Option<crate::app::saves::NewerSave>> {
    check_id(&id)?;
    run(&app, move |c| c.check_newer_save(&id)).await
}
