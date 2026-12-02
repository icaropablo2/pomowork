use crate::audio::{AudioDirector, AudioPlayer};
use crate::persistence::{save_state, SAVE_INTERVAL_MS};
use crate::state::{AppState, PomodoroMode};
use crate::timer::{format_countdown, format_stopwatch, now_millis, POMODOROS_PER_LONG_BREAK};
use crate::tray::{self, Tray, TrayAction};
use crate::ui::*;
use eframe::egui::{self, Color32, RichText, ViewportCommand};
use std::time::Duration;

pub(crate) struct PomoworkApp {
    state: AppState,
    last_saved: u128,
    applied_window_level: bool,
    todo_input: String,
    editing_todo: Option<usize>,
    edit_input: String,
    edit_focus_pending: bool,
    audio: AudioPlayer,
    audio_director: AudioDirector,
    tray: Option<Tray>,
    quitting: bool,
    hidden: bool,
}

impl PomoworkApp {
    pub(crate) fn new(state: AppState) -> Self {
        Self {
            state,
            last_saved: 0,
            applied_window_level: false,
            todo_input: String::new(),
            editing_todo: None,
            edit_input: String::new(),
            edit_focus_pending: false,
            audio: AudioPlayer::new(),
            audio_director: AudioDirector::default(),
            tray: None,
            quitting: false,
            hidden: false,
        }
    }

    /// Create the system tray icon. Called once from the eframe creation
    /// callback, where an egui context exists. Tests keep the tray absent.
    pub(crate) fn init_tray(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            self.tray = Tray::new(ctx);
        }
    }

    fn submit_todo(&mut self, now: u128) {
        let text = std::mem::take(&mut self.todo_input);
        if self.state.add_todo(&text) {
            self.save(now);
        }
    }

    fn begin_edit_todo(&mut self, index: usize) {
        let Some(item) = self.state.todos.get(index) else {
            return;
        };
        self.edit_input = item.text.clone();
        self.editing_todo = Some(index);
        self.edit_focus_pending = true;
    }

    fn save_edit_todo(&mut self, now: u128) {
        let Some(index) = self.editing_todo else {
            return;
        };
        if self.state.edit_todo(index, &self.edit_input) {
            self.save(now);
            self.cancel_edit_todo();
        } else if index >= self.state.todos.len() {
            self.cancel_edit_todo();
        }
    }

    fn cancel_edit_todo(&mut self) {
        self.editing_todo = None;
        self.edit_input.clear();
        self.edit_focus_pending = false;
    }

    fn remove_todo(&mut self, index: usize, now: u128) {
        if self.state.remove_todo(index) {
            self.cancel_edit_todo();
            self.save(now);
        }
    }

    fn toggle_pomodoro(&mut self, now: u128) {
        self.state.toggle_pomodoro(now);
        self.save(now);
    }

    fn save(&mut self, now: u128) {
        save_state(&self.state);
        self.last_saved = now;
    }

    fn maybe_complete_session(&mut self, now: u128) -> bool {
        let mode_seconds = self.state.pomodoro_mode.seconds();
        if self.state.pomodoro.running && self.state.pomodoro.elapsed(now) >= mode_seconds {
            self.state.complete_session();
            return true;
        }
        false
    }

    fn tray_tooltip(&self, now: u128) -> String {
        let remaining = self.state.pomodoro_mode.seconds() - self.state.pomodoro.elapsed(now);
        tray::tooltip_text(
            self.state.stopwatch.elapsed(now),
            remaining,
            self.state.pomodoro_mode.label(),
            self.state.pomodoro_done,
        )
    }

    fn update_tray_tooltip(&mut self, now: u128) {
        let text = self.tray_tooltip(now);
        if let Some(tray) = self.tray.as_mut() {
            tray.set_tooltip(&text);
        }
    }

    fn sync_audio(&mut self, session_completed: bool) {
        let mut commands = Vec::new();
        self.audio_director
            .sync(&self.state, session_completed, &mut commands);
        for command in commands {
            self.audio.apply(command);
        }
    }

    fn toggle_always_on_top(&mut self, ctx: &egui::Context, now: u128) {
        self.state.always_on_top = !self.state.always_on_top;
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(window_level(
            self.state.always_on_top,
        )));
        self.save(now);
    }

    fn poll_tray(&mut self, ctx: &egui::Context, now: u128) {
        let actions = self.tray.as_ref().map(Tray::poll).unwrap_or_default();
        for action in actions {
            self.handle_tray_action(ctx, action, now);
        }
    }

    pub(crate) fn handle_tray_action(
        &mut self,
        ctx: &egui::Context,
        action: TrayAction,
        now: u128,
    ) {
        match action {
            TrayAction::Show => self.show_window(ctx),
            TrayAction::Hide => self.hide_window(ctx, now),
            TrayAction::Quit => self.request_quit(ctx),
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    pub(crate) fn hide_window(&mut self, ctx: &egui::Context, now: u128) {
        self.hidden = true;
        self.save(now);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn request_quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn config_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, now: u128) {
        if ui
            .checkbox(&mut self.state.sound_enabled, "Sounds")
            .on_hover_text("Brown noise during work sessions, alarm when a session ends")
            .changed()
        {
            self.save(now);
        }
        if ui
            .button(pin_button_label(self.state.always_on_top))
            .clicked()
        {
            self.toggle_always_on_top(ctx, now);
        }
        ui.separator();
        if ui.button("Delete all to-dos").clicked() {
            self.state.clear_todos();
            self.cancel_edit_todo();
            self.save(now);
            ui.close();
        }
        if self.tray.is_some() {
            ui.separator();
            if tray::window_can_hide() && ui.button("Hide to tray").clicked() {
                self.hide_window(ctx, now);
                ui.close();
            }
            if ui.button("Quit Pomowork").clicked() {
                self.request_quit(ctx);
            }
        }
    }
}

impl eframe::App for PomoworkApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = now_millis();

        if !self.applied_window_level {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(window_level(
                self.state.always_on_top,
            )));
            self.applied_window_level = true;
        }

        self.poll_tray(ctx, now);

        // Closing the window sends it to the tray instead of exiting, so the
        // timers keep running. An explicit Quit lets the close through.
        if ctx.input(|i| i.viewport().close_requested())
            && tray::hide_on_close(self.tray.is_some(), self.quitting, tray::window_can_hide())
            && tray::tray_host_available()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !self.hidden {
                self.hide_window(ctx, now);
            }
        }

        // Finish the session once the selected mode's duration has elapsed.
        let session_completed = self.maybe_complete_session(now);
        if session_completed {
            self.save(now);
        }
        self.sync_audio(session_completed);
        self.update_tray_tooltip(now);

        // Repaint while a timer is running so the digits keep ticking.
        if self.state.stopwatch.running || self.state.pomodoro.running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        // Crash-safe persistence in addition to the save on exit.
        if now.saturating_sub(self.last_saved) >= SAVE_INTERVAL_MS {
            self.save(now);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = now_millis();
        let ctx = ui.ctx().clone();

        egui::CentralPanel::default().show(ui, |ui| {
            let window = ui.max_rect();
            let mut content = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(todo_content_rect(window))
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(&mut content, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(10.0);
                        ui.label(RichText::new("POMOWORK").size(20.0).strong());
                        ui.add_space(12.0);

                        // ---- Stopwatch (top) ----
                        ui.vertical_centered(|ui| {
                            ui.set_min_width(330.0);
                            ui.label(RichText::new("TOTAL WORKED TODAY").size(13.0).weak());
                            ui.add_space(4.0);
                            let elapsed = self.state.stopwatch.elapsed(now);
                            ui.label(
                                RichText::new(format_stopwatch(elapsed))
                                    .monospace()
                                    .size(38.0)
                                    .strong(),
                            );
                            ui.add_space(8.0);
                            let show_reset = self.state.stopwatch.is_paused();
                            centered_buttons(
                                ui,
                                if show_reset { 2 } else { 1 },
                                BUTTON_WIDTH,
                                |ui| {
                                    let toggle = if self.state.stopwatch.running {
                                        "Pause"
                                    } else {
                                        "Start"
                                    };
                                    if ui
                                        .add(
                                            egui::Button::new(toggle)
                                                .min_size(egui::vec2(BUTTON_WIDTH, 0.0)),
                                        )
                                        .clicked()
                                    {
                                        self.state.stopwatch.toggle(now);
                                        self.save(now);
                                    }
                                    if show_reset
                                        && ui
                                            .add(
                                                egui::Button::new("Reset")
                                                    .min_size(egui::vec2(BUTTON_WIDTH, 0.0)),
                                            )
                                            .clicked()
                                    {
                                        self.state.stopwatch.reset();
                                        self.save(now);
                                    }
                                },
                            );
                        });

                        ui.add_space(18.0);

                        // ---- Pomodoro (below) ----
                        ui.vertical_centered(|ui| {
                            let side = pomodoro_panel_side(ui.available_width());
                            let active_fill = ui.visuals().selection.bg_fill;
                            egui::Frame::new()
                                .fill(Color32::from_rgb(18, 18, 22))
                                .inner_margin(POMODORO_PANEL_MARGIN)
                                .corner_radius(12.0)
                                .show(ui, |ui| {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(side, side),
                                        egui::Layout::top_down(egui::Align::Center),
                                        |ui| {
                                            ui.add_space(pomodoro_top_space(side));
                                            centered_buttons(
                                                ui,
                                                PomodoroMode::ALL.len(),
                                                MODE_BUTTON_WIDTH,
                                                |ui| {
                                                    for mode in PomodoroMode::ALL {
                                                        let selected =
                                                            self.state.pomodoro_mode == mode;
                                                        if ui
                                                            .add(
                                                                egui::Button::new(mode.label())
                                                                    .selected(selected)
                                                                    .min_size(egui::vec2(
                                                                        MODE_BUTTON_WIDTH,
                                                                        0.0,
                                                                    )),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.state.select_pomodoro_mode(mode);
                                                            self.save(now);
                                                        }
                                                    }
                                                },
                                            );
                                            egui::Frame::new()
                                                .inner_margin(timer_group_margin())
                                                .show(ui, |ui| {
                                                    ui.vertical_centered(|ui| {
                                                        let mode = self.state.pomodoro_mode;
                                                        let remaining = (mode.seconds()
                                                            - self.state.pomodoro.elapsed(now))
                                                        .max(0.0);
                                                        let color = if self.state.pomodoro_done {
                                                            Color32::from_rgb(255, 120, 120)
                                                        } else if self.state.pomodoro.running {
                                                            Color32::from_rgb(120, 220, 160)
                                                        } else {
                                                            Color32::from_gray(230)
                                                        };
                                                        ui.label(
                                                            RichText::new(format_countdown(
                                                                remaining,
                                                            ))
                                                            .monospace()
                                                            .size(44.0)
                                                            .strong()
                                                            .color(color),
                                                        );
                                                        ui.add_space(4.0);
                                                        if self.state.pomodoro_done {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{} ready · press Start",
                                                                    mode.label()
                                                                ))
                                                                .size(14.0)
                                                                .color(Color32::from_rgb(
                                                                    255, 120, 120,
                                                                )),
                                                            );
                                                        } else {
                                                            progress_indicator(
                                                                ui,
                                                                self.state.completed_pomodoros,
                                                                POMODOROS_PER_LONG_BREAK,
                                                            );
                                                        }
                                                    });
                                                });
                                            let button_size = start_button_size();
                                            centered_buttons(ui, 1, button_size.x, |ui| {
                                                let toggle = if self.state.pomodoro.running {
                                                    "Pause"
                                                } else {
                                                    "Start"
                                                };
                                                if ui
                                                    .add(
                                                        egui::Button::new(toggle)
                                                            .fill(active_fill)
                                                            .min_size(button_size),
                                                    )
                                                    .clicked()
                                                {
                                                    self.toggle_pomodoro(now);
                                                }
                                            });
                                        },
                                    );
                                });
                        });

                        // ---- To-do list ----
                        ui.add_space(18.0);
                        let todo_width = todo_section_width(ui.available_width());
                        let todo_height = ui.available_height().max(0.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(todo_width, todo_height),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.label(RichText::new("TO-DO LIST").size(13.0).weak());
                                ui.add_space(4.0);
                                unassociated_pomodoros_indicator(
                                    ui,
                                    self.state.unassociated_pomodoros,
                                );
                                let focused = self.state.focused_todo;
                                let editing_todo = self.editing_todo;
                                let request_edit_focus = self.edit_focus_pending;
                                let mut toggled = None;
                                let mut removed = None;
                                let mut focus_toggled = None;
                                let mut edit_requested = None;
                                let mut save_edit = false;
                                let mut cancel_edit = false;
                                if self.state.todos.is_empty() {
                                    ui.label(RichText::new("Nothing to do yet").weak().italics());
                                } else {
                                    todo_list_scroll_area(ui.available_height()).show(ui, |ui| {
                                        for (index, item) in self.state.todos.iter().enumerate() {
                                            if editing_todo == Some(index) {
                                                let response = todo_edit_row(
                                                    ui,
                                                    item,
                                                    &mut self.edit_input,
                                                    request_edit_focus,
                                                );
                                                if response.save_clicked || response.submitted {
                                                    save_edit = true;
                                                } else if response.cancel_clicked {
                                                    cancel_edit = true;
                                                } else if response.toggled {
                                                    toggled = Some(index);
                                                }
                                                continue;
                                            }
                                            let response =
                                                todo_row(ui, item, focused == Some(index));
                                            if response.removed {
                                                removed = Some(index);
                                            } else if response.toggled {
                                                toggled = Some(index);
                                            } else if response.focus_toggled {
                                                focus_toggled = Some(index);
                                            } else if response.edit_requested {
                                                edit_requested = Some(index);
                                            }
                                        }
                                    });
                                }
                                self.edit_focus_pending = false;
                                if let Some(index) = removed {
                                    self.remove_todo(index, now);
                                } else if let Some(index) = toggled {
                                    self.state.toggle_todo(index);
                                    self.save(now);
                                } else if let Some(index) = focus_toggled {
                                    self.state.toggle_focus_todo(index);
                                    self.save(now);
                                } else if let Some(index) = edit_requested {
                                    self.begin_edit_todo(index);
                                } else if save_edit {
                                    self.save_edit_todo(now);
                                } else if cancel_edit {
                                    self.cancel_edit_todo();
                                }
                            },
                        );
                    });
                });

            let mut footer = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(todo_footer_rect(window))
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            footer.vertical_centered(|ui| {
                let input_width = todo_input_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add_space(centered_left_pad(ui.available_width(), input_width));
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut self.todo_input)
                            .hint_text("New to-do")
                            .desired_width(input_width)
                            .min_size(egui::vec2(input_width, todo_input_height()))
                            .frame(todo_input_frame())
                            .align(todo_input_align()),
                    );
                    if should_submit_todo(
                        input.lost_focus(),
                        ui.input(|keys| keys.key_pressed(egui::Key::Enter)),
                    ) {
                        self.submit_todo(now);
                        input.request_focus();
                    }
                });
                ui.add_space(todo_input_bottom_margin());
            });

            egui::Area::new(egui::Id::unique("settings_menu"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-10.0, 10.0))
                .show(&ctx, |ui| {
                    ui.menu_button(RichText::new("☰").size(18.0), |ui| {
                        self.config_menu(ui, &ctx, now);
                    });
                });
        });
    }

    fn on_exit(&mut self) {
        save_state(&self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppState, PomodoroMode};
    use crate::timer::{POMODORO_SECONDS, SHORT_BREAK_SECONDS};
    use eframe::egui;

    #[test]
    fn a_break_completes_at_its_own_duration() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.pomodoro_mode = PomodoroMode::ShortBreak;
        app.state.completed_pomodoros = 2;
        app.state.pomodoro.toggle(1_000);
        let now = 1_000 + (SHORT_BREAK_SECONDS as u128 * 1_000);

        assert!(app.maybe_complete_session(now));
        assert_eq!(app.state.pomodoro_mode, PomodoroMode::Pomodoro);
        assert_eq!(app.state.completed_pomodoros, 2);
        assert!(!app.state.pomodoro.running);
        assert!(app.state.pomodoro_done);
    }

    #[test]
    fn new_app_tracks_saving_and_window_level_separately_from_state() {
        let state = AppState::default();
        let app = PomoworkApp::new(state.clone());

        assert_eq!(app.last_saved, 0);
        assert!(!app.applied_window_level);
        assert!(app.state.always_on_top);
        assert_eq!(app.state.pomodoro_mode, state.pomodoro_mode);
    }

    #[test]
    fn session_completes_when_elapsed_reaches_the_mode_duration() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.pomodoro.toggle(1_000);
        let now = 1_000 + (POMODORO_SECONDS as u128 * 1_000);

        assert!(app.maybe_complete_session(now));
        assert_eq!(app.state.pomodoro_mode, PomodoroMode::ShortBreak);
        assert_eq!(app.state.completed_pomodoros, 1);
        assert!(!app.state.pomodoro.running);
        assert!(app.state.pomodoro_done);
    }

    #[test]
    fn session_does_not_complete_before_the_mode_duration() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.pomodoro.toggle(1_000);
        let now = 1_000 + (POMODORO_SECONDS as u128 * 1_000) - 1;

        assert!(!app.maybe_complete_session(now));
        assert_eq!(app.state.pomodoro_mode, PomodoroMode::Pomodoro);
        assert!(app.state.pomodoro.running);
        assert_eq!(app.state.completed_pomodoros, 0);
    }

    #[test]
    fn session_does_not_complete_if_the_timer_is_not_running() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.pomodoro.elapsed_secs = POMODORO_SECONDS;

        assert!(!app.maybe_complete_session(10_000));
        assert_eq!(app.state.pomodoro_mode, PomodoroMode::Pomodoro);
        assert_eq!(app.state.completed_pomodoros, 0);
    }

    #[test]
    fn submitting_blank_input_does_not_add_or_save() {
        let mut app = PomoworkApp::new(AppState::default());
        app.todo_input = "   ".to_owned();

        app.submit_todo(2_000);

        assert!(app.state.todos.is_empty());
        assert!(app.todo_input.is_empty());
        assert_eq!(app.last_saved, 0);
    }

    #[test]
    fn submitting_the_input_adds_a_todo_and_clears_the_field() {
        let mut app = PomoworkApp::new(AppState::default());
        app.todo_input = "  Write report  ".to_owned();

        app.submit_todo(1_000);

        assert_eq!(app.state.todos.len(), 1);
        assert_eq!(app.state.todos[0].text, "Write report");
        assert!(app.todo_input.is_empty());
        assert_eq!(app.last_saved, 1_000);
    }

    #[test]
    fn toggling_the_pin_flips_state_and_saves() {
        let ctx = egui::Context::default();
        let mut app = PomoworkApp::new(AppState::default());

        app.toggle_always_on_top(&ctx, 3_000);
        assert!(!app.state.always_on_top);
        assert_eq!(app.last_saved, 3_000);

        app.toggle_always_on_top(&ctx, 6_000);
        assert!(app.state.always_on_top);
        assert_eq!(app.last_saved, 6_000);
    }

    #[test]
    fn starting_the_pomodoro_via_the_app_starts_the_stopwatch_and_saves() {
        let mut app = PomoworkApp::new(AppState::default());

        app.toggle_pomodoro(5_000);

        assert!(app.state.pomodoro.running);
        assert!(app.state.stopwatch.running);
        assert_eq!(app.last_saved, 5_000);
    }

    #[test]
    fn pausing_the_pomodoro_via_the_app_does_not_touch_the_stopwatch() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.pomodoro.toggle(1_000);

        app.toggle_pomodoro(5_000);

        assert!(!app.state.pomodoro.running);
        assert!(!app.state.stopwatch.running);
        assert_eq!(app.last_saved, 5_000);
    }

    #[test]
    fn completing_a_focused_session_via_logic_credits_the_todo() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Write report");
        app.state.toggle_focus_todo(0);
        app.state.pomodoro.toggle(1_000);
        let now = 1_000 + (POMODORO_SECONDS as u128 * 1_000);

        assert!(app.maybe_complete_session(now));
        assert_eq!(app.state.todos[0].sessions, 1);
        assert_eq!(app.state.completed_pomodoros, 1);
    }

    #[test]
    fn new_app_starts_outside_edit_mode() {
        let app = PomoworkApp::new(AppState::default());

        assert_eq!(app.editing_todo, None);
        assert!(app.edit_input.is_empty());
        assert!(!app.edit_focus_pending);
    }

    #[test]
    fn beginning_an_edit_loads_the_current_text() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");

        app.begin_edit_todo(0);

        assert_eq!(app.editing_todo, Some(0));
        assert_eq!(app.edit_input, "Buy milk");
        assert!(app.edit_focus_pending);
    }

    #[test]
    fn beginning_an_edit_on_an_unknown_todo_is_a_noop() {
        let mut app = PomoworkApp::new(AppState::default());

        app.begin_edit_todo(3);

        assert_eq!(app.editing_todo, None);
        assert!(app.edit_input.is_empty());
        assert!(!app.edit_focus_pending);
    }

    #[test]
    fn saving_an_edit_updates_the_todo_and_saves() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");
        app.begin_edit_todo(0);
        app.edit_input = "  Buy oat milk  ".to_owned();

        app.save_edit_todo(4_000);

        assert_eq!(app.state.todos[0].text, "Buy oat milk");
        assert_eq!(app.editing_todo, None);
        assert!(app.edit_input.is_empty());
        assert!(!app.edit_focus_pending);
        assert_eq!(app.last_saved, 4_000);
    }

    #[test]
    fn saving_a_blank_edit_keeps_editing_without_saving() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");
        app.begin_edit_todo(0);
        app.edit_input = "   ".to_owned();

        app.save_edit_todo(4_000);

        assert_eq!(app.state.todos[0].text, "Buy milk");
        assert_eq!(app.editing_todo, Some(0));
        assert_eq!(app.last_saved, 0);
    }

    #[test]
    fn cancelling_an_edit_discards_the_changes() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");
        app.begin_edit_todo(0);
        app.edit_input = "Buy oat milk".to_owned();

        app.cancel_edit_todo();

        assert_eq!(app.state.todos[0].text, "Buy milk");
        assert_eq!(app.editing_todo, None);
        assert!(app.edit_input.is_empty());
        assert!(!app.edit_focus_pending);
        assert_eq!(app.last_saved, 0);
    }

    #[test]
    fn removing_a_todo_cancels_editing() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");
        app.state.add_todo("Walk the dog");
        app.begin_edit_todo(1);
        app.edit_input = "Walk the cat".to_owned();

        app.remove_todo(0, 3_000);

        assert_eq!(app.editing_todo, None);
        assert!(app.edit_input.is_empty());
        assert_eq!(app.state.todos.len(), 1);
        assert_eq!(app.state.todos[0].text, "Walk the dog");
        assert_eq!(app.last_saved, 3_000);
    }

    #[test]
    fn app_starts_without_a_tray_and_not_quitting() {
        let app = PomoworkApp::new(AppState::default());

        assert!(app.tray.is_none());
        assert!(!app.quitting);
        assert!(!app.hidden);
    }

    #[test]
    fn showing_from_the_tray_restores_the_window() {
        let ctx = egui::Context::default();
        let mut app = PomoworkApp::new(AppState::default());
        app.hidden = true;

        app.handle_tray_action(&ctx, TrayAction::Show, 0);

        assert!(!app.hidden);
    }

    #[test]
    fn hiding_from_the_tray_hides_the_window() {
        let ctx = egui::Context::default();
        let mut app = PomoworkApp::new(AppState::default());

        app.handle_tray_action(&ctx, TrayAction::Hide, 4_000);

        assert!(app.hidden);
        assert_eq!(app.last_saved, 4_000);
    }

    #[test]
    fn quitting_from_the_tray_marks_the_app_as_quitting() {
        let ctx = egui::Context::default();
        let mut app = PomoworkApp::new(AppState::default());

        app.handle_tray_action(&ctx, TrayAction::Quit, 0);

        assert!(app.quitting);
    }

    #[test]
    fn tray_tooltip_reports_worked_time_and_time_left() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.toggle_pomodoro(1_000);

        assert_eq!(
            app.tray_tooltip(61_000),
            "Pomowork\nWorked 00:01:00\nPomodoro 24:00 left"
        );
    }

    #[test]
    fn tray_tooltip_reports_a_completed_session() {
        let mut app = PomoworkApp::new(AppState::default());
        app.state.toggle_pomodoro(1_000);
        let now = 1_000 + (POMODORO_SECONDS as u128 * 1_000);

        assert!(app.maybe_complete_session(now));
        assert_eq!(
            app.tray_tooltip(now),
            "Pomowork\nWorked 00:25:00\nShort Break ready"
        );
    }

    #[test]
    fn hiding_marks_the_window_as_hidden_and_saves() {
        let ctx = egui::Context::default();
        let mut app = PomoworkApp::new(AppState::default());
        app.state.add_todo("Buy milk");

        app.hide_window(&ctx, 7_000);

        assert!(app.hidden);
        assert_eq!(app.last_saved, 7_000);
    }
}
