//! The system tray (Phase 4 M5): the media controls again, and the window's way
//! back once closing it only hides it.
//!
//! Play/pause, next and previous emit the very `media-control` event the media
//! keys and the OS flyout do (tasks/phase-4.md decision 34), so the frontend's
//! one handler answers all three. The tooltip and the play/pause label are kept
//! current from the now-playing calls `media.rs` already receives every second.
//! A left click shows or hides the window; Quit is the one way out now that the
//! close button hides (decision 35).

use std::sync::{Arc, Mutex};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::media::{Control, CONTROL_EVENT};

/// Asks the frontend to enter or leave the mini-player (decision 36). The
/// frontend owns the mode, since it owns what the window draws.
pub const MINI_EVENT: &str = "mini-player";

/// What the tray shows that changes: kept so the now-playing calls can update it.
pub struct Tray {
    icon: TrayIcon<Wry>,
    toggle: MenuItem<Wry>,
    /// The last tooltip and label set, so a once-a-second call that changes
    /// nothing costs nothing.
    shown: Mutex<(String, bool)>,
}

/// Builds the tray. `quit` stops what must be stopped before the process exits
/// (the visualizer's redraw thread) and exits.
pub fn build(app: &AppHandle, quit: Arc<dyn Fn() + Send + Sync>) -> tauri::Result<Tray> {
    let toggle = MenuItem::with_id(app, "toggle", "Play", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "Next track", true, None::<&str>)?;
    let previous = MenuItem::with_id(app, "previous", "Previous track", true, None::<&str>)?;
    let mini = MenuItem::with_id(app, "mini", "Mini player", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "Show / hide Latent Player", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &toggle,
            &next,
            &previous,
            &PredefinedMenuItem::separator(app)?,
            &mini,
            &show,
            &PredefinedMenuItem::separator(app)?,
            &exit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Latent Player")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "toggle" => control(app, Control::Toggle),
            "next" => control(app, Control::Next),
            "previous" => control(app, Control::Previous),
            "mini" => {
                show_main(app);
                let _ = app.emit(MINI_EVENT, ());
            }
            "show" => toggle_main(app),
            "quit" => quit(),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let icon = builder.build(app)?;
    Ok(Tray {
        icon,
        toggle,
        shown: Mutex::new((String::new(), false)),
    })
}

fn control(app: &AppHandle, control: Control) {
    let _ = app.emit(CONTROL_EVENT, control);
}

/// Brings the main window back, from hidden or minimised.
pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false) {
        let _ = window.hide();
    } else {
        show_main(app);
    }
}

impl Tray {
    /// The track's name for the tooltip, `None` when nothing is playing.
    pub fn set_track(&self, title: Option<&str>, artist: Option<&str>) {
        let tooltip = match (title, artist.filter(|a| !a.is_empty())) {
            (Some(title), Some(artist)) => format!("{title} \u{2014} {artist}"),
            (Some(title), None) => title.to_string(),
            (None, _) => "Latent Player".to_string(),
        };
        let changed = {
            let mut shown = self.shown.lock().unwrap();
            let changed = shown.0 != tooltip;
            shown.0.clone_from(&tooltip);
            changed
        };
        // Never under the lock. Tauri runs a tray or menu change on the main
        // thread and *waits* for it, so a thread holding `shown` here while the
        // main thread waits on `shown` in `set_playing` is a deadlock -- the
        // window froze at the start of a track, when the tooltip (from the
        // now-playing worker) and the label (from the main thread) change at
        // the same moment, while the audio, on its own thread, played on.
        if changed {
            let _ = self.icon.set_tooltip(Some(&tooltip));
        }
    }

    pub fn set_playing(&self, playing: bool) {
        let changed = {
            let mut shown = self.shown.lock().unwrap();
            let changed = shown.1 != playing || shown.0.is_empty();
            shown.1 = playing;
            changed
        };
        // Not under the lock, for the reason in `set_track`.
        if changed {
            let _ = self.toggle.set_text(if playing { "Pause" } else { "Play" });
        }
    }
}
