//! Fireplace's desktop shell: wires the core crate to a Tauri window.

mod app;
mod art;
mod commands;
mod history;
mod instance;
mod launch;
mod secrets;
mod sessions;
mod tray;

use std::path::PathBuf;
use std::sync::Arc;

use fireplace_core::http::UreqClient;
use fireplace_core::paths::{self, KnownDirs};
use tauri::Manager;

use crate::app::AppCtx;

pub fn run() {
    // Before anything else: if Fireplace is already running on this data folder
    // (perhaps hidden in the notification area with a game open), ask it to show its
    // window and stop here. Two copies would fight over the library, the upload
    // queue and the running game.
    let data_dir_override = std::env::var("FIREPLACE_DATA_DIR").ok().filter(|d| paths::is_absolute(d));
    let instance = match instance::acquire(&instance::key_for(data_dir_override.as_deref())) {
        instance::Acquired::First(instance) => instance,
        instance::Acquired::AlreadyRunning => return,
        instance::Acquired::Blocked(why) => {
            // No window of our own exists yet: a plain Windows message box.
            use windows::core::PCWSTR;
            use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
            let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
            let (text, title) = (wide(&why), wide("Fireplace"));
            // SAFETY: both strings are NUL-terminated and outlive the call.
            unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONINFORMATION) };
            return;
        }
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            // FIREPLACE_DATA_DIR points the app at a different data folder (handy for trying
            // things out without touching the real library).
            // Secrets live in Windows Credential Manager, which is shared by everything this
            // Windows user runs. An overridden data folder gets its own entries there, so
            // trying things out can never touch the real app's Google sign-in.
            let (data_dir, secrets) = match data_dir_override {
                Some(dir) => {
                    let secrets = secrets::CredentialManagerStore::for_data_dir(&dir);
                    (PathBuf::from(dir), secrets)
                }
                None => (app.path().app_data_dir()?, secrets::CredentialManagerStore::standard()),
            };
            let mut known = KnownDirs::from_env();
            // Documents can be redirected (e.g. into OneDrive); ask Windows where it really is.
            if let Ok(documents) = app.path().document_dir() {
                known.documents = Some(paths::normalize(&documents.to_string_lossy()));
            }
            let ctx = Arc::new(AppCtx::new(data_dir, known, Arc::new(UreqClient::new()), Arc::new(secrets)));
            ctx.attach(app.handle().clone());
            // Before anything else touches the library: undo restores that were cut
            // short, and settle play sessions that were open when the app last stopped.
            ctx.startup();
            ctx.spawn_upload_worker();
            tray::build(app.handle(), ctx.clone())?;
            // A second start of the app does what the tray's "Open Fireplace" does.
            let (handle, for_show) = (app.handle().clone(), ctx.clone());
            instance.listen(move || tray::open_window(&handle, &for_show));
            app.manage(ctx);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let ctx = window.state::<Arc<AppCtx>>().inner().clone();
                // A game is running, or a backup is under way: closing now would lose
                // that session's playtime and its exit backup. Stay alive out of sight
                // instead, and exit once that work is done.
                if !ctx.request_close() {
                    api.prevent_close();
                    let _ = window.hide();
                    tray::set_visible(window.app_handle(), true);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::pick_exe,
            commands::pick_folder,
            commands::default_name_for_exe,
            commands::add_game,
            commands::update_game,
            commands::remove_game,
            commands::scan_folder,
            commands::suggest_save_folders,
            commands::get_cover,
            commands::pick_cover,
            commands::clear_cover,
            commands::search_artwork,
            commands::apply_artwork,
            commands::clear_artwork,
            commands::get_art,
            commands::match_all_artwork,
            commands::list_sessions,
            commands::get_achievements,
            commands::refresh_achievements,
            commands::get_achievement_icon,
            commands::launch_game,
            commands::stop_game,
            commands::set_favorite,
            commands::dismiss_notice,
            commands::abandon_interrupted_restore,
            commands::open_game_folder,
            commands::open_save_folder,
            commands::backup_now,
            commands::list_backups,
            commands::restore_backup,
            commands::delete_backup,
            commands::retry_uploads,
            commands::update_settings,
            commands::set_drive_secret,
            commands::connect_drive,
            commands::cancel_connect_drive,
            commands::disconnect_drive,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Fireplace");
}
