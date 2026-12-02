#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // hide the console window on Windows in release builds

use eframe::egui;

mod app;
mod audio;
mod persistence;
mod state;
mod timer;
mod tray;
mod ui;

fn main() -> eframe::Result<()> {
    let mut options = eframe::NativeOptions {
        centered: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("Pomowork")
            .with_inner_size(ui::window_inner_size())
            .with_min_inner_size([340.0, 460.0]),
        ..Default::default()
    };

    // winit cannot hide a window on native Wayland, so close-to-tray needs the
    // X11 (XWayland) backend there. Only switch when a tray host exists and
    // XWayland is actually available.
    #[cfg(target_os = "linux")]
    {
        use winit::platform::x11::EventLoopBuilderExtX11;
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            && std::env::var_os("DISPLAY").is_some()
            && tray::tray_host_available()
        {
            options.event_loop_builder = Some(Box::new(|builder| {
                builder.with_x11();
            }));
        }
    }

    eframe::run_native(
        "Pomowork",
        options,
        Box::new(|cc| {
            let mut app = app::PomoworkApp::new(persistence::load_state());
            app.init_tray(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}
