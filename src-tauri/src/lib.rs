//! Fireplace's desktop shell: wires the core crate to a Tauri window.

mod app;
mod art;
mod chime;
mod commands;
mod history;
mod instance;
mod launch;
mod logging;
mod overlay;
mod secrets;
mod sessions;
mod shortcuts;
mod tray;
mod updates;

use std::path::PathBuf;
use std::sync::Arc;

use fireplace_core::http::UreqClient;
use fireplace_core::paths::{self, KnownDirs};
use tauri::Manager;

use crate::app::AppCtx;

/// One request to the image protocol, answered from disk (or Steam, for an achievement
/// icon seen for the first time) on the blocking pool.
fn media_response(app: &tauri::AppHandle, request: &tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    let answer = match app.try_state::<Arc<AppCtx>>() {
        Some(ctx) => ctx.media_response(request.method().as_str(), request.uri().path(), request.uri().query()),
        // Not started yet: the image is asked for again on the next render.
        None => app::media::MediaResponse { status: 503, headers: vec![("Cache-Control", "no-store")], body: Vec::new() },
    };
    let mut response = tauri::http::Response::builder().status(answer.status);
    for (name, value) in answer.headers {
        response = response.header(name, value);
    }
    response.body(answer.body).unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

pub fn run() {
    // Before anything else: if Fireplace is already running on this data folder
    // (perhaps hidden in the notification area with a game open), ask it to show its
    // window and stop here. Two copies would fight over the library, the upload
    // queue and the running game.
    let data_dir_override = std::env::var("FIREPLACE_DATA_DIR").ok().filter(|d| paths::is_absolute(d));
    // Started from a game's shortcut. A running copy is handed the game instead.
    let play = shortcuts::play_request(std::env::args().skip(1));
    let instance = match instance::acquire(&instance::key_for(data_dir_override.as_deref()), play.as_deref()) {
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
    // A trial copy (own data folder) may be pointed at a local test manifest; see
    // `updates::ENDPOINT_OVERRIDE_VAR`. Only then, and only for that run, is plain http
    // allowed for the updater, since the test server is on 127.0.0.1. The shipped
    // configuration stays https-only, and signatures are checked as always.
    let update_endpoint = updates::endpoint_override(data_dir_override.is_some(), std::env::var(updates::ENDPOINT_OVERRIDE_VAR).ok().as_deref());
    let mut context = tauri::generate_context!();
    // Started only to play a game: Fireplace stays in the notification area while the
    // game runs (it times the session and backs the saves up), and exits once that is done.
    // The window opens only if the game cannot be started, to say why.
    if play.is_some() {
        if let Some(window) = context.config_mut().app.windows.get_mut(0) {
            window.visible = false;
        }
    }
    if update_endpoint.is_some() {
        if let Some(updater) = context.config_mut().plugins.0.get_mut("updater").and_then(|v| v.as_object_mut()) {
            updater.insert("dangerousInsecureTransportProtocol".into(), true.into());
        }
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Artwork, icons and achievement icons, as plain bytes (see `app_media.rs`).
        .register_asynchronous_uri_scheme_protocol(app::media::MEDIA_SCHEME, |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || responder.respond(media_response(&app, &request)));
        })
        .setup(move |app| {
            // FIREPLACE_DATA_DIR points the app at a different data folder (handy for trying
            // things out without touching the real library).
            // Secrets live in Windows Credential Manager, which is shared by everything this
            // Windows user runs. An overridden data folder gets its own entries there, so
            // trying things out can never touch the real app's Google sign-in.
            let trial_copy = data_dir_override.is_some();
            let (data_dir, secrets) = match data_dir_override {
                Some(dir) => {
                    let secrets = secrets::CredentialManagerStore::for_data_dir(&dir);
                    (PathBuf::from(dir), secrets)
                }
                None => (app.path().app_data_dir()?, secrets::CredentialManagerStore::standard()),
            };
            logging::init(&data_dir);
            logging::info(format!("Fireplace {} starting", app.package_info().version));
            let mut known = KnownDirs::from_env();
            // Documents can be redirected (e.g. into OneDrive); ask Windows where it really is.
            if let Ok(documents) = app.path().document_dir() {
                known.documents = Some(paths::normalize(&documents.to_string_lossy()));
            }
            let ctx = Arc::new(AppCtx::new(data_dir, known, Arc::new(UreqClient::new()), Arc::new(secrets)));
            ctx.attach(app.handle().clone());
            // A trial copy (own data folder) may shorten the wait between backups during
            // play, to see them happen: FIREPLACE_SESSION_SECONDS=60. Never the real app.
            if trial_copy {
                if let Some(secs) = std::env::var("FIREPLACE_SESSION_SECONDS").ok().and_then(|s| s.parse::<u64>().ok()).filter(|s| (10..=3600).contains(s)) {
                    ctx.set_session_timing(app::saves::SessionTiming {
                        poll: std::time::Duration::from_secs(2),
                        quiet: std::time::Duration::from_secs((secs / 2).min(60)),
                        interval: Some(std::time::Duration::from_secs(secs)),
                    });
                }
            }
            // Before anything else touches the library: undo restores that were cut
            // short, and settle play sessions that were open when the app last stopped.
            ctx.startup();
            ctx.spawn_upload_worker();
            tray::build(app.handle(), ctx.clone())?;
            // Started only to play a game: set to exit after its session, and counted as
            // work in hand, before anything (a second start, the tray) can open the window.
            let first_play = play.clone().and_then(|id| ctx.claim_play(true).map(|claim| (id, claim)));
            // A second start of the app does what the tray's "Open Fireplace" does; one
            // from a game's shortcut starts the game, and opens the window only if it
            // was not started. A play is refused once Fireplace is exiting: the start
            // that asked then waits for this copy to go and runs the game itself.
            let (handle, for_show) = (app.handle().clone(), ctx.clone());
            let (play_handle, for_play) = (app.handle().clone(), ctx.clone());
            instance.listen(
                move || tray::open_window(&handle, &for_show),
                move |id| {
                    let claim = for_play.claim_play(false)?;
                    let (handle, ctx) = (play_handle.clone(), for_play.clone());
                    Some(Box::new(move || {
                        claim.play(&id, || {}, || tray::open_window(&handle, &ctx));
                    }) as Box<dyn FnOnce() + Send>)
                },
            );
            if let Some((id, claim)) = first_play {
                let (handle, ctx) = (app.handle().clone(), ctx.clone());
                std::thread::spawn(move || {
                    claim.play(&id, || tray::set_visible(&handle, true), || tray::open_window(&handle, &ctx));
                });
            }
            // New games in watched folders, and executables gone missing: looked for once
            // at start (and again only when asked).
            let for_check = ctx.clone();
            std::thread::spawn(move || for_check.check_library());
            // Updates: checked quietly a few seconds after start and every six hours,
            // installed only when the user asks and nothing would be cut short.
            let updates = updates::Updates::new(app.handle().clone(), ctx.clone(), update_endpoint);
            ctx.set_hooks(updates.clone());
            updates.spawn_scheduler();
            app.manage(updates);
            app.manage(ctx);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Only the main window's closing means anything; the pop-up window comes and goes.
            if window.label() != "main" {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let ctx = window.state::<Arc<AppCtx>>().inner().clone();
                // A game is running, or a backup is under way: closing now would lose
                // that session's playtime and its exit backup. Stay alive out of sight
                // instead, and exit once that work is done.
                let closing_now = ctx.with_presence(|| {
                    let now = ctx.request_close();
                    if !now {
                        api.prevent_close();
                        let _ = window.hide();
                        tray::set_visible(window.app_handle(), true);
                    }
                    now
                });
                if closing_now {
                    // Closing with nothing pending. If the user had asked to "update when
                    // I'm done", this is that moment: install (it ends the process) and
                    // leave the app closed afterwards.
                    use crate::app::AppHooks;
                    let updates = window.state::<Arc<updates::Updates>>().inner().clone();
                    updates.exiting_when_idle();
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
            commands::pick_cover,
            commands::clear_cover,
            commands::search_artwork,
            commands::apply_artwork,
            commands::clear_artwork,
            commands::match_all_artwork,
            commands::list_sessions,
            commands::get_achievements,
            commands::refresh_achievements,
            commands::take_popups,
            commands::popups_done,
            commands::play_chime,
            commands::preview_popups,
            commands::launch_game,
            commands::suggest_save_folders_for_exe,
            commands::steam_app_preview,
            commands::set_launch_options,
            commands::detect_steam_app,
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
            commands::get_update_status,
            commands::check_for_updates,
            commands::install_update,
            commands::cancel_update_when_idle,
            commands::get_diagnostics,
            commands::log_client_error,
            commands::open_help_link,
            commands::refresh_backups,
            commands::set_backup_note,
            commands::backup_contents,
            commands::restore_files,
            commands::export_backup,
            commands::backup_changes,
            commands::save_folder_stats,
            commands::find_restorable_games,
            commands::adopt_game,
            commands::check_newer_save,
            commands::use_spotted_save,
            commands::dismiss_spotted,
            commands::create_shortcut,
            commands::check_library,
            commands::dismiss_library_finding,
        ])
        .run(context)
        .expect("error while running Fireplace");
}
