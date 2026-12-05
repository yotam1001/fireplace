//! The notification-area icon that keeps Fireplace reachable while its window is
//! hidden. It only appears when the window was closed with a game still running (or a
//! backup under way), so that the play session and its exit backup are not lost.

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::app::AppCtx;

const TRAY_ID: &str = "main";

/// Show or hide the icon as `ctx` wants it now. Queued for the main thread, never waited
/// for: from another thread the tray waits for the main thread, which may be waiting for
/// a lock the caller holds. The queued step reads the wanted state when it runs, so
/// steps that run in any order still leave the icon as last decided. Call with no lock
/// held (on the main thread it runs at once).
pub fn sync(app: &AppHandle, ctx: &Arc<AppCtx>) {
    let (handle, ctx) = (app.clone(), Arc::clone(ctx));
    let _ = app.run_on_main_thread(move || {
        if let Some(tray) = handle.tray_by_id(TRAY_ID) {
            let _ = tray.set_visible(ctx.tray_wanted());
        }
    });
}

/// Bring the window back: used by the tray icon and by a second start of the app.
pub fn open_window(app: &AppHandle, ctx: &Arc<AppCtx>) {
    // Opening the window again means "stay": do not exit when the game ends.
    ctx.reopen();
    sync(app, ctx);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    ctx.emit();
}

fn quit(app: &AppHandle, ctx: Arc<AppCtx>) {
    if ctx.begin_exit() {
        app.exit(0);
        return;
    }
    match ctx.pending_work() {
        None => quit(app, ctx),
        // Quitting now is allowed, but only knowingly.
        Some(pending) => {
            let app_for_answer = app.clone();
            app.dialog()
                .message(format!(
                    "{pending}\n\nIf you quit now, Fireplace stops following it. The play time recorded so far is kept, and the saves are backed up the next time Fireplace starts."
                ))
                .title("Quit Fireplace?")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("Quit anyway".into(), "Keep running".into()))
                .show(move |quit_anyway| {
                    if quit_anyway {
                        ctx.quit_anyway();
                        app_for_answer.exit(0);
                    }
                });
        }
    }
}

pub fn build(app: &AppHandle, ctx: Arc<AppCtx>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Fireplace", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit_item])?;
    let (for_menu, for_click) = (ctx.clone(), ctx);
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Fireplace is still running: a game is open or a backup is under way")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => open_window(app, &for_menu),
            "quit" => quit(app, for_menu.clone()),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                open_window(tray.app_handle(), &for_click);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    let tray = tray.build(app)?;
    // Hidden until the window is closed with work still pending.
    tray.set_visible(false)?;
    Ok(())
}
