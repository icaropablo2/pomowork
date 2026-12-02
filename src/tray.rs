use crate::timer::{format_countdown, format_stopwatch};
use eframe::egui;
use std::sync::mpsc::{self, Receiver};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
};

/// Size of the icon handed to the system tray, in pixels.
pub(crate) const ICON_SIZE: u32 = 32;

pub(crate) const SHOW_LABEL: &str = "Show Pomowork";
pub(crate) const HIDE_LABEL: &str = "Hide to tray";
pub(crate) const QUIT_LABEL: &str = "Quit Pomowork";

/// An action requested from the system tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayAction {
    Show,
    Hide,
    Quit,
}

/// Closing the window hides it to the tray only when there is a tray to
/// restore it from, the platform can hide the window, and the user did not
/// explicitly ask to quit.
pub(crate) fn hide_on_close(tray_available: bool, quitting: bool, can_hide: bool) -> bool {
    tray_available && can_hide && !quitting
}

/// Whether this window backend supports hiding and showing the window again.
/// winit cannot hide windows on native Wayland, so `main` forces the X11
/// (XWayland) backend whenever a Wayland session also has a DISPLAY.
pub(crate) fn window_can_hide() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("DISPLAY").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Whether the desktop currently has a system tray host that can show and
/// restore this app. On Linux the StatusNotifierWatcher is owned by the panel
/// or shell; without it, hiding the window would strand the app.
pub(crate) fn tray_host_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        zbus::blocking::Connection::session().is_ok_and(|connection| {
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "NameHasOwner",
                    &("org.kde.StatusNotifierWatcher",),
                )
                .ok()
                .and_then(|reply| reply.body().deserialize::<bool>().ok())
                .unwrap_or(false)
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// The tooltip shown when the pointer hovers the tray icon. It carries the
/// stopwatch total and the time left in the current pomodoro session.
pub(crate) fn tooltip_text(
    worked_secs: f64,
    remaining_secs: f64,
    mode_label: &str,
    session_done: bool,
) -> String {
    let worked = format_stopwatch(worked_secs);
    if session_done {
        format!("Pomowork\nWorked {worked}\n{mode_label} ready")
    } else {
        let remaining = format_countdown(remaining_secs.max(0.0));
        format!("Pomowork\nWorked {worked}\n{mode_label} {remaining} left")
    }
}

/// Record `next` as the latest tooltip, returning it only when it differs from
/// the previous one so the tray is not spammed with unchanged updates.
fn tooltip_update<'a>(last: &mut String, next: &'a str) -> Option<&'a str> {
    if last == next {
        return None;
    }
    last.clear();
    last.push_str(next);
    Some(next)
}

/// The system tray icon, its menu, and the actions it has queued up.
pub(crate) struct Tray {
    // Dropping the icon removes it from the tray, so it must outlive the app.
    _icon: TrayIcon,
    actions: Receiver<TrayAction>,
    last_tooltip: String,
}

impl Tray {
    /// Build the tray icon. Returns `None` when the platform has no usable
    /// tray, in which case closing the window keeps its normal behavior.
    pub(crate) fn new(ctx: &egui::Context) -> Option<Self> {
        if !tray_host_available() {
            return None;
        }

        let menu = Menu::new();
        let show = MenuItem::new(SHOW_LABEL, true, None);
        let hide = MenuItem::new(HIDE_LABEL, true, None);
        let separator = PredefinedMenuItem::separator();
        let quit = MenuItem::new(QUIT_LABEL, true, None);
        menu.append_items(&[&show, &hide, &separator, &quit]).ok()?;

        let icon = tray_icon::Icon::from_rgba(icon_rgba(ICON_SIZE), ICON_SIZE, ICON_SIZE).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Pomowork")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            // Left click restores the window; the menu opens on right click.
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let (tx, actions) = mpsc::channel();

        let show_id = show.id().clone();
        let hide_id = hide.id().clone();
        let quit_id = quit.id().clone();
        let menu_tx = tx.clone();
        let menu_ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if let Some(action) = menu_action(event.id(), &show_id, &hide_id, &quit_id) {
                let _ = menu_tx.send(action);
                menu_ctx.request_repaint();
            }
        })));

        let tray_id = icon.id().clone();
        let icon_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let Some(action) = icon_action(&event, &tray_id) {
                let _ = tx.send(action);
                icon_ctx.request_repaint();
            }
        }));

        Some(Self {
            _icon: icon,
            actions,
            last_tooltip: String::new(),
        })
    }

    /// Take every action queued since the last call.
    pub(crate) fn poll(&self) -> Vec<TrayAction> {
        drain_actions(&self.actions)
    }

    /// Update the hover tooltip, skipping redundant writes to the tray.
    pub(crate) fn set_tooltip(&mut self, text: &str) {
        if let Some(text) = tooltip_update(&mut self.last_tooltip, text) {
            let _ = self._icon.set_tooltip(Some(text));
        }
    }
}

fn menu_action(
    id: &MenuId,
    show_id: &MenuId,
    hide_id: &MenuId,
    quit_id: &MenuId,
) -> Option<TrayAction> {
    if id == show_id {
        Some(TrayAction::Show)
    } else if id == hide_id {
        Some(TrayAction::Hide)
    } else if id == quit_id {
        Some(TrayAction::Quit)
    } else {
        None
    }
}

fn icon_action(event: &TrayIconEvent, tray_id: &TrayIconId) -> Option<TrayAction> {
    match event {
        TrayIconEvent::Click {
            id,
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
        | TrayIconEvent::DoubleClick {
            id,
            button: MouseButton::Left,
            ..
        } if id == tray_id => Some(TrayAction::Show),
        _ => None,
    }
}

fn drain_actions(actions: &Receiver<TrayAction>) -> Vec<TrayAction> {
    let mut drained = Vec::new();
    while let Ok(action) = actions.try_recv() {
        drained.push(action);
    }
    drained
}

/// Draw a small tomato: a red body with a green stem and leaves.
pub(crate) fn icon_rgba(size: u32) -> Vec<u8> {
    let mut pixels = vec![0; (size * size * 4) as usize];
    if size == 0 {
        return pixels;
    }

    const SAMPLES: u32 = 4;
    let sample_count = (SAMPLES * SAMPLES) as f32;
    for y in 0..size {
        for x in 0..size {
            let mut color = [0.0f32; 3];
            let mut alpha = 0.0f32;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let py = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    if let Some([r, g, b, a]) = tomato_sample(px, py) {
                        color[0] += r * a;
                        color[1] += g * a;
                        color[2] += b * a;
                        alpha += a;
                    }
                }
            }

            let offset = ((y * size + x) * 4) as usize;
            if alpha > 0.0 {
                pixels[offset] = (color[0] / alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[offset + 1] = (color[1] / alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[offset + 2] = (color[2] / alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[offset + 3] = (alpha / sample_count * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    pixels
}

fn tomato_sample(x: f32, y: f32) -> Option<[f32; 4]> {
    let leaves = ellipse(x, y, 0.5, 0.2, 0.05, 0.09)
        || ellipse(x, y, 0.36, 0.26, 0.13, 0.05)
        || ellipse(x, y, 0.64, 0.26, 0.13, 0.05);
    if leaves {
        return Some([0.33, 0.62, 0.24, 1.0]);
    }

    let distance = ((x - 0.5).powi(2) + (y - 0.56).powi(2)).sqrt();
    if distance > 0.36 {
        return None;
    }

    // Darken towards the rim so the body reads as a sphere.
    let edge = (distance / 0.36).clamp(0.0, 1.0);
    let shade = 0.72 + 0.28 * (1.0 - edge * edge);
    // Soft highlight towards the upper left.
    let highlight_distance = ((x - 0.38).powi(2) + (y - 0.43).powi(2)).sqrt();
    let highlight = (1.0 - (highlight_distance / 0.16).clamp(0.0, 1.0)) * 0.4;

    Some([
        (0.88 * shade + highlight).clamp(0.0, 1.0),
        (0.30 * shade + highlight * 0.78).clamp(0.0, 1.0),
        (0.24 * shade + highlight * 0.7).clamp(0.0, 1.0),
        1.0,
    ])
}

fn ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> bool {
    ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tray_icon::{Rect, TrayIconEvent, TrayIconId};

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * size + x) * 4) as usize;
        [
            rgba[offset],
            rgba[offset + 1],
            rgba[offset + 2],
            rgba[offset + 3],
        ]
    }

    #[test]
    fn closing_hides_to_the_tray_only_when_available_supported_and_not_quitting() {
        assert!(hide_on_close(true, false, true));
        assert!(!hide_on_close(true, true, true));
        assert!(!hide_on_close(false, false, true));
        assert!(!hide_on_close(true, false, false));
        assert!(!hide_on_close(false, true, false));
    }

    #[test]
    fn icon_has_four_bytes_per_pixel() {
        assert_eq!(
            icon_rgba(ICON_SIZE).len(),
            (ICON_SIZE * ICON_SIZE * 4) as usize
        );
        assert_eq!(icon_rgba(16).len(), 16 * 16 * 4);
    }

    #[test]
    fn empty_icon_size_produces_no_pixels() {
        assert!(icon_rgba(0).is_empty());
    }

    #[test]
    fn icon_corners_are_transparent() {
        let icon = icon_rgba(ICON_SIZE);

        assert_eq!(pixel(&icon, ICON_SIZE, 0, 0)[3], 0);
        assert_eq!(pixel(&icon, ICON_SIZE, ICON_SIZE - 1, 0)[3], 0);
        assert_eq!(pixel(&icon, ICON_SIZE, 0, ICON_SIZE - 1)[3], 0);
    }

    #[test]
    fn icon_center_looks_like_a_red_tomato() {
        let icon = icon_rgba(ICON_SIZE);
        let [r, g, b, a] = pixel(&icon, ICON_SIZE, ICON_SIZE / 2, ICON_SIZE * 5 / 8);

        assert_eq!(a, 255);
        assert!(r > 140, "red channel was {r}");
        assert!(g < 120, "green channel was {g}");
        assert!(b < 110, "blue channel was {b}");
    }

    #[test]
    fn icon_has_a_green_stem_on_top() {
        let icon = icon_rgba(ICON_SIZE);
        let [r, g, _, a] = pixel(&icon, ICON_SIZE, ICON_SIZE / 2, ICON_SIZE / 5);

        assert_eq!(a, 255);
        assert!(g > r, "stem was not green: r={r}, g={g}");
    }

    #[test]
    fn menu_ids_map_to_tray_actions() {
        let show = MenuId::new("show");
        let hide = MenuId::new("hide");
        let quit = MenuId::new("quit");
        let other = MenuId::new("other");

        assert_eq!(
            menu_action(&show, &show, &hide, &quit),
            Some(TrayAction::Show)
        );
        assert_eq!(
            menu_action(&hide, &show, &hide, &quit),
            Some(TrayAction::Hide)
        );
        assert_eq!(
            menu_action(&quit, &show, &hide, &quit),
            Some(TrayAction::Quit)
        );
        assert_eq!(menu_action(&other, &show, &hide, &quit), None);
    }

    #[test]
    fn left_clicking_the_icon_shows_the_window() {
        let id = TrayIconId::new("pomowork");
        let event = TrayIconEvent::Click {
            id: id.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
        };

        assert_eq!(icon_action(&event, &id), Some(TrayAction::Show));
    }

    #[test]
    fn other_tray_clicks_are_ignored() {
        let id = TrayIconId::new("pomowork");
        let other = TrayIconId::new("something-else");
        let right_click = TrayIconEvent::Click {
            id: id.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button: MouseButton::Right,
            button_state: MouseButtonState::Up,
        };
        let other_icon_click = TrayIconEvent::Click {
            id: other.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
        };

        assert_eq!(icon_action(&right_click, &id), None);
        assert_eq!(icon_action(&other_icon_click, &id), None);
    }

    #[test]
    fn draining_actions_returns_them_in_order() {
        let (tx, rx) = mpsc::channel();
        tx.send(TrayAction::Show).unwrap();
        tx.send(TrayAction::Quit).unwrap();

        assert_eq!(drain_actions(&rx), vec![TrayAction::Show, TrayAction::Quit]);
        assert!(drain_actions(&rx).is_empty());
    }

    #[test]
    fn tooltip_shows_total_worked_and_remaining_session_time() {
        assert_eq!(
            tooltip_text(3_723.0, 750.4, "Pomodoro", false),
            "Pomowork\nWorked 01:02:03\nPomodoro 12:31 left"
        );
    }

    #[test]
    fn tooltip_clamps_a_finished_session_to_zero() {
        assert_eq!(
            tooltip_text(60.0, -4.0, "Long Break", false),
            "Pomowork\nWorked 00:01:00\nLong Break 00:00 left"
        );
    }

    #[test]
    fn tooltip_announces_a_completed_session() {
        assert_eq!(
            tooltip_text(60.0, 300.0, "Short Break", true),
            "Pomowork\nWorked 00:01:00\nShort Break ready"
        );
    }

    #[test]
    fn tooltip_updates_are_only_returned_when_the_text_changes() {
        let mut last = String::new();

        assert_eq!(
            tooltip_update(&mut last, "Pomowork\nWorked 00:00:01"),
            Some("Pomowork\nWorked 00:00:01")
        );
        assert_eq!(tooltip_update(&mut last, "Pomowork\nWorked 00:00:01"), None);
        assert_eq!(
            tooltip_update(&mut last, "Pomowork\nWorked 00:00:02"),
            Some("Pomowork\nWorked 00:00:02")
        );
        assert_eq!(last, "Pomowork\nWorked 00:00:02");
    }
}
