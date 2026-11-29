#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod display;
mod hippo_antics;
mod model;
mod monitor_devices;
mod pixel_runner;
mod startup;
mod store;
mod theme;
mod tray;
mod tray_menu;

use eframe::egui::{self, Color32, RichText, Vec2};
use model::*;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

const MONITOR_SCAN_INTERVAL: Duration = Duration::from_secs(30);
const DISPLAY_CHANGE_SETTLE: Duration = Duration::from_millis(500);
const MIN_BACKGROUND_WAKE: Duration = Duration::from_millis(50);
const MONITOR_CARD_HEIGHT: f32 = 112.0;
const MONITOR_CARD_GAP: f32 = 10.0;

fn monitor_columns(count: usize) -> usize {
    match count {
        0..=3 => 1,
        4..=6 => 2,
        _ => 3,
    }
}

fn monitor_columns_at_width(count: usize, width: f32) -> usize {
    monitor_columns(count).min(
        ((width + MONITOR_CARD_GAP) / (300.0 + MONITOR_CARD_GAP))
            .floor()
            .max(1.0) as usize,
    )
}

fn monitor_window_width(count: usize, monitor_width: f32) -> f32 {
    let preferred: f32 = match monitor_columns(count) {
        1 => 640.0,
        2 => 880.0,
        _ => 1240.0,
    };
    preferred.min((monitor_width - 64.0).max(480.0))
}

fn primary_button(ui: &egui::Ui, label: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE))
        .fill(ui.visuals().selection.bg_fill)
}

fn navigation_tabs(ui: &mut egui::Ui, selected: &mut usize) -> bool {
    let palette = theme::Palette::new(ui.visuals().dark_mode);
    let mut changed = false;
    egui::Frame::new()
        .fill(palette.surface)
        .stroke(egui::Stroke::new(1.0, palette.border))
        .corner_radius(13.0)
        .inner_margin(4.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().button_padding = Vec2::new(9.0, 4.0);
                for (index, label) in ["Monitors", "Profiles", "Settings", "Diagnostics"]
                    .into_iter()
                    .enumerate()
                {
                    let current = index == *selected;
                    let text = RichText::new(label).size(13.0);
                    let button = egui::Button::selectable(
                        current,
                        if current {
                            text.strong().color(palette.text)
                        } else {
                            text
                        },
                    )
                    .frame_when_inactive(current)
                    .corner_radius(9.0)
                    .min_size(Vec2::new(79.0, 26.0));
                    let button = if current {
                        button
                            .fill(palette.selected_card)
                            .stroke(egui::Stroke::new(1.0, palette.accent))
                    } else {
                        button
                    };
                    if ui.add(button).clicked() && !current {
                        *selected = index;
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn current_primary(monitors: &[Monitor]) -> Option<String> {
    let mut candidates = monitors
        .iter()
        .filter(|m| m.active && m.geometry.as_ref().is_some_and(|g| g.x == 0 && g.y == 0));
    let first = candidates.next()?;
    candidates.next().is_none().then(|| first.path.clone())
}

fn fallback_label(settings: &Settings, monitors: &[Monitor]) -> String {
    match settings.fallback.as_ref() {
        None => "Windows chooses".into(),
        Some(path) => monitors
            .iter()
            .find(|m| &m.path == path)
            .map(|m| settings.title(m))
            .unwrap_or_else(|| {
                settings
                    .aliases
                    .get(path)
                    .filter(|name| !name.trim().is_empty())
                    .map(|name| format!("{name} · unavailable"))
                    .unwrap_or_else(|| "Unavailable display".into())
            }),
    }
}

fn save_primary_label(primary: Option<&str>, settings: &Settings, monitors: &[Monitor]) -> String {
    match primary {
        None => "Keep current main if possible".into(),
        Some(path) => monitors
            .iter()
            .find(|m| m.path == path && m.active)
            .map(|m| settings.title(m))
            .unwrap_or_else(|| "Unavailable display — choose again".into()),
    }
}

fn preflight_allowed(
    busy: bool,
    reliable: bool,
    storage_ok: bool,
    quarantined: bool,
    applies: bool,
) -> bool {
    !busy && reliable && storage_ok && !(quarantined && applies)
}

#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    Hide,
    Wait,
    Exit,
}

fn close_action(tray_enabled: bool, busy: bool) -> CloseAction {
    if tray_enabled {
        CloseAction::Hide
    } else if busy {
        CloseAction::Wait
    } else {
        CloseAction::Exit
    }
}

fn monitor_information(
    ui: &mut egui::Ui,
    monitor: &Monitor,
) -> egui::collapsing_header::CollapsingResponse<()> {
    egui::CollapsingHeader::new("Monitor information")
        .id_salt(("monitor-information", &monitor.path))
        .show(ui, |ui| {
            ui.add_space(4.0);
            monitor_detail_row(
                ui,
                "Windows source",
                if monitor.device.is_empty() {
                    "Not active"
                } else {
                    &monitor.device
                },
            );
            let position = monitor.geometry.as_ref().map_or_else(
                || "Not active".into(),
                |geometry| format!("X {} · Y {}", geometry.x, geometry.y),
            );
            monitor_detail_row(ui, "Position", &position);
            ui.add_space(5.0);
            ui.label(RichText::new("Physical identifier").small().weak());
            let palette = theme::Palette::new(ui.visuals().dark_mode);
            egui::Frame::new()
                .fill(palette.input)
                .stroke(egui::Stroke::new(1.0, palette.border))
                .corner_radius(5.0)
                .inner_margin(7.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(1.0));
                    ui.add(
                        egui::Label::new(RichText::new(&monitor.path).small())
                            .wrap()
                            .halign(egui::Align::Min),
                    );
                });
        })
}

fn monitor_detail_row(ui: &mut egui::Ui, label: &str, value: &str) {
    let gap = 12.0;
    let label_width = 92.0_f32.min(ui.available_width() * 0.4);
    let value_width = (ui.available_width() - label_width - gap).max(1.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            Vec2::new(label_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.add(
                    egui::Label::new(RichText::new(label).small().weak())
                        .wrap()
                        .halign(egui::Align::Min),
                );
            },
        );
        ui.allocate_ui_with_layout(
            Vec2::new(value_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(value_width);
                ui.add(egui::Label::new(value).wrap().halign(egui::Align::Min));
            },
        );
    });
}

fn monitor_drag_grip(ui: &mut egui::Ui, path: &str, enabled: bool) -> egui::Response {
    let (_, rect) = ui.allocate_space(Vec2::new(28.0, 27.0));
    let response = ui.interact(
        rect,
        ui.id().with(("monitor-drag-grip", path)),
        if enabled {
            egui::Sense::drag()
        } else {
            egui::Sense::hover()
        },
    );
    let palette = theme::Palette::new(ui.visuals().dark_mode);
    let highlighted = enabled && (response.hovered() || response.dragged());
    if highlighted {
        ui.painter().rect_filled(rect, 6.0, palette.control);
    }
    let colour = if highlighted {
        palette.text
    } else if enabled {
        palette.muted
    } else {
        palette.border
    };
    for x in [-3.0, 3.0] {
        for y in [-5.0, 0.0, 5.0] {
            ui.painter()
                .circle_filled(rect.center() + Vec2::new(x, y), 1.5, colour);
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            enabled,
            "Drag to reorder this monitor",
        )
    });
    response
        .on_hover_cursor(if enabled {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Default
        })
        .on_hover_text("Drag to reorder this monitor")
}

fn monitor_alias_editor(
    ui: &mut egui::Ui,
    path: &str,
    alias: &mut String,
    width: f32,
) -> egui::Response {
    ui.add_sized(
        [width, 26.0],
        egui::TextEdit::singleline(alias)
            .id_salt(("monitor-alias", path))
            .desired_width(width),
    )
}

fn move_monitor(monitors: &mut Vec<Monitor>, from: &str, to: &str) -> bool {
    let Some(from_index) = monitors.iter().position(|monitor| monitor.path == from) else {
        return false;
    };
    let Some(to_index) = monitors.iter().position(|monitor| monitor.path == to) else {
        return false;
    };
    if from_index == to_index {
        return false;
    }
    let monitor = monitors.remove(from_index);
    monitors.insert(to_index, monitor);
    true
}

/// Fit the complete Windows pixel layout using one scale for every display.
fn diagram_layout(geometries: &[&Geometry], width: f32) -> Option<(f32, Vec<egui::Rect>)> {
    const PADDING: f32 = 8.0;
    const MIN_HEIGHT: f32 = 120.0;
    const MAX_HEIGHT: f32 = 200.0;
    if geometries.is_empty() || !width.is_finite() || width <= PADDING * 2.0 {
        return None;
    }
    let min_x = geometries.iter().map(|g| i64::from(g.x)).min()?;
    let min_y = geometries.iter().map(|g| i64::from(g.y)).min()?;
    let max_x = geometries
        .iter()
        .map(|g| i64::from(g.x) + i64::from(g.effective_size().0))
        .max()?;
    let max_y = geometries
        .iter()
        .map(|g| i64::from(g.y) + i64::from(g.effective_size().1))
        .max()?;
    let layout_width = (max_x - min_x).max(1) as f32;
    let layout_height = (max_y - min_y).max(1) as f32;
    let height = ((width - 2.0 * PADDING) * layout_height / layout_width + 2.0 * PADDING)
        .clamp(MIN_HEIGHT, MAX_HEIGHT);
    let scale =
        ((width - 2.0 * PADDING) / layout_width).min((height - 2.0 * PADDING) / layout_height);
    let origin = egui::pos2(
        (width - layout_width * scale) / 2.0,
        (height - layout_height * scale) / 2.0,
    );
    let rectangles = geometries
        .iter()
        .map(|g| {
            let pos = origin
                + Vec2::new(
                    (i64::from(g.x) - min_x) as f32,
                    (i64::from(g.y) - min_y) as f32,
                ) * scale;
            let (w, h) = g.effective_size();
            egui::Rect::from_min_size(pos, Vec2::new(w as f32, h as f32) * scale)
        })
        .collect();
    Some((height, rectangles))
}

enum WorkerEvent {
    Detected(AppResult<Vec<Monitor>>),
    Applied(display::ApplyOutcome),
    Checked(PreflightAction, AppResult<Vec<Monitor>>),
}

enum PreflightAction {
    Save {
        name: String,
        primary: Option<String>,
        baseline: std::collections::BTreeMap<String, Geometry>,
    },
    Apply {
        targets: BTreeSet<String>,
        name: String,
        primary: Option<String>,
        baseline: std::collections::BTreeMap<String, Geometry>,
    },
}

fn active_geometry(
    monitors: &[Monitor],
) -> AppResult<std::collections::BTreeMap<String, Geometry>> {
    let mut result = std::collections::BTreeMap::new();
    for monitor in monitors.iter().filter(|m| m.active) {
        let geometry = monitor
            .geometry
            .clone()
            .ok_or("Active display geometry is unavailable. Refresh and try again.")?;
        if result.insert(monitor.path.clone(), geometry).is_some() {
            return Err("Duplicate active display identity. Refresh and try again.".into());
        }
    }
    if result.is_empty() {
        return Err("No active displays were detected. Refresh and try again.".into());
    }
    Ok(result)
}
struct Application {
    settings: Settings,
    settings_draft: Settings,
    dir: PathBuf,
    monitors: Vec<Monitor>,
    reliable: bool,
    busy: bool,
    quarantined: bool,
    rx: mpsc::Receiver<WorkerEvent>,
    tx: mpsc::Sender<WorkerEvent>,
    status: String,
    error: bool,
    status_expires: Option<Instant>,
    tab: usize,
    last_scan: Instant,
    save_dialog: bool,
    save_name: String,
    save_primary: Option<String>,
    pending: Option<BTreeSet<String>>,
    pending_name: String,
    pending_primary: Option<String>,
    delete_profile: Option<String>,
    tray: Option<tray::Tray>,
    exit: bool,
    close_when_done: bool,
    startup_pending: bool,
    storage_ok: bool,
    startup_choice: bool,
    startup_choice_dirty: bool,
    startup_registered: Option<bool>,
    live_preferences: Option<(bool, bool)>,
    display_off_due: Option<Instant>,
    display_change_due: Option<Instant>,
    display_notifications: bool,
    detection_failures: usize,
    monitor_card_height: f32,
    last_window_size_request: Option<Vec2>,
    footer_runner: pixel_runner::Runner,
}

impl Application {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let app = Self::initialise(tray::Tray::new(cc));
        Self::configure_egui(&cc.egui_ctx);
        app.theme(&cc.egui_ctx);
        let mut app = app;
        app.scan(&cc.egui_ctx);
        app
    }

    fn initialise(tray_result: Result<tray::Tray, String>) -> Self {
        let dir = store::data_dir();
        let loaded = store::load(&dir);
        let storage_ok = loaded.is_ok();
        let (settings, status) = loaded.unwrap_or_else(|e| (Settings::default(), e));
        let startup_pending = settings.preferences.apply_on_start;
        let startup_state = startup::registered();
        let startup_choice = startup_state
            .as_ref()
            .copied()
            .unwrap_or(settings.preferences.start_with_windows);
        let settings_draft = settings.clone();
        let startup_registered = startup_state.as_ref().ok().copied();
        let (tray, tray_error) = match tray_result {
            Ok(tray) => (Some(tray), None),
            Err(error) => (None, Some(error)),
        };
        let (tx, rx) = mpsc::channel();
        let display_notifications = tray
            .as_ref()
            .is_some_and(tray::Tray::supports_display_changes);
        let mut app = Self {
            settings,
            settings_draft,
            dir,
            monitors: vec![],
            reliable: false,
            busy: false,
            quarantined: false,
            rx,
            tx,
            status,
            error: !storage_ok,
            status_expires: Some(
                Instant::now() + Duration::from_secs(if storage_ok { 5 } else { 15 }),
            ),
            tab: 0,
            last_scan: Instant::now(),
            save_dialog: false,
            save_name: String::new(),
            save_primary: None,
            pending: None,
            pending_name: String::new(),
            pending_primary: None,
            delete_profile: None,
            tray,
            exit: false,
            close_when_done: false,
            startup_pending,
            storage_ok,
            startup_choice,
            startup_choice_dirty: false,
            startup_registered,
            live_preferences: None,
            display_off_due: None,
            display_change_due: None,
            display_notifications,
            detection_failures: 0,
            monitor_card_height: MONITOR_CARD_HEIGHT,
            last_window_size_request: None,
            footer_runner: pixel_runner::Runner::default(),
        };
        if let Err(error) = startup_state {
            app.report(error, true);
        }
        if let Some(error) = tray_error {
            app.report(
                format!("{error} The window will remain available; closing it exits the app."),
                true,
            );
        }
        app
    }

    fn configure_egui(ctx: &egui::Context) {
        // Use the installed Windows font; do not redistribute Microsoft's font.
        if let Some(bytes) = std::env::var_os("WINDIR").and_then(|directory| {
            std::fs::read(PathBuf::from(directory).join("Fonts/segoeui.ttf")).ok()
        }) {
            let mut fonts = egui::FontDefinitions::default();
            let name = "Segoe UI".to_owned();
            fonts
                .font_data
                .insert(name.clone(), egui::FontData::from_owned(bytes).into());
            for names in fonts.families.values_mut() {
                names.insert(0, name.clone());
            }
            ctx.set_fonts(fonts);
        }
        let mut style = (*ctx.global_style()).clone();
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(13.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
        for dark in [true, false] {
            let mut style = style.clone();
            style.visuals = theme::visuals(dark);
            ctx.set_style_of(
                if dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                },
                style,
            );
        }
    }
    fn theme(&self, ctx: &egui::Context) {
        Self::set_theme(ctx, self.settings.preferences.dark);
    }
    fn set_theme(ctx: &egui::Context, dark: bool) {
        ctx.set_theme(if dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        ctx.set_visuals(theme::visuals(dark));
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
            egui::SystemTheme::Dark
        } else {
            egui::SystemTheme::Light
        }));
        ctx.request_repaint();
    }
    fn sync_live_preferences(&mut self, ctx: &egui::Context) {
        let preferences = if self.tab == 2 {
            &self.settings_draft.preferences
        } else {
            &self.settings.preferences
        };
        let next = (preferences.dark, preferences.always_on_top);
        if self.live_preferences.map(|previous| previous.0) != Some(next.0)
            || ctx.global_style().visuals.dark_mode != next.0
        {
            Self::set_theme(ctx, next.0);
        }
        if self.live_preferences.map(|previous| previous.1) != Some(next.1) {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if next.1 {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            ctx.request_repaint();
        }
        self.live_preferences = Some(next);
    }
    fn tray_available(&self) -> bool {
        self.tray.as_ref().is_some_and(tray::Tray::is_available)
    }
    fn maintain_tray(&mut self) {
        match self.tray.as_mut().and_then(tray::Tray::maintain) {
            Some(tray::TrayStatus::Unavailable(error)) => self.report(error, true),
            Some(tray::TrayStatus::Restored) => {
                self.report("Notification-area icon restored.", false);
            }
            None => {}
        }
    }
    fn background_wake_delay(&self) -> Option<Duration> {
        if self.exit {
            return None;
        }
        let scan = self.monitor_scan_delay(Instant::now());
        let retry = self.tray.as_ref().and_then(tray::Tray::next_retry_delay);
        scan.into_iter()
            .chain(retry)
            .chain(
                self.status_expires
                    .map(|deadline| deadline.saturating_duration_since(Instant::now())),
            )
            .chain(self.display_off_due.map(|deadline| {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining > Duration::from_secs(1) {
                    remaining - Duration::from_secs(1)
                } else {
                    remaining
                }
            }))
            .min()
            // egui may subtract a predicted frame interval from repaint delays.
            // Never repeatedly request an immediate wake just before a deadline.
            .map(|delay| delay.max(MIN_BACKGROUND_WAKE))
    }
    fn schedule_background_wake(&self, ctx: &egui::Context) {
        if let Some(delay) = self.background_wake_delay() {
            ctx.request_repaint_after(delay);
        }
    }
    fn monitor_scan_delay(&self, now: Instant) -> Option<Duration> {
        if self.shutting_down()
            || self.busy
            || self.modal_active()
            || self.display_off_due.is_some()
        {
            return None;
        }
        let notification = self
            .display_change_due
            .map(|due| due.saturating_duration_since(now));
        let fallback = (!self.display_notifications).then(|| {
            MONITOR_SCAN_INTERVAL.saturating_sub(now.saturating_duration_since(self.last_scan))
        });
        notification.into_iter().chain(fallback).min()
    }
    fn note_display_change(&mut self, now: Instant) {
        if !self.shutting_down() {
            self.display_change_due = Some(now + DISPLAY_CHANGE_SETTLE);
            self.detection_failures = 0;
        }
    }
    fn background_logic(&mut self, ctx: &egui::Context) {
        self.maintain_tray();
        if self
            .tray
            .as_ref()
            .is_some_and(tray::Tray::take_display_change)
        {
            self.note_display_change(Instant::now());
        }
        // Observe a native Close before draining worker/tray results, so a
        // completion arriving in this frame cannot start follow-up work.
        if ctx.input(|input| input.viewport().close_requested()) && !self.exit {
            match close_action(
                self.settings.preferences.minimise_to_tray && self.tray_available(),
                self.busy,
            ) {
                CloseAction::Hide => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                CloseAction::Wait => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.close_when_done = true;
                }
                CloseAction::Exit => self.exit = true,
            }
        }
        self.events(ctx);
        if self
            .status_expires
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.status.clear();
            self.error = false;
            self.status_expires = None;
            ctx.request_repaint();
        }
        self.sync_live_preferences(ctx);
        if self
            .monitor_scan_delay(Instant::now())
            .is_some_and(|delay| delay.is_zero())
        {
            self.scan(ctx);
        }
        self.publish_tray_state();
        self.schedule_background_wake(ctx);
    }
    fn report(&mut self, message: impl Into<String>, error: bool) {
        self.status = message.into();
        self.error = error;
        if error {
            self.footer_runner.react(pixel_runner::Mood::Worried);
        }
        self.status_expires = (!self.status.is_empty())
            .then(|| Instant::now() + Duration::from_secs(if error { 15 } else { 5 }));
        store::log(&self.dir, &self.status);
    }
    fn save_settings(&mut self, next: Settings) -> bool {
        if self.shutting_down() || !self.storage_ok {
            return false;
        }
        if let Err(e) = store::save(&self.dir, &next) {
            self.report(format!("Could not save settings: {e}"), true);
            return false;
        }
        self.settings = next;
        self.footer_runner.react(pixel_runner::Mood::Happy);
        true
    }
    fn save_preferences(&mut self, next: Settings) -> bool {
        if self.shutting_down() || !self.storage_ok {
            return false;
        }
        let enabled = next.preferences.start_with_windows;
        match next
            .validate()
            .and_then(|_| startup::save(enabled, || store::save(&self.dir, &next)))
        {
            Ok(()) => {
                self.settings = next;
                self.startup_registered = Some(enabled);
                self.footer_runner.react(pixel_runner::Mood::Happy);
                true
            }
            Err(error) => {
                self.report(format!("Could not save settings: {error}"), true);
                false
            }
        }
    }
    fn save_settings_page(&mut self) -> bool {
        let mut next = self.settings.clone();
        next.preferences = self.settings_draft.preferences.clone();
        if self.startup_choice_dirty {
            next.preferences.start_with_windows = self.startup_choice;
        }
        next.aliases = self.settings_draft.aliases.clone();
        next.fallback = self.settings_draft.fallback.clone();
        let saved = if self.startup_choice_dirty {
            self.save_preferences(next)
        } else {
            self.save_settings(next)
        };
        if saved {
            self.startup_choice_dirty = false;
            self.settings_draft = self.settings.clone();
            self.report("Settings saved.", false);
        }
        saved
    }
    fn toggle_preference(&mut self, preference: tray_menu::Preference) {
        use tray_menu::Preference;
        let mut next = self.settings.clone();
        match preference {
            Preference::Dark => next.preferences.dark = !next.preferences.dark,
            Preference::AlwaysOnTop => {
                next.preferences.always_on_top = !next.preferences.always_on_top
            }
            Preference::ConfirmDisabling => {
                next.preferences.confirm_disabling = !next.preferences.confirm_disabling
            }
            Preference::ApplyOnStart => {
                next.preferences.apply_on_start = !next.preferences.apply_on_start
            }
            Preference::StartWithWindows => match startup::registered() {
                Ok(enabled) => next.preferences.start_with_windows = !enabled,
                Err(error) => {
                    self.startup_registered = None;
                    self.report(error, true);
                    return;
                }
            },
        }
        let saved = if preference == Preference::StartWithWindows {
            self.save_preferences(next)
        } else {
            self.save_settings(next)
        };
        if saved {
            let saved = &self.settings.preferences;
            let draft = &mut self.settings_draft.preferences;
            match preference {
                Preference::Dark => draft.dark = saved.dark,
                Preference::AlwaysOnTop => draft.always_on_top = saved.always_on_top,
                Preference::ConfirmDisabling => draft.confirm_disabling = saved.confirm_disabling,
                Preference::ApplyOnStart => draft.apply_on_start = saved.apply_on_start,
                Preference::StartWithWindows => {
                    draft.start_with_windows = saved.start_with_windows;
                    self.startup_choice = saved.start_with_windows;
                    self.startup_choice_dirty = false;
                }
            }
            self.report("Settings saved.", false);
        }
    }
    fn scan(&mut self, ctx: &egui::Context) {
        if self.shutting_down() || self.busy {
            return;
        }
        self.busy = true;
        self.display_change_due = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(display::detect)
                .unwrap_or_else(|_| Err("Monitor detection failed unexpectedly.".into()));
            let _ = tx.send(WorkerEvent::Detected(result));
            ctx.request_repaint();
        });
    }
    fn preflight(&mut self, action: PreflightAction, ctx: &egui::Context) {
        if self.shutting_down()
            || !preflight_allowed(
                self.busy,
                self.reliable,
                self.storage_ok,
                self.quarantined,
                matches!(&action, PreflightAction::Apply { .. }),
            )
        {
            return;
        }
        self.busy = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(display::detect)
                .unwrap_or_else(|_| Err("Monitor detection failed unexpectedly.".into()));
            let _ = tx.send(WorkerEvent::Checked(action, result));
            ctx.request_repaint();
        });
    }
    fn can_apply(&self) -> bool {
        !self.shutting_down()
            && !self.busy
            && !self.modal_active()
            && self.reliable
            && !self.quarantined
            && self.storage_ok
            && self
                .settings
                .profile()
                .is_some_and(|p| !profile_matches(p, &self.monitors))
    }
    fn can_turn_off_displays(&self) -> bool {
        !self.shutting_down()
            && !self.busy
            && !self.modal_active()
            && self.display_off_due.is_none()
    }
    fn turn_off_displays(&mut self, ctx: &egui::Context) {
        if self.can_turn_off_displays() {
            self.display_off_due = Some(Instant::now() + Duration::from_secs(2));
            self.schedule_background_wake(ctx);
        }
    }
    fn process_display_off(
        &mut self,
        now: Instant,
        ctx: &egui::Context,
        turn_off: impl FnOnce() -> AppResult<()>,
    ) {
        let Some(deadline) = self.display_off_due else {
            return;
        };
        if self.shutting_down() {
            self.display_off_due = None;
        } else if self.busy || self.modal_active() {
            self.display_off_due = None;
            self.report(
                "Display sleep cancelled because another action started.",
                false,
            );
            ctx.request_repaint();
        } else if now >= deadline {
            self.display_off_due = None;
            match turn_off() {
                Ok(()) => self.footer_runner.pause_for_display_sleep(),
                Err(error) => {
                    self.report(error, true);
                    ctx.request_repaint();
                }
            }
        }
    }
    fn can_toggle_monitor(&self, path: &str) -> bool {
        !self.shutting_down()
            && self.reliable
            && !self.busy
            && !self.modal_active()
            && !self.quarantined
            && self.storage_ok
            && self.display_off_due.is_none()
            && desired_for_toggle(&self.monitors, path).is_ok()
    }
    fn diagram_monitor_menu(&self, response: &egui::Response, monitor: &Monitor) -> bool {
        let command = if response.secondary_clicked() {
            Some(egui::SetOpenCommand::Bool(true))
        } else if response.clicked() {
            Some(egui::SetOpenCommand::Toggle)
        } else {
            None
        };
        let mut chosen = false;
        egui::Popup::menu(response).open_memory(command).show(|ui| {
            ui.label(self.settings.title(monitor));
            if ui
                .add_enabled(
                    self.can_toggle_monitor(&monitor.path),
                    egui::Button::new(if monitor.active {
                        "Disable display"
                    } else {
                        "Enable display"
                    }),
                )
                .clicked()
            {
                chosen = true;
                ui.close();
            }
            if monitor.active && active_set(&self.monitors).len() == 1 {
                ui.label("At least one display must remain enabled.");
            }
        });
        chosen
    }
    fn disabled_monitor_size(&self, ui: &egui::Ui, monitor: &Monitor) -> Vec2 {
        let text = ui.painter().layout_no_wrap(
            self.settings.title(monitor),
            egui::TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        );
        Vec2::new(
            (text.size().x + 40.0).min(ui.max_rect().width().max(1.0)),
            (text.size().y + 8.0).max(26.0),
        )
    }
    fn disabled_monitor_button(&self, ui: &mut egui::Ui, monitor: &Monitor) -> egui::Response {
        let label = self.settings.title(monitor);
        let (_, rect) = ui.allocate_space(self.disabled_monitor_size(ui, monitor));
        let id = egui::Id::new(("diagram-disabled-monitor", &monitor.path));
        let response = ui.interact(rect, id, egui::Sense::click());
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        let highlighted = response.hovered() || response.has_focus();
        ui.painter().rect(
            rect,
            16.0,
            if highlighted {
                palette.hover
            } else {
                palette.surface
            },
            egui::Stroke::new(
                1.0,
                if highlighted {
                    palette.accent
                } else {
                    palette.border
                },
            ),
            egui::StrokeKind::Inside,
        );
        let mut job = egui::text::LayoutJob::simple(
            label.clone(),
            egui::TextStyle::Button.resolve(ui.style()),
            palette.text,
            (rect.width() - 40.0).max(1.0),
        );
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let text = ui.painter().layout_job(job);
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.galley(
            egui::pos2(rect.left() + 12.0, rect.center().y - text.size().y / 2.0),
            text,
            palette.text,
        );
        let arrow = egui::pos2(rect.right() - 15.0, rect.center().y);
        painter.add(egui::epaint::Shape::line(
            vec![
                arrow + egui::vec2(-3.0, -1.5),
                arrow + egui::vec2(0.0, 1.5),
                arrow + egui::vec2(3.0, -1.5),
            ],
            egui::Stroke::new(1.5, palette.muted),
        ));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{label} — disabled display"),
            )
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{label} · Click for display actions"))
    }
    fn modal_active(&self) -> bool {
        self.save_dialog || self.pending.is_some() || self.delete_profile.is_some()
    }
    fn shutting_down(&self) -> bool {
        self.exit || self.close_when_done
    }
    fn delete_saved_profile(&mut self, name: &str) -> bool {
        if !self
            .settings
            .profiles
            .iter()
            .any(|profile| profile.name == name)
        {
            self.report("This profile no longer exists.", true);
            return false;
        }
        let mut next = self.settings.clone();
        next.profiles.retain(|profile| profile.name != name);
        if next.selected == name {
            next.selected = next
                .profiles
                .first()
                .map(|profile| profile.name.clone())
                .unwrap_or_else(|| "Default".into());
        }
        self.save_settings(next)
    }
    fn request(
        &mut self,
        targets: BTreeSet<String>,
        name: String,
        primary: Option<String>,
        ctx: &egui::Context,
    ) {
        if self.shutting_down()
            || self.busy
            || !self.reliable
            || self.quarantined
            || !self.storage_ok
        {
            return;
        }
        let requested = Profile {
            name: name.clone(),
            targets: targets.clone(),
            primary: primary.clone(),
        };
        if profile_matches(&requested, &self.monitors) {
            self.report("Current profile", false);
            return;
        }
        self.startup_pending = false;
        let disabling = !active_set(&self.monitors).is_subset(&targets);
        if self.settings.preferences.confirm_disabling && disabling {
            self.pending = Some(targets);
            self.pending_name = name;
            self.pending_primary = primary;
        } else {
            match active_geometry(&self.monitors) {
                Ok(baseline) => self.apply(targets, name, primary, baseline, ctx),
                Err(error) => self.report(error, true),
            }
        }
    }
    fn apply(
        &mut self,
        targets: BTreeSet<String>,
        name: String,
        primary: Option<String>,
        baseline: std::collections::BTreeMap<String, Geometry>,
        ctx: &egui::Context,
    ) {
        if self.shutting_down() || self.busy || self.quarantined {
            return;
        }
        self.busy = true;
        self.pending_name = name;
        self.report("Applying monitor profile…", false);
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let fallback = self.settings.fallback.clone();
        std::thread::spawn(move || {
            let result=std::panic::catch_unwind(||display::apply(&targets,fallback.as_deref(),primary.as_deref(),Some(&baseline))).unwrap_or_else(|_|display::ApplyOutcome{
                message:"The display worker failed unexpectedly. Further changes are locked; check Windows Display Settings.".into(),quarantined:true,success:false});
            let _ = tx.send(WorkerEvent::Applied(result));
            ctx.request_repaint();
        });
    }
    fn events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            self.busy = false;
            match event {
                WorkerEvent::Detected(Ok(mut monitors)) => {
                    self.last_scan = Instant::now();
                    self.detection_failures = 0;
                    // An inactive monitor has no CCD friendly name. Retain its last
                    // observed name without retaining disconnected devices themselves.
                    for monitor in monitors.iter_mut().filter(|monitor| !monitor.active) {
                        if let Some(previous) =
                            self.monitors.iter().find(|old| old.path == monitor.path)
                        {
                            monitor.name.clone_from(&previous.name);
                        }
                    }
                    self.monitors = monitors;
                    self.reliable = true;
                    self.monitors.sort_by_key(|m| {
                        self.settings
                            .order
                            .iter()
                            .position(|p| p == &m.path)
                            .unwrap_or(usize::MAX)
                    });
                    if self.startup_pending {
                        self.startup_pending = false;
                        if self.can_apply() {
                            let p = self.settings.profile().unwrap().clone();
                            self.request(p.targets, p.name, p.primary, ctx);
                        }
                    }
                }
                WorkerEvent::Detected(Err(e)) => {
                    self.last_scan = Instant::now();
                    self.reliable = false;
                    self.detection_failures += 1;
                    if self.detection_failures <= 3 && !self.shutting_down() {
                        self.display_change_due = Some(Instant::now() + Duration::from_secs(2));
                    }
                    self.report(e, true);
                }
                WorkerEvent::Checked(action, result) => {
                    self.last_scan = Instant::now();
                    if self.close_when_done || self.exit {
                        continue;
                    }
                    let monitors = match result {
                        Ok(monitors) => monitors,
                        Err(error) => {
                            self.reliable = false;
                            self.report(
                                format!("Could not verify the display setup: {error}"),
                                true,
                            );
                            continue;
                        }
                    };
                    let observed = active_geometry(&monitors);
                    self.monitors = monitors;
                    self.monitors.sort_by_key(|m| {
                        self.settings
                            .order
                            .iter()
                            .position(|p| p == &m.path)
                            .unwrap_or(usize::MAX)
                    });
                    self.reliable = observed.is_ok();
                    match action {
                        PreflightAction::Save {
                            name,
                            primary,
                            baseline,
                        } => {
                            if !self.save_dialog
                                || self.save_name != name
                                || self.save_primary != primary
                            {
                                continue;
                            }
                            if observed.as_ref().ok() != Some(&baseline) {
                                self.report("The display setup changed. Review the current monitors and main display, then save again.", true);
                                continue;
                            }
                            match self.settings.with_profile(
                                &name,
                                active_set(&self.monitors),
                                primary,
                            ) {
                                Ok(next) => {
                                    if self.save_settings(next) {
                                        self.save_dialog = false;
                                        self.report("Profile saved.", false);
                                    }
                                }
                                Err(error) => self.report(error, true),
                            }
                        }
                        PreflightAction::Apply {
                            targets,
                            name,
                            primary,
                            baseline,
                        } => {
                            if self.pending.as_ref() != Some(&targets)
                                || self.pending_name != name
                                || self.pending_primary != primary
                            {
                                continue;
                            }
                            if observed.as_ref().ok() != Some(&baseline) {
                                self.pending = None;
                                self.pending_primary = None;
                                self.report("The display setup changed. Review the new setup and apply again.", true);
                                continue;
                            }
                            self.pending = None;
                            self.pending_primary = None;
                            self.apply(targets, name, primary, baseline, ctx);
                        }
                    }
                }
                WorkerEvent::Applied(result) => {
                    self.quarantined |= result.quarantined;
                    self.reliable = false;
                    if result.success {
                        self.footer_runner.react(pixel_runner::Mood::Happy);
                    }
                    self.report(
                        if result.success {
                            format!("{} applied.", self.pending_name)
                        } else {
                            result.message
                        },
                        !result.success,
                    );
                    if !self.shutting_down() {
                        self.scan(ctx);
                    }
                }
            }
        }
        let events: Vec<_> = self
            .tray
            .as_ref()
            .map(|t| t.events.try_iter().collect())
            .unwrap_or_default();
        for e in events {
            self.handle_tray_event(e, ctx);
        }
        if self.close_when_done && !self.busy {
            self.exit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn handle_tray_event(&mut self, event: tray::TrayEvent, ctx: &egui::Context) {
        // Commands may already be queued when Exit starts. Let the current
        // worker finish, but never accept more work while a close is pending.
        if self.shutting_down() {
            return;
        }
        // Native menus can already have queued an action when a modal opens.
        // Guard the handler as well as the menu's displayed enabled state.
        if self.modal_active()
            && matches!(
                &event,
                tray::TrayEvent::Apply
                    | tray::TrayEvent::SelectProfile(_)
                    | tray::TrayEvent::SaveProfile
                    | tray::TrayEvent::Refresh
                    | tray::TrayEvent::TurnOffDisplays
            )
        {
            return;
        }
        match event {
            tray::TrayEvent::Show => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            tray::TrayEvent::Apply => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                if self.can_apply() {
                    let p = self.settings.profile().unwrap().clone();
                    self.request(p.targets, p.name, p.primary, ctx);
                }
            }
            tray::TrayEvent::SelectProfile(name) => {
                if !self.busy
                    && self.storage_ok
                    && self
                        .settings
                        .profiles
                        .iter()
                        .any(|profile| profile.name == name)
                {
                    let mut next = self.settings.clone();
                    next.selected = name;
                    self.startup_pending = false;
                    if self.save_settings(next) {
                        self.status.clear();
                    }
                }
            }
            tray::TrayEvent::SaveProfile => {
                if self.reliable && !self.busy && self.storage_ok {
                    self.save_name = self.settings.selected.clone();
                    self.save_primary = current_primary(&self.monitors);
                    self.save_dialog = true;
                }
            }
            tray::TrayEvent::Refresh => self.scan(ctx),
            tray::TrayEvent::TurnOffDisplays => self.turn_off_displays(ctx),
            tray::TrayEvent::Settings => self.tab = 2,
            tray::TrayEvent::Diagnostics => self.tab = 3,
            tray::TrayEvent::Toggle(preference) => {
                // Preferences do not mutate the display transaction. Do not
                // drop a menu command when a background scan starts.
                self.toggle_preference(preference);
            }
            tray::TrayEvent::Failure(error) => self.report(error, true),
            tray::TrayEvent::Exit => {
                if self.busy {
                    self.close_when_done = true;
                    self.report(
                        "Finishing the current display operation before exiting…",
                        false,
                    );
                } else {
                    self.exit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.sync_live_preferences(ctx);
        self.publish_tray_state();
        ctx.request_repaint();
    }
    fn publish_tray_state(&self) {
        tray_menu::update(tray_menu::State {
            settings: self.settings.clone(),
            active: active_set(&self.monitors),
            primary: current_primary(&self.monitors),
            reliable: self.reliable,
            busy: self.busy,
            modal_active: self.modal_active(),
            storage_ok: self.storage_ok,
            can_apply: self.can_apply(),
            can_turn_off_displays: self.can_turn_off_displays(),
            startup: self.startup_registered,
        });
    }
    fn profile_strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("MONITOR PROFILE")
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
            let mut selected = self.settings.selected.clone();
            ui.add_enabled_ui(!self.busy, |ui| {
                egui::ComboBox::from_id_salt("profile")
                    .width(180.0)
                    .selected_text(&selected)
                    .show_ui(ui, |ui| {
                        for p in &self.settings.profiles {
                            ui.selectable_value(&mut selected, p.name.clone(), &p.name);
                        }
                    });
            });
            if self.settings.selected != selected {
                self.startup_pending = false;
                let mut next = self.settings.clone();
                next.selected = selected;
                if self.save_settings(next) {
                    self.status.clear();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(self.can_apply(), primary_button(ui, "Apply profile"))
                    .clicked()
                {
                    let p = self.settings.profile().unwrap().clone();
                    self.request(p.targets, p.name, p.primary, ctx);
                }
            });
        });
        let text = if self.busy {
            "Checking displays…"
        } else if !self.reliable {
            "Detection unavailable · Refresh to retry"
        } else if self
            .settings
            .profile()
            .is_some_and(|p| profile_matches(p, &self.monitors))
        {
            "Current profile"
        } else {
            "Click Apply to use this profile"
        };
        ui.label(
            RichText::new(text)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
    fn topology(&self, ui: &mut egui::Ui) -> Option<String> {
        let mut action = None;
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        let active: Vec<_> = self
            .monitors
            .iter()
            .filter(|m| m.active)
            .filter_map(|m| m.geometry.as_ref().map(|g| (m, g)))
            .collect();
        if active.is_empty() {
            return None;
        }
        let geometries: Vec<_> = active.iter().map(|(_, geometry)| *geometry).collect();
        let Some((height, rectangles)) = diagram_layout(&geometries, ui.available_width()) else {
            return None;
        };
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            egui::Sense::hover(),
        );
        for ((m, g), relative) in active.into_iter().zip(rectangles) {
            let r = relative.translate(rect.min.to_vec2());
            let primary = g.x == 0 && g.y == 0;
            ui.painter().rect_filled(
                r,
                7.0,
                if primary {
                    palette.selected_card
                } else {
                    ui.visuals().widgets.inactive.bg_fill
                },
            );
            ui.painter().rect_stroke(
                r,
                7.0,
                egui::Stroke::new(
                    1.0_f32,
                    if primary {
                        palette.accent
                    } else {
                        ui.visuals().weak_text_color()
                    },
                ),
                egui::StrokeKind::Inside,
            );
            let label = self.settings.title(m);
            let width = (r.width() - 6.0).max(1.0);
            let natural = ui.painter().layout_no_wrap(
                label.clone(),
                egui::FontId::proportional(14.0),
                ui.visuals().text_color(),
            );
            let font_size = (14.0 * width / natural.size().x.max(1.0)).clamp(9.0, 14.0);
            let mut job = egui::text::LayoutJob::simple(
                label,
                egui::FontId::proportional(font_size),
                ui.visuals().text_color(),
                width,
            );
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let text = ui.painter().layout_job(job);
            ui.painter()
                .with_clip_rect(r.intersect(ui.clip_rect()))
                .galley(
                    r.center() - text.size() / 2.0,
                    text,
                    ui.visuals().text_color(),
                );
            let response = ui
                .interact(
                    r,
                    ui.id().with(("diagram-monitor", &m.path)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "{} · Click for display actions",
                    self.settings.title(m)
                ));
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, self.settings.title(m))
            });
            if self.diagram_monitor_menu(&response, m) {
                action = Some(m.path.clone());
            }
        }
        if self.monitors.iter().any(|m| !m.active) {
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let row_height = (ui.text_style_height(&egui::TextStyle::Button) + 8.0).max(26.0);
            let caption = "Disabled displays";
            let caption_font = egui::FontId::proportional(13.0);
            let caption_width = ui
                .painter()
                .layout_no_wrap(
                    caption.into(),
                    caption_font.clone(),
                    ui.visuals().text_color(),
                )
                .size()
                .x;
            let mut rows: Vec<(f32, Vec<&Monitor>)> = vec![(caption_width, Vec::new())];
            for monitor in self.monitors.iter().filter(|monitor| !monitor.active) {
                let button_width = self.disabled_monitor_size(ui, monitor).x;
                let (used, _) = rows.last().unwrap();
                if *used > 0.0 && used + gap + button_width > width {
                    rows.push((0.0, Vec::new()));
                }
                let (used, monitors) = rows.last_mut().unwrap();
                *used += if *used > 0.0 {
                    gap + button_width
                } else {
                    button_width
                };
                monitors.push(monitor);
            }
            for (index, (used, monitors)) in rows.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(((width - used) / 2.0).max(0.0));
                    if index == 0 {
                        ui.add_sized(
                            [caption_width, row_height],
                            egui::Label::new(
                                RichText::new(caption).font(caption_font.clone()).weak(),
                            ),
                        );
                    }
                    for monitor in monitors {
                        let response = self.disabled_monitor_button(ui, monitor);
                        if self.diagram_monitor_menu(&response, monitor) {
                            action = Some(monitor.path.clone());
                        }
                    }
                });
            }
        }
        action
    }
    fn monitor_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        monitor: &Monitor,
        width: f32,
    ) -> (egui::Response, f32) {
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        let id = ui.id().with(("monitor-card", &monitor.path));
        ui.scope_builder(
            egui::UiBuilder::new()
                .id(id)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                let frame = egui::Frame::new()
                    .fill(palette.surface)
                    .corner_radius(10.0)
                    .inner_margin(11.0)
                    .show(ui, |ui| {
                        let inner_width = (width - 22.0).max(1.0);
                        ui.set_min_width(inner_width);
                        ui.set_max_width(inner_width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            let drag = monitor_drag_grip(ui, &monitor.path, !self.busy);
                            if drag.drag_started() {
                                drag.dnd_set_drag_payload(monitor.path.clone());
                            }
                            if drag.dragged() {
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            let status = if monitor.active { "Active" } else { "Disabled" };
                            let status_width = ui
                                .painter()
                                .layout_no_wrap(
                                    status.into(),
                                    egui::FontId::proportional(13.0),
                                    palette.text,
                                )
                                .size()
                                .x
                                + 16.0;
                            let title_width =
                                (ui.available_width() - status_width - ui.spacing().item_spacing.x)
                                    .max(1.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(title_width, 27.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_size(Vec2::new(title_width, 27.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(self.settings.title(monitor))
                                                .strong()
                                                .size(17.0),
                                        )
                                        .truncate()
                                        .halign(egui::Align::Min),
                                    );
                                },
                            );
                            egui::Frame::new()
                                .fill(if monitor.active {
                                    palette.success_fill
                                } else {
                                    palette.control
                                })
                                .corner_radius(6.0)
                                .inner_margin(egui::Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(status).size(13.0).strong().color(
                                        if monitor.active {
                                            palette.success
                                        } else {
                                            palette.warning
                                        },
                                    ));
                                });
                        });
                        let mode = monitor
                            .geometry
                            .as_ref()
                            .map(|g| {
                                format!(
                                    "{} × {} · {}{}",
                                    g.effective_size().0,
                                    g.effective_size().1,
                                    match g.rotation {
                                        2 => "Portrait",
                                        3 => "Landscape flipped",
                                        4 => "Portrait flipped",
                                        _ => "Landscape",
                                    },
                                    if g.x == 0 && g.y == 0 {
                                        " · Primary"
                                    } else {
                                        ""
                                    }
                                )
                            })
                            .unwrap_or_else(|| "Not part of the active desktop".into());
                        let model = monitor.name.trim();
                        let summary = if model.is_empty()
                            || self
                                .settings
                                .title(monitor)
                                .trim()
                                .eq_ignore_ascii_case(model)
                        {
                            mode
                        } else {
                            format!("{model} · {mode}")
                        };
                        // Align with the leftmost dots of the 28-point grip.
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 10,
                                ..egui::Margin::ZERO
                            })
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&summary).small().weak())
                                        .truncate(),
                                )
                                .on_hover_text(&summary);
                            });
                        monitor_information(ui, monitor);
                        let content = ui.min_rect();
                        let action_height = ui
                            .spacing()
                            .interact_size
                            .y
                            .max(
                                ui.text_style_height(&egui::TextStyle::Button)
                                    + 2.0 * ui.spacing().button_padding.y,
                            )
                            .ceil();
                        let natural_height = content.height() + 4.0 + action_height + 22.0;
                        let target_height = MONITOR_CARD_HEIGHT.max(natural_height);
                        let footer_top = content.top() + target_height - 22.0 - action_height;
                        ui.add_space((footer_top - ui.cursor().top()).max(0.0));
                        ui.allocate_ui_with_layout(
                            Vec2::new(inner_width, action_height),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.set_min_size(Vec2::new(inner_width, action_height));
                                if ui
                                    .add_enabled(
                                        self.can_toggle_monitor(&monitor.path),
                                        egui::Button::new(if monitor.active {
                                            "Disable"
                                        } else {
                                            "Enable"
                                        })
                                        .min_size(Vec2::new(84.0, action_height)),
                                    )
                                    .clicked()
                                {
                                    match desired_for_toggle(&self.monitors, &monitor.path) {
                                        Ok(set) => self.request(
                                            set,
                                            format!("Monitor '{}'", self.settings.title(monitor)),
                                            None,
                                            ctx,
                                        ),
                                        Err(error) => self.report(error, true),
                                    }
                                }
                                let index = self
                                    .monitors
                                    .iter()
                                    .position(|item| item.path == monitor.path);
                                let movable = !self.busy
                                    && !self.modal_active()
                                    && self.storage_ok
                                    && !self.shutting_down();
                                for (label, direction, tooltip) in [
                                    ("↓", 1_isize, "Move monitor down"),
                                    ("↑", -1, "Move monitor up"),
                                ] {
                                    let target = index
                                        .and_then(|index| index.checked_add_signed(direction))
                                        .and_then(|index| self.monitors.get(index))
                                        .map(|item| item.path.clone());
                                    let button = ui
                                        .add_enabled(
                                            movable && target.is_some(),
                                            egui::Button::new(label)
                                                .min_size(Vec2::new(30.0, action_height)),
                                        )
                                        .on_hover_text(tooltip);
                                    button.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            movable && target.is_some(),
                                            tooltip,
                                        )
                                    });
                                    if button.clicked()
                                        && let Some(target) = target
                                    {
                                        self.reorder_monitors(&monitor.path, &target);
                                    }
                                }
                            },
                        );
                        ui.expand_to_include_rect(egui::Rect::from_min_size(
                            ui.min_rect().min,
                            Vec2::new(inner_width, target_height - 22.0),
                        ));
                        natural_height
                    });
                (frame.response, frame.inner)
            },
        )
        .inner
    }

    fn fit_monitor_window(
        &mut self,
        ctx: &egui::Context,
        scroll: &egui::scroll_area::ScrollAreaOutput<()>,
    ) {
        let viewport = ctx.input(|input| input.viewport().clone());
        let Some(inner) = viewport.inner_rect.map(|rect| rect.size()) else {
            return;
        };
        if viewport.maximized == Some(true) || viewport.fullscreen == Some(true) {
            self.last_window_size_request = None;
            return;
        }
        let screen = viewport.monitor_size.unwrap_or(Vec2::new(1920.0, 1080.0));
        let width = monitor_window_width(
            if self.tab == 0 {
                self.monitors.len()
            } else {
                0
            },
            screen.x,
        );
        let max_height = (screen.y - 80.0).max(300.0);
        let size = if (inner.x - width).abs() > 2.0 {
            // Measure wrapped content only after Windows applies the target width.
            Vec2::new(width, inner.y.min(max_height))
        } else {
            // egui reports the revealed portion of the details each frame.
            // Follow that height directly so the footer and window move with
            // the card, instead of waiting for the reveal to finish.
            let chrome = (inner.y - scroll.inner_rect.height()).max(0.0);
            Vec2::new(
                width,
                (chrome + scroll.content_size.y + 2.0)
                    .clamp(300.0, max_height)
                    .ceil(),
            )
        };
        if (inner - size).abs().max_elem() < 1.0 {
            self.last_window_size_request = None;
        } else if self.last_window_size_request != Some(size) {
            self.last_window_size_request = Some(size);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }

    fn monitors(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        if let Some(path) = self.topology(ui) {
            if self.can_toggle_monitor(&path) {
                let title = self
                    .monitors
                    .iter()
                    .find(|m| m.path == path)
                    .map(|m| self.settings.title(m))
                    .unwrap_or_else(|| "Display".into());
                match desired_for_toggle(&self.monitors, &path) {
                    Ok(targets) => self.request(targets, format!("Monitor '{title}'"), None, ctx),
                    Err(error) => self.report(error, true),
                }
            }
        }
        ui.add_space(6.0);
        let columns = monitor_columns_at_width(self.monitors.len(), ui.available_width());
        let width =
            (ui.available_width() - MONITOR_CARD_GAP * (columns - 1) as f32) / columns as f32;
        let mut natural_height = MONITOR_CARD_HEIGHT;
        let mut moved = None;
        egui::Grid::new("monitor-card-grid")
            .num_columns(columns)
            .min_col_width(width)
            .max_col_width(width)
            .spacing(Vec2::splat(MONITOR_CARD_GAP))
            .show(ui, |ui| {
                for (index, monitor) in self.monitors.clone().into_iter().enumerate() {
                    let (response, height) = self.monitor_card(ui, ctx, &monitor, width);
                    natural_height = natural_height.max(height);
                    if let Some(payload) = response.dnd_hover_payload::<String>() {
                        if *payload != monitor.path {
                            ui.painter().rect_stroke(
                                response.rect,
                                10.0,
                                egui::Stroke::new(2.0, palette.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    if let Some(payload) = response.dnd_release_payload::<String>() {
                        if *payload != monitor.path {
                            moved = Some((payload.as_ref().clone(), monitor.path));
                        }
                    }
                    if (index + 1) % columns == 0 {
                        ui.end_row();
                    }
                }
            });
        if (natural_height - self.monitor_card_height).abs() > 0.5 {
            self.monitor_card_height = natural_height;
            ctx.request_repaint();
        }
        if let Some((from, to)) = moved {
            self.reorder_monitors(&from, &to);
        }
    }
    fn reorder_monitors(&mut self, from: &str, to: &str) {
        if self.busy || self.modal_active() || !self.storage_ok || self.shutting_down() {
            return;
        }
        let mut ordered = self.monitors.clone();
        if move_monitor(&mut ordered, from, to) {
            let mut next = self.settings.clone();
            next.order = ordered.iter().map(|monitor| monitor.path.clone()).collect();
            if self.save_settings(next) {
                self.monitors = ordered;
            }
        }
    }
    fn monitor_active_badge(&self, ui: &mut egui::Ui) {
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        let active = active_set(&self.monitors).len();
        let all_active = active > 0 && active == self.monitors.len();
        egui::Frame::new()
            .fill(if all_active {
                palette.success_fill
            } else {
                palette.control
            })
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("{active} of {} active", self.monitors.len()))
                        .size(13.0)
                        .strong()
                        .color(if all_active {
                            palette.success
                        } else {
                            palette.text
                        }),
                );
            });
    }
    fn profiles_ui(&mut self, ui: &mut egui::Ui) {
        let palette = theme::Palette::new(ui.visuals().dark_mode);
        ui.horizontal(|ui| {
            ui.heading("Saved profiles");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} saved", self.settings.profiles.len()))
                        .small()
                        .weak(),
                );
            });
        });
        ui.label(
            RichText::new("Select a profile to review its enabled monitors, then click Apply.")
                .small()
                .weak(),
        );
        ui.add_space(6.0);
        if self.settings.profiles.is_empty() {
            ui.label("No profiles saved yet. Save your current monitor set to create one.");
        }
        let mut selection = None;
        let mut primary_change: Option<(String, Option<String>)> = None;
        for profile in &self.settings.profiles {
            let selected = profile.name == self.settings.selected;
            let current = self.reliable && profile_matches(profile, &self.monitors);
            let border = if selected {
                egui::Stroke::new(1.0_f32, palette.accent)
            } else {
                egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color)
            };
            egui::Frame::new()
                .fill(if selected {
                    palette.selected_card
                } else {
                    palette.surface
                })
                .stroke(border)
                .corner_radius(10.0)
                .inner_margin(16.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&profile.name).size(18.0).strong());
                            ui.label(
                                RichText::new(format!(
                                    "{} {} enabled",
                                    profile.targets.len(),
                                    if profile.targets.len() == 1 {
                                        "monitor"
                                    } else {
                                        "monitors"
                                    }
                                ))
                                .small()
                                .weak(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if (!selected || !current)
                                && ui
                                    .add_enabled(
                                        !selected && !self.busy && self.storage_ok,
                                        egui::Button::new(if selected {
                                            "Selected"
                                        } else {
                                            "Select profile"
                                        }),
                                    )
                                    .clicked()
                            {
                                selection = Some(profile.name.clone());
                            }
                            if current {
                                ui.add(
                                    egui::Button::new(
                                        RichText::new("Current").color(palette.success),
                                    )
                                    .fill(palette.success_fill)
                                    .stroke(egui::Stroke::NONE)
                                    .corner_radius(6.0)
                                    .sense(egui::Sense::hover()),
                                );
                            }
                        });
                    });
                    ui.add_space(5.0);
                    let mut targets: Vec<_> = profile.targets.iter().collect();
                    targets.sort_by_key(|p| {
                        self.settings
                            .order
                            .iter()
                            .position(|k| k == *p)
                            .unwrap_or(usize::MAX)
                    });
                    ui.horizontal_wrapped(|ui| {
                        for target in targets {
                            let connected = self.monitors.iter().find(|m| &m.path == target);
                            let name = connected
                                .map(|m| self.settings.title(m))
                                .or_else(|| self.settings.aliases.get(target).cloned())
                                .unwrap_or_else(|| "Unavailable display".into());
                            let unavailable = self.reliable && connected.is_none();
                            egui::Frame::new()
                                .fill(ui.visuals().extreme_bg_color)
                                .corner_radius(6.0)
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(if unavailable {
                                            format!("{name} · disconnected")
                                        } else {
                                            name
                                        })
                                        .small(),
                                    );
                                });
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Main display:");
                        let mut chosen = profile.primary.clone();
                        let label = chosen
                            .as_ref()
                            .map(|path| {
                                self.monitors
                                    .iter()
                                    .find(|m| &m.path == path)
                                    .map(|m| self.settings.title(m))
                                    .or_else(|| self.settings.aliases.get(path).cloned())
                                    .unwrap_or_else(|| "Unavailable display".into())
                            })
                            .unwrap_or_else(|| "Keep current main if possible".into());
                        ui.add_enabled_ui(!self.busy && self.storage_ok, |ui| {
                            egui::ComboBox::from_id_salt(("profile-primary", &profile.name))
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut chosen,
                                        None,
                                        "Keep current main if possible",
                                    );
                                    for path in &profile.targets {
                                        let name = self
                                            .monitors
                                            .iter()
                                            .find(|m| &m.path == path)
                                            .map(|m| self.settings.title(m))
                                            .or_else(|| self.settings.aliases.get(path).cloned())
                                            .unwrap_or_else(|| "Unavailable display".into());
                                        ui.selectable_value(&mut chosen, Some(path.clone()), name);
                                    }
                                });
                        });
                        if chosen != profile.primary {
                            primary_change = Some((profile.name.clone(), chosen));
                        }
                    });
                });
            ui.add_space(3.0);
        }
        if let Some((name, primary)) = primary_change {
            let mut next = self.settings.clone();
            if let Some(profile) = next.profiles.iter_mut().find(|p| p.name == name) {
                profile.primary = primary;
                if let Err(error) = next.validate() {
                    self.report(error, true);
                } else if self.save_settings(next) {
                    self.report(
                        "Main display choice saved. Apply the profile to use it.",
                        false,
                    );
                }
            }
        }
        if let Some(name) = selection {
            let mut next = self.settings.clone();
            next.selected = name;
            self.startup_pending = false;
            if self.save_settings(next) {
                self.status.clear();
            }
        }
    }
    fn settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Settings");
        ui.add_space(8.0);
        let old = self.settings_draft.preferences.clone();
        ui.checkbox(&mut self.settings_draft.preferences.dark, "Dark appearance");
        ui.checkbox(
            &mut self.settings_draft.preferences.always_on_top,
            "Always on top",
        );
        ui.add_enabled(
            self.tray_available(),
            egui::Checkbox::new(
                &mut self.settings_draft.preferences.minimise_to_tray,
                "Close to notification area",
            ),
        );
        if ui
            .checkbox(&mut self.startup_choice, "Start with Windows")
            .changed()
        {
            self.startup_choice_dirty = true;
        }
        ui.checkbox(
            &mut self.settings_draft.preferences.confirm_disabling,
            "Confirm before disabling monitors",
        );
        ui.checkbox(
            &mut self.settings_draft.preferences.apply_on_start,
            "Apply selected profile when this app opens",
        );
        if old.dark != self.settings_draft.preferences.dark {
            Self::set_theme(ctx, self.settings_draft.preferences.dark);
        }
        ui.separator();
        ui.heading("Monitor names");
        let font = egui::TextStyle::Body.resolve(ui.style());
        let label_width = self
            .monitors
            .iter()
            .map(|m| {
                ui.painter()
                    .layout_no_wrap(m.name.clone(), font.clone(), ui.visuals().text_color())
                    .size()
                    .x
            })
            .fold(80.0_f32, f32::max)
            .min(180.0);
        let field_width = (ui.available_width() - label_width - 12.0).max(100.0);
        egui::Grid::new("monitor-name-fields")
            .num_columns(2)
            .spacing(Vec2::new(12.0, 10.0))
            .show(ui, |ui| {
                for m in &self.monitors {
                    ui.add_sized([label_width, 26.0], egui::Label::new(&m.name).truncate());
                    monitor_alias_editor(
                        ui,
                        &m.path,
                        self.settings_draft
                            .aliases
                            .entry(m.path.clone())
                            .or_default(),
                        field_width,
                    );
                    ui.end_row();
                }
            });
        ui.add_space(10.0);
        ui.label("Fallback primary when the current primary is disabled");
        egui::ComboBox::from_id_salt("fallback")
            .selected_text(fallback_label(&self.settings_draft, &self.monitors))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.settings_draft.fallback, None, "Windows chooses");
                for m in &self.monitors {
                    let title = self.settings.title(m);
                    ui.selectable_value(
                        &mut self.settings_draft.fallback,
                        Some(m.path.clone()),
                        title,
                    );
                }
            });
        ui.add_space(14.0);
        if ui
            .add_enabled(self.storage_ok, egui::Button::new("Save settings"))
            .clicked()
        {
            self.save_settings_page();
        }
        ui.separator();
        ui.label(
            RichText::new(concat!(
                "Monitor Switcher ",
                env!("CARGO_PKG_VERSION"),
                " · Windows x64"
            ))
            .weak(),
        );
        ui.label("Uses Windows’ Segoe UI when available. Fallback fonts, application assets and runtime code are embedded.");
        ui.hyperlink_to(
            "Source repository",
            "https://github.com/cantwalkwontrun/monitor-switcher-rust",
        );
        ui.collapsing("Open-source licences", |ui| {
            ui.label("GPL-3.0-only · Copyright © 2026 Monitor Switcher contributors");
            ui.label(
                "The GPL and complete dependency licence bundle are embedded in this executable.",
            );
            if ui.button("Copy all licence texts").clicked() {
                ctx.copy_text(format!(
                    "{}\n\n{}",
                    include_str!("../LICENSE"),
                    include_str!("../assets/THIRD-PARTY-LICENCES.txt")
                ));
            }
        });
    }
    fn footer_mood(&self) -> pixel_runner::Mood {
        use pixel_runner::Mood;
        if self.display_off_due.is_some() {
            Mood::Surprised
        } else if self.quarantined || (self.error && !self.status.is_empty()) {
            Mood::Worried
        } else if self.busy {
            Mood::Thinking
        } else if self.modal_active() {
            Mood::Curious
        } else {
            Mood::Content
        }
    }
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let fill = ui.visuals().panel_fill;
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(16, 5)))
            .show(ui, |ui| {
                if self.busy { ui.horizontal(|ui| { ui.spinner(); ui.label("Working…"); }); }
                if let Some(deadline) = self.display_off_due {
                    let seconds = if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(1) { 2 } else { 1 };
                    ui.label(format!("Turning off displays in {seconds}…"));
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).color(if self.error {
                        ui.visuals().error_fg_color
                    } else { ui.visuals().text_color() }));
                }
                if self.quarantined {
                    ui.label(RichText::new("Display changes locked · Check Windows Display Settings before restarting.").color(ui.visuals().warn_fg_color));
                }
                let mood = self.footer_mood();
                self.footer_runner.show(ui, mood);
            });
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.save_dialog {
            egui::Modal::new(egui::Id::new("save_profile")).show(ctx, |ui| {
                ui.heading("Save enabled monitors");
                ui.label("Save the enabled monitors and optionally their main display. Windows controls the arrangement.");
                ui.add(egui::TextEdit::singleline(&mut self.save_name).char_limit(100));
                ui.horizontal(|ui| {
                    ui.label("Main display:");
                    let label = save_primary_label(self.save_primary.as_deref(), &self.settings, &self.monitors);
                    egui::ComboBox::from_id_salt("save-profile-primary").selected_text(label).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.save_primary, None, "Keep current main if possible");
                        for monitor in self.monitors.iter().filter(|m| m.active) {
                            ui.selectable_value(&mut self.save_primary, Some(monitor.path.clone()), self.settings.title(monitor));
                        }
                    });
                });
                let exists = self.settings.profiles.iter().any(|p| profile_names_equal(&p.name, self.save_name.trim()));
                ui.horizontal(|ui| {
                    if ui.add_enabled(profile_name_valid(self.save_name.trim()) && self.reliable && !self.busy && self.storage_ok, primary_button(ui, if exists { "Replace profile" } else { "Save profile" })).clicked() {
                        match active_geometry(&self.monitors) {
                            Ok(baseline) => self.preflight(PreflightAction::Save { name: self.save_name.clone(), primary: self.save_primary.clone(), baseline }, ctx),
                            Err(error) => self.report(error, true),
                        }
                    }
                    if ui.button("Cancel").clicked() { self.save_dialog = false; }
                });
            });
        }
        if let Some(targets) = self.pending.clone() {
            egui::Modal::new(egui::Id::new("confirm_apply")).show(ctx, |ui| {
                ui.heading("Apply monitor profile?");
                ui.label("This will change which monitors are enabled.");
                for m in &self.monitors {
                    let enabled = targets.contains(&m.path);
                    if enabled != m.active {
                        ui.label(format!(
                            "{}: {}",
                            if enabled { "Enable" } else { "Disable" },
                            self.settings.title(m)
                        ));
                    }
                }
                if let Some(path) = &self.pending_primary {
                    let title = self
                        .monitors
                        .iter()
                        .find(|m| &m.path == path)
                        .map(|m| self.settings.title(m))
                        .unwrap_or_else(|| "Unavailable display".into());
                    ui.label(format!("Main display: {title}"));
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.busy && self.reliable && !self.quarantined && self.storage_ok,
                            egui::Button::new("Apply"),
                        )
                        .clicked()
                    {
                        match active_geometry(&self.monitors) {
                            Ok(baseline) => self.preflight(
                                PreflightAction::Apply {
                                    targets: targets.clone(),
                                    name: self.pending_name.clone(),
                                    primary: self.pending_primary.clone(),
                                    baseline,
                                },
                                ctx,
                            ),
                            Err(error) => self.report(error, true),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.pending = None;
                        self.pending_primary = None;
                    }
                });
            });
        }
        if let Some(name) = self.delete_profile.clone() {
            egui::Modal::new(egui::Id::new("delete_profile")).show(ctx, |ui| {
                ui.heading(format!("Delete '{name}'?"));
                ui.label(
                    "This deletes the saved profile. Your Windows display setup is unchanged.",
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.storage_ok && !self.busy,
                            egui::Button::new("Delete profile"),
                        )
                        .clicked()
                    {
                        if self.delete_saved_profile(&name) {
                            self.delete_profile = None;
                            self.report("Profile deleted.", false);
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.delete_profile = None;
                    }
                });
            });
        }
    }
}

impl eframe::App for Application {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.background_logic(ctx);
        self.process_display_off(Instant::now(), ctx, || {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
            };
            let posted = match frame.window_handle().map(|handle| handle.as_raw()) {
                Ok(RawWindowHandle::Win32(window)) => unsafe {
                    PostMessageW(
                        window.hwnd.get() as _,
                        WM_SYSCOMMAND,
                        SC_MONITORPOWER as usize,
                        2,
                    ) != 0
                },
                _ => false,
            };
            if posted {
                Ok(())
            } else {
                Err("Unable to turn off the displays.".into())
            }
        });
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui.set_style(ctx.global_style());
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(ctx.global_style().visuals.panel_fill)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if navigation_tabs(ui, &mut self.tab) {
                        self.footer_runner.react(pixel_runner::Mood::Curious);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .small()
                                .color(if ui.visuals().dark_mode {
                                    ui.visuals().hyperlink_color
                                } else {
                                    ui.visuals().selection.bg_fill
                                }),
                        );
                    });
                });
            });
        self.sync_live_preferences(&ctx);
        self.status_bar(ui);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ctx.global_style().visuals.panel_fill)
                    .inner_margin(16.0),
            )
            .show(ui, |ui| {
                if self.tab <= 1 {
                    self.profile_strip(ui, &ctx);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Refresh"))
                            .clicked()
                        {
                            self.scan(&ctx);
                        }
                        if ui
                            .add_enabled(
                                self.reliable && !self.busy && self.storage_ok,
                                egui::Button::new("Save current set"),
                            )
                            .clicked()
                        {
                            self.save_name = self.settings.selected.clone();
                            self.save_primary = current_primary(&self.monitors);
                            self.save_dialog = true;
                        }
                        if self.tab == 1
                            && ui
                                .add_enabled(
                                    !self.busy
                                        && self.storage_ok
                                        && self.settings.profile().is_some(),
                                    egui::Button::new("Delete profile…"),
                                )
                                .clicked()
                        {
                            self.delete_profile = Some(self.settings.selected.clone());
                        }
                        if self.tab == 0
                            && ui
                                .add_enabled(
                                    self.can_turn_off_displays(),
                                    egui::Button::new("Turn off displays"),
                                )
                                .on_hover_text(
                                    "Move the mouse or press a key to wake the displays.",
                                )
                                .clicked()
                        {
                            self.turn_off_displays(&ctx);
                        }
                        if self.tab == 0 {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    self.monitor_active_badge(ui);
                                },
                            );
                        }
                    });
                    ui.add_space(6.0);
                }
                let scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        0 => self.monitors(ui, &ctx),
                        1 => self.profiles_ui(ui),
                        2 => self.settings_ui(ui, &ctx),
                        _ => {
                            ui.heading("Diagnostics");
                            ui.horizontal(|ui| {
                                if ui.button("Copy diagnostics").clicked() {
                                    ctx.copy_text(
                                        std::fs::read_to_string(self.dir.join("diagnostics.log"))
                                            .unwrap_or_default(),
                                    );
                                }
                                if ui.button("Clear diagnostics").clicked() {
                                    match std::fs::remove_file(self.dir.join("diagnostics.log")) {
                                        Ok(()) => self.report("Diagnostics cleared.", false),
                                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                                        Err(e) => self.report(e.to_string(), true),
                                    }
                                }
                            });
                            let mut log = std::fs::read_to_string(self.dir.join("diagnostics.log"))
                                .unwrap_or_default();
                            ui.add(
                                egui::TextEdit::multiline(&mut log)
                                    .code_editor()
                                    .desired_width(f32::INFINITY)
                                    .interactive(false),
                            );
                        }
                    });
                self.fit_monitor_window(&ctx, &scroll);
            });
        self.dialogs(&ctx);
        self.sync_live_preferences(&ctx);
        self.publish_tray_state();
        // A modal may have closed during this UI pass; resume its scan deadline.
        self.schedule_background_wake(&ctx);
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|a| a == "--inspect") {
        // Read-only hardware check. It never imports settings or changes topology.
        let result = display::detect()
            .and_then(|m| serde_json::to_string_pretty(&m).map_err(|e| e.to_string()));
        let output = args
            .iter()
            .position(|a| a == "--output")
            .and_then(|i| args.get(i + 1));
        match result {
            Ok(text) => {
                if let Some(path) = output {
                    if std::fs::write(path, text).is_err() {
                        std::process::exit(2);
                    }
                } else {
                    println!("{text}");
                }
            }
            Err(e) => {
                if let Some(path) = output {
                    let _ = std::fs::write(path, e);
                }
                std::process::exit(1);
            }
        }
        return;
    }
    let _instance = match tray::Instance::acquire() {
        Ok(Some(i)) => i,
        Ok(None) => return,
        Err(e) => {
            show_error(&e);
            return;
        }
    };
    let image = image::load_from_memory_with_format(
        include_bytes!("../assets/app.ico"),
        image::ImageFormat::Ico,
    )
    .expect("Embedded icon")
    .into_rgba8();
    let icon = egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Monitor Switcher")
            .with_inner_size([640.0, 760.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(icon),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        "Monitor Switcher",
        options,
        Box::new(|cc| Ok(Box::new(Application::new(cc)))),
    ) {
        show_error(&e.to_string());
    }
}

fn show_error(message: &str) {
    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            windows_sys::core::w!("Monitor Switcher"),
            windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_count_shares_the_action_row_at_minimum_width() {
        fn collect(shape: &egui::epaint::Shape, labels: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::epaint::Shape::Text(text) => labels.push((
                    text.galley.text().into(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, labels);
                    }
                }
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        Application::configure_egui(&ctx);
        let mut app = application();
        let mut frame = eframe::Frame::_new_kittest();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(480.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut app, ui, &mut frame),
        );
        let mut labels = Vec::new();
        for shape in &output.shapes {
            collect(&shape.shape, &mut labels);
        }
        let row: Vec<_> = ["Refresh", "Save current set", "Turn off displays"]
            .into_iter()
            .map(|label| labels.iter().find(|(text, _)| text == label).unwrap().1)
            .collect();
        let badge = labels
            .iter()
            .find(|(text, _)| text.ends_with(" of 1 active"))
            .unwrap()
            .1;
        assert!(
            row.iter()
                .all(|rect| (rect.center().y - badge.center().y).abs() < 2.0)
        );
        assert!(badge.left() > row[2].right());
        assert!(badge.right() < 480.0);
        assert!(!labels.iter().any(|(label, _)| label == "Your monitors:"));
        output.drop_without_applying_deltas();
    }

    #[test]
    fn compact_style_reduces_button_and_dropdown_heights_without_shrinking_text() {
        fn sizes(old: bool) -> (f32, f32, f32) {
            let ctx = egui::Context::default();
            Application::configure_egui(&ctx);
            let mut sizes = (0.0, 0.0, 0.0);
            let output = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    if old {
                        ui.spacing_mut().button_padding.y = 8.0;
                    }
                    sizes = (
                        ui.button("Refresh").rect.height(),
                        egui::ComboBox::from_id_salt("compact-profile-test")
                            .selected_text("Default")
                            .show_ui(ui, |_| {})
                            .response
                            .rect
                            .height(),
                        egui::TextStyle::Button.resolve(ui.style()).size,
                    );
                });
            });
            output.drop_without_applying_deltas();
            sizes
        }
        let old = sizes(true);
        let compact = sizes(false);
        assert!(
            compact.0 <= old.0 - 6.0,
            "Button height: {old:?} -> {compact:?}"
        );
        assert!(
            compact.1 <= old.1 - 6.0,
            "Dropdown height: {old:?} -> {compact:?}"
        );
        assert_eq!(compact.2, old.2);
    }

    #[test]
    fn rounded_navigation_fits_the_compact_window_and_switches_tabs() {
        let ctx = egui::Context::default();
        Application::configure_egui(&ctx);
        let mut selected = 0;
        let mut draw = |events| {
            let mut changed = false;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(480.0, 200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            changed = navigation_tabs(ui, &mut selected);
                            ui.label(concat!("v", env!("CARGO_PKG_VERSION")));
                        });
                    });
                },
            );
            let diagnostics = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == "Diagnostics" => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap();
            let palette = theme::Palette::new(true);
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Rect(rect) if rect.fill == palette.selected_card && rect.rect.right() < 480.0)));
            assert!(diagnostics.x < 420.0);
            output.drop_without_applying_deltas();
            (diagnostics, changed, selected)
        };
        let (diagnostics, _, _) = draw(vec![]);
        for pressed in [true, false] {
            let (_, changed, value) = draw(vec![
                egui::Event::PointerMoved(diagnostics),
                egui::Event::PointerButton {
                    pos: diagnostics,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
            if !pressed {
                assert!(changed);
                assert_eq!(value, 3);
            }
        }
    }

    #[test]
    fn monitor_grid_thresholds_and_screen_limits_are_predictable() {
        for (count, columns) in [
            (0, 1),
            (1, 1),
            (3, 1),
            (4, 2),
            (6, 2),
            (7, 3),
            (9, 3),
            (40, 3),
        ] {
            assert_eq!(monitor_columns(count), columns);
            assert_eq!(monitor_columns_at_width(count, 1400.0), columns);
        }
        assert_eq!(monitor_columns_at_width(8, 480.0), 1);
        assert_eq!(monitor_columns_at_width(8, 850.0), 2);
        assert_eq!(monitor_window_width(3, 1920.0), 640.0);
        assert_eq!(monitor_window_width(6, 1920.0), 880.0);
        assert_eq!(monitor_window_width(7, 1920.0), 1240.0);
        assert!(monitor_window_width(7, 1080.0) < 1080.0);
    }

    #[test]
    fn fixed_window_fits_content_and_tab_changes_without_retrying_unchanged_sizes() {
        fn pass(app: &mut Application, ctx: &egui::Context, size: Vec2, body: f32) -> Vec<Vec2> {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut input = egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            };
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.inner_rect = Some(rect);
            viewport.monitor_size = Some(Vec2::new(1920.0, 1080.0));
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let scroll = egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.allocate_space(Vec2::new(180.0, body));
                        });
                    app.fit_monitor_window(ctx, &scroll);
                });
            });
            let sizes = output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|command| {
                    if let egui::ViewportCommand::InnerSize(size) = command {
                        Some(*size)
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            sizes
        }
        let mut app = application();
        app.monitors = vec![app.monitors[0].clone(); 4];
        let ctx = egui::Context::default();
        assert_eq!(
            pass(&mut app, &ctx, Vec2::new(640.0, 600.0), 180.0),
            vec![Vec2::new(880.0, 600.0)]
        );
        assert!(pass(&mut app, &ctx, Vec2::new(640.0, 600.0), 180.0).is_empty());
        assert_eq!(
            pass(&mut app, &ctx, Vec2::new(880.0, 600.0), 1200.0),
            vec![Vec2::new(880.0, 1000.0)]
        );
        assert_eq!(
            pass(&mut app, &ctx, Vec2::new(880.0, 1000.0), 180.0),
            vec![Vec2::new(880.0, 300.0)]
        );
        app.tab = 2;
        assert_eq!(
            pass(&mut app, &ctx, Vec2::new(880.0, 300.0), 600.0),
            vec![Vec2::new(640.0, 300.0)]
        );
        let grown = pass(&mut app, &ctx, Vec2::new(640.0, 300.0), 600.0)[0];
        assert!((600.0..=650.0).contains(&grown.y));
        assert!(pass(&mut app, &ctx, grown, 600.0).is_empty());
    }

    #[test]
    fn window_follows_intermediate_frames_of_a_details_reveal_in_both_directions() {
        let ctx = egui::Context::default();
        let mut app = application();
        let mut height = 450.0;
        let mut time = 0.0;
        let mut frame = |height: &mut f32| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(640.0, *height));
            let mut input = egui::RawInput {
                screen_rect: Some(rect),
                time: Some(time),
                ..Default::default()
            };
            time += 1.0 / 60.0;
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.inner_rect = Some(rect);
            viewport.monitor_size = Some(Vec2::new(1920.0, 1080.0));
            let mut header = None;
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let scroll = egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.allocate_space(Vec2::new(100.0, 380.0));
                            header = Some(
                                egui::CollapsingHeader::new("Monitor details")
                                    .show(ui, |ui| {
                                        ui.allocate_space(Vec2::new(100.0, 180.0));
                                    })
                                    .header_response
                                    .id,
                            );
                        });
                    app.fit_monitor_window(&ctx, &scroll);
                });
            });
            for command in &output.viewport_output[&egui::ViewportId::ROOT].commands {
                if let egui::ViewportCommand::InnerSize(size) = command {
                    *height = size.y;
                }
            }
            output.drop_without_applying_deltas();
            header.unwrap()
        };
        let id = frame(&mut height);
        frame(&mut height);
        let closed_height = height;
        for opening in [true, false] {
            let initial = height;
            let mut state =
                egui::collapsing_header::CollapsingState::load_with_default_open(&ctx, id, false);
            state.set_open(opening);
            state.store(&ctx);
            let mut heights = vec![height];
            for _ in 0..24 {
                frame(&mut height);
                if Some(&height) != heights.last() {
                    heights.push(height);
                }
            }
            assert!(
                heights.len() >= 5,
                "Expected intermediate heights: {heights:?}"
            );
            assert!(
                heights
                    .windows(2)
                    .all(|pair| (pair[1] > pair[0]) == opening),
                "{heights:?}"
            );
            assert!((height - initial).abs() >= 175.0);
        }
        assert!((height - closed_height).abs() <= 1.0);
    }

    #[test]
    fn disabled_caption_is_centred_with_its_monitor_buttons() {
        fn labels(shape: &egui::epaint::Shape, output: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::epaint::Shape::Text(shape) => output.push((
                    shape.galley.text().into(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        labels(shape, output);
                    }
                }
                _ => {}
            }
        }
        let mut app = application();
        app.monitors[0].geometry = Some(Geometry {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            rotation: 1,
        });
        let mut disabled = app.monitors[0].clone();
        disabled.path = r"\\?\DISPLAY#MODEL#DISABLED#{GUID}".into();
        disabled.active = false;
        disabled.geometry = None;
        app.settings
            .aliases
            .insert(disabled.path.clone(), "Left".into());
        app.monitors.push(disabled);
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
            style.spacing.button_padding = Vec2::new(13.0, 8.0);
        });
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(800.0, 500.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    app.topology(ui);
                });
            },
        );
        let mut text = Vec::new();
        for shape in &output.shapes {
            labels(&shape.shape, &mut text);
        }
        let caption = text
            .iter()
            .find(|(label, _)| label == "Disabled displays")
            .unwrap()
            .1;
        let button = text.iter().find(|(label, _)| label == "Left").unwrap().1;
        assert!((caption.center().y - button.center().y).abs() <= 1.0);
        assert!(((caption.left() + button.right() + 28.0) / 2.0 - 400.0).abs() <= 1.0);
        output.drop_without_applying_deltas();
    }

    #[test]
    fn monitor_titles_align_left_and_the_old_help_paragraph_is_gone() {
        fn collect(
            shape: &egui::epaint::Shape,
            text: &mut Vec<(String, egui::Rect, Vec<f32>)>,
            cards: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::epaint::Shape::Text(shape) => text.push((
                    shape.galley.text().into(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                    shape
                        .galley
                        .rows
                        .iter()
                        .map(|row| row.rect().left() + shape.pos.x)
                        .collect(),
                )),
                egui::epaint::Shape::Rect(shape)
                    if shape.fill == theme::Palette::new(true).surface
                        && shape.rect.height() >= MONITOR_CARD_HEIGHT - 1.0 =>
                {
                    cards.push(shape.rect)
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, text, cards);
                    }
                }
                _ => {}
            }
        }
        for count in [1, 3, 4, 7] {
            let mut app = application();
            let template = app.monitors[0].clone();
            app.monitors = (0..count)
                .map(|index| {
                    let path = format!(r"\\?\DISPLAY#MODEL#LEFTALIGNED{index}#{{GUID}}");
                    app.settings
                        .aliases
                        .insert(path.clone(), format!("Monitor card {index}"));
                    Monitor {
                        path,
                        geometry: None,
                        ..template.clone()
                    }
                })
                .collect();
            let ctx = egui::Context::default();
            let mut labels = Vec::new();
            let mut cards = Vec::new();
            for _ in 0..4 {
                labels.clear();
                cards.clear();
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(monitor_window_width(count, 1920.0), 2000.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| app.monitors(ui, &ctx));
                    },
                );
                for shape in &output.shapes {
                    collect(&shape.shape, &mut labels, &mut cards);
                }
                output.drop_without_applying_deltas();
            }
            assert_eq!(cards.len(), count);
            assert!(!labels.iter().any(|(text, _, _)| text == "Your monitors:"));
            assert!(
                !labels
                    .iter()
                    .any(|(text, _, _)| text.starts_with("Drag the handle"))
            );
            for (index, card) in cards.iter().enumerate() {
                let title = labels
                    .iter()
                    .find(|(text, _, _)| text == &format!("Monitor card {index}"))
                    .unwrap();
                let offset = title.1.left() - card.left();
                assert!(
                    (20.0..60.0).contains(&offset),
                    "Centred title at count={count}, index={index}, offset={offset}"
                );
            }
        }
    }

    #[test]
    fn monitor_details_are_labelled_wrap_inside_the_card_and_never_repeat_the_model() {
        fn labels(shape: &egui::epaint::Shape, output: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::epaint::Shape::Text(shape) => output.push((
                    shape.galley.text().into(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        labels(shape, output);
                    }
                }
                _ => {}
            }
        }
        fn draw(
            app: &mut Application,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, Vec<(String, egui::Rect)>) {
            let mut card = egui::Rect::NOTHING;
            let monitor = app.monitors[0].clone();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(360.0, 1600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let (response, height) =
                            app.monitor_card(ui, ctx, &monitor, ui.available_width());
                        app.monitor_card_height = height.max(MONITOR_CARD_HEIGHT);
                        card = response.rect;
                    });
                },
            );
            let mut text = Vec::new();
            for shape in &output.shapes {
                labels(&shape.shape, &mut text);
            }
            output.drop_without_applying_deltas();
            (card, text)
        }
        for dark in [true, false] {
            for alias in [None, Some("Left")] {
                let mut app = application();
                app.monitors[0].name = "Example model".into();
                app.monitors[0].path =
                    format!(r"\\?\DISPLAY#MODEL#{}#{{GUID}}", "SYNTHETIC".repeat(35));
                app.monitors[0].device = r"\\.\DISPLAY12".into();
                app.monitors[0].geometry = Some(Geometry {
                    x: -2560,
                    y: 120,
                    width: 2560,
                    height: 1440,
                    rotation: 1,
                });
                if let Some(alias) = alias {
                    app.settings
                        .aliases
                        .insert(key(&app.monitors[0].path), alias.into());
                }
                let ctx = egui::Context::default();
                ctx.set_visuals(theme::visuals(dark));
                ctx.global_style_mut(|style| style.animation_time = 0.0);
                let (_, collapsed) = draw(&mut app, &ctx, vec![]);
                assert_eq!(
                    collapsed
                        .iter()
                        .filter(|(text, _)| text.starts_with("Example model"))
                        .count(),
                    1
                );
                let position = collapsed
                    .iter()
                    .find(|(text, _)| text == "Monitor information")
                    .unwrap()
                    .1
                    .center();
                for pressed in [true, false] {
                    draw(
                        &mut app,
                        &ctx,
                        vec![
                            egui::Event::PointerMoved(position),
                            egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Default::default(),
                            },
                        ],
                    );
                }
                let mut expanded = draw(&mut app, &ctx, vec![]);
                for _ in 0..3 {
                    expanded = draw(&mut app, &ctx, vec![]);
                }
                assert_eq!(
                    expanded
                        .1
                        .iter()
                        .filter(|(text, _)| text.starts_with("Example model"))
                        .count(),
                    1
                );
                for expected in [
                    "Windows source",
                    "Position",
                    "Physical identifier",
                    r"\\.\DISPLAY12",
                    "X -2560 · Y 120",
                ] {
                    assert!(
                        expanded.1.iter().any(|(text, _)| text == expected),
                        "Missing detail: {expected}"
                    );
                }
                for (_, rect) in &expanded.1 {
                    assert!(
                        expanded.0.expand(1.0).contains_rect(*rect),
                        "Monitor detail escaped its card: {rect:?}, card={:?}",
                        expanded.0
                    );
                }
                let action = expanded
                    .1
                    .iter()
                    .find(|(text, _)| text == "Disable")
                    .unwrap()
                    .1;
                assert!((10.0..30.0).contains(&(expanded.0.bottom() - action.bottom())));
            }
        }
    }

    #[test]
    fn drawn_drag_grip_has_six_dots_stable_identity_and_no_busy_drag() {
        fn draw(
            ctx: &egui::Context,
            paths: &[&str],
            enabled: bool,
            events: Vec<egui::Event>,
        ) -> (Vec<egui::Response>, usize) {
            let mut responses = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for path in paths {
                                responses.push(monitor_drag_grip(ui, path, enabled));
                            }
                        });
                    });
                },
            );
            let dots = output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::epaint::Shape::Circle(circle) if circle.radius == 1.5)).count();
            output.drop_without_applying_deltas();
            (responses, dots)
        }
        let ctx = egui::Context::default();
        let (original, dots) = draw(&ctx, &["A", "B"], true, vec![]);
        assert_eq!(dots, 12);
        let (reordered, dots) = draw(&ctx, &["B", "A"], true, vec![]);
        assert_eq!(dots, 12);
        assert_eq!(original[0].id, reordered[1].id);
        assert_eq!(original[1].id, reordered[0].id);
        for enabled in [true, false] {
            let ctx = egui::Context::default();
            let (responses, _) = draw(&ctx, &["A"], enabled, vec![]);
            let position = responses[0].rect.center();
            draw(
                &ctx,
                &["A"],
                enabled,
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            let (responses, _) = draw(
                &ctx,
                &["A"],
                enabled,
                vec![egui::Event::PointerMoved(position + Vec2::new(12.0, 0.0))],
            );
            assert_eq!(responses[0].dragged(), enabled);
        }
    }

    #[test]
    fn monitor_cards_form_equal_sized_columns_and_only_expand_the_requested_card() {
        fn collect(
            shape: &egui::epaint::Shape,
            cards: &mut Vec<egui::Rect>,
            information: &mut Vec<egui::Rect>,
            actions: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::epaint::Shape::Rect(shape)
                    if shape.fill == theme::Palette::new(true).surface
                        && shape.rect.height() >= MONITOR_CARD_HEIGHT - 1.0 =>
                {
                    cards.push(shape.rect)
                }
                egui::epaint::Shape::Text(shape)
                    if shape.galley.text() == "Monitor information" =>
                {
                    information.push(shape.galley.rect.translate(shape.pos.to_vec2()))
                }
                egui::epaint::Shape::Text(shape)
                    if matches!(shape.galley.text(), "Enable" | "Disable") =>
                {
                    actions.push(shape.galley.rect.translate(shape.pos.to_vec2()))
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, cards, information, actions);
                    }
                }
                _ => {}
            }
        }
        fn draw(
            app: &mut Application,
            ctx: &egui::Context,
            width: f32,
            events: Vec<egui::Event>,
        ) -> (Vec<egui::Rect>, Vec<egui::Rect>) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 4000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.monitors(ui, ctx));
                },
            );
            let (mut cards, mut information) = (Vec::new(), Vec::new());
            let mut actions = Vec::new();
            for shape in &output.shapes {
                collect(&shape.shape, &mut cards, &mut information, &mut actions);
            }
            assert_eq!(cards.len(), actions.len());
            for (card, action) in cards.iter().zip(&actions) {
                assert!(
                    (action.center().x - (card.right() - 11.0 - 42.0)).abs() < 1.0,
                    "The action column moved when information expanded: card={card:?}, action={action:?}"
                );
                let bottom_margin = card.bottom() - action.bottom();
                assert!(
                    (10.0..30.0).contains(&bottom_margin),
                    "Action is not at the bottom of its card: margin={bottom_margin}, card={card:?}, action={action:?}"
                );
            }
            output.drop_without_applying_deltas();
            (cards, information)
        }
        for count in [1, 3, 4, 6, 7, 9, 12, 40] {
            let mut app = application();
            let template = app.monitors[0].clone();
            app.monitors = (0..count)
                .map(|index| Monitor {
                    path: format!(
                        r"\\?\DISPLAY#MODEL#{index}{}#{{GUID}}",
                        if count == 4 {
                            "X".repeat(160)
                        } else {
                            String::new()
                        }
                    ),
                    name: "Example model".into(),
                    active: index % 2 == 0,
                    device: format!(r"\\.\DISPLAY{}", index + 1),
                    geometry: (index % 2 == 0).then_some(Geometry {
                        x: index as i32 * 1920,
                        y: 0,
                        width: 1920,
                        height: 1080,
                        rotation: 1,
                    }),
                    ..template.clone()
                })
                .collect();
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            let width = monitor_window_width(count, 1920.0);
            let mut result = (Vec::new(), Vec::new());
            for _ in 0..4 {
                result = draw(&mut app, &ctx, width, vec![]);
            }
            assert_eq!(
                result.0.len(),
                count,
                "Unexpected card count for {count} monitors"
            );
            let columns = monitor_columns(count);
            let size = result.0[0].size();
            for (index, rect) in result.0.iter().enumerate() {
                assert!((rect.width() - size.x).abs() < 1.0);
                assert!(
                    (rect.height() - size.y).abs() < 1.0,
                    "Unequal card heights for {count} monitors"
                );
                assert!(
                    rect.right() <= width && rect.left() >= 0.0,
                    "Card overflow at count {count}, width {width}: {rect:?}, all {:?}",
                    result.0
                );
                assert!((rect.top() - result.0[index / columns * columns].top()).abs() < 1.0);
                if index >= columns {
                    assert!(rect.top() > result.0[index - columns].bottom());
                }
            }
            let position = result.1[0].center();
            for pressed in [true, false] {
                draw(
                    &mut app,
                    &ctx,
                    width,
                    vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            for _ in 0..4 {
                result = draw(&mut app, &ctx, width, vec![]);
            }
            assert_eq!(result.0.len(), count);
            assert!(
                result.0[0].height() > size.y,
                "Monitor information did not expand"
            );
            assert!(
                result
                    .0
                    .iter()
                    .skip(1)
                    .all(|rect| (rect.height() - size.y).abs() < 1.0)
            );
        }
    }

    #[test]
    fn diagram_scales_monitors_proportionally_within_available_space() {
        let landscape = Geometry {
            x: -2560,
            y: 1120,
            width: 2560,
            height: 1440,
            rotation: 1,
        };
        let primary = Geometry {
            x: 0,
            y: 1120,
            width: 2560,
            height: 1440,
            rotation: 1,
        };
        let portrait = Geometry {
            x: 2560,
            y: 0,
            width: 2560,
            height: 1440,
            rotation: 4,
        };
        let (height, rects) = diagram_layout(&[&landscape, &primary, &portrait], 608.0).unwrap();
        assert!(height > 80.0 && height <= 200.0);
        let scale = rects[0].width() / 2560.0;
        assert!((rects[0].height() / 1440.0 - scale).abs() < 0.0001);
        assert!((rects[1].width() / 2560.0 - scale).abs() < 0.0001);
        assert!((rects[2].width() / 1440.0 - scale).abs() < 0.0001);
        assert!((rects[2].height() / 2560.0 - scale).abs() < 0.0001);
        assert!((rects[0].right() - rects[1].left()).abs() < 0.001);
        assert!((rects[1].right() - rects[2].left()).abs() < 0.001);
        for r in &rects {
            assert!(
                r.left() >= 0.0 && r.top() >= 0.0 && r.right() <= 608.0 && r.bottom() <= height
            );
        }
        let (_, narrow) = diagram_layout(&[&landscape, &primary, &portrait], 180.0).unwrap();
        assert!(narrow.iter().all(|r| r.is_positive() && r.right() <= 180.0));
        assert!(diagram_layout(&[], 608.0).is_none());
        assert!(diagram_layout(&[&primary], 0.0).is_none());
        let many: Vec<_> = (0..40)
            .map(|i| Geometry {
                x: i * 1920,
                y: 0,
                width: 1920,
                height: 1080,
                rotation: 1,
            })
            .collect();
        let refs: Vec<_> = many.iter().collect();
        let (height, rects) = diagram_layout(&refs, 608.0).unwrap();
        assert_eq!(rects.len(), 40);
        assert!(rects.iter().all(|r| r.is_positive()
            && r.left() >= 0.0
            && r.right() <= 608.0
            && r.bottom() <= height));
    }

    #[test]
    fn display_changes_are_debounced_and_deferred_without_idle_polling() {
        let mut app = application();
        app.display_notifications = true;
        app.last_scan = Instant::now() - MONITOR_SCAN_INTERVAL;
        assert_eq!(app.monitor_scan_delay(Instant::now()), None);
        assert_eq!(app.background_wake_delay(), None);
        let now = Instant::now();
        app.note_display_change(now);
        assert_eq!(app.monitor_scan_delay(now), Some(DISPLAY_CHANGE_SETTLE));
        app.note_display_change(now + Duration::from_millis(100));
        let due = now + Duration::from_millis(100) + DISPLAY_CHANGE_SETTLE;
        assert_eq!(app.monitor_scan_delay(due), Some(Duration::ZERO));
        app.busy = true;
        assert_eq!(app.monitor_scan_delay(due), None);
        app.tx
            .send(WorkerEvent::Detected(Ok(app.monitors.clone())))
            .unwrap();
        app.events(&egui::Context::default());
        assert!(!app.busy);
        assert_eq!(app.display_change_due, Some(due));
        app.save_dialog = true;
        assert_eq!(app.monitor_scan_delay(due), None);
        app.save_dialog = false;
        app.display_off_due = Some(due);
        assert_eq!(app.monitor_scan_delay(due), None);
        app.display_off_due = None;
        assert_eq!(app.monitor_scan_delay(due), Some(Duration::ZERO));
        assert_eq!(app.display_change_due, Some(due));
        app.close_when_done = true;
        app.note_display_change(due);
        assert_eq!(app.display_change_due, Some(due));
        assert_eq!(app.monitor_scan_delay(due), None);
    }

    #[test]
    fn detection_failures_retry_a_bounded_number_of_times() {
        let mut app = application();
        app.dir = PathBuf::from("NUL");
        app.display_notifications = true;
        let ctx = egui::Context::default();
        for failure in 1..=5 {
            app.busy = true;
            app.display_change_due = None;
            app.tx
                .send(WorkerEvent::Detected(Err(
                    "Synthetic detection failure".into()
                )))
                .unwrap();
            app.events(&ctx);
            assert_eq!(app.detection_failures, failure);
            assert_eq!(app.display_change_due.is_some(), failure <= 3);
            assert!(!app.reliable);
        }
        app.note_display_change(Instant::now());
        assert_eq!(app.detection_failures, 0);
        app.display_change_due = None;
        app.tx
            .send(WorkerEvent::Detected(Ok(app.monitors.clone())))
            .unwrap();
        app.events(&ctx);
        assert!(app.reliable);
        assert_eq!(app.detection_failures, 0);
        assert_eq!(app.monitor_scan_delay(Instant::now()), None);
    }

    #[test]
    fn diagram_labels_survive_windows_gdi_renumbering() {
        fn draw(app: &Application) -> Vec<String> {
            fn text(shape: &egui::epaint::Shape, labels: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(shape) => labels.push(shape.galley.text().to_owned()),
                    egui::epaint::Shape::Vec(shapes) => {
                        for shape in shapes {
                            text(shape, labels);
                        }
                    }
                    _ => {}
                }
            }
            let ctx = egui::Context::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(800.0, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        app.topology(ui);
                    });
                },
            );
            let mut labels = Vec::new();
            for shape in &output.shapes {
                text(&shape.shape, &mut labels);
            }
            output.drop_without_applying_deltas();
            labels
        }
        let mut app = application();
        let template = app.monitors[0].clone();
        app.monitors.clear();
        for (index, alias) in ["Left", "Middle", "Right"].into_iter().enumerate() {
            let path = format!(r"\\?\DISPLAY#MODEL#{index}#{{GUID}}");
            app.settings.aliases.insert(path.clone(), alias.into());
            app.monitors.push(Monitor {
                path,
                device: format!(r"\\.\DISPLAY{}", index + 1),
                geometry: Some(Geometry {
                    x: index as i32 * 1920,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    rotation: 1,
                }),
                ..template.clone()
            });
        }
        let before = draw(&app);
        assert!(before.iter().any(|label| label == "Left"));
        for (monitor, number) in app.monitors.iter_mut().zip([12, 11, 13]) {
            monitor.device = format!(r"\\.\DISPLAY{number}");
        }
        assert_eq!(draw(&app), before);
        assert!(
            !before
                .iter()
                .any(|label| ["11", "12", "13"].contains(&label.as_str()))
        );
    }

    #[test]
    fn card_arrows_persist_order_without_changing_geometry() {
        fn draw(
            app: &mut Application,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> Vec<egui::Pos2> {
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.monitors(ui, ctx));
                },
            );
            let positions = output
                .shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == "↓" => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            positions
        }
        let mut app = application();
        let second = Monitor {
            path: r"\\?\DISPLAY#MODEL#ARROWSECOND#{GUID}".into(),
            ..app.monitors[0].clone()
        };
        app.monitors.push(second);
        let [first, second] = [app.monitors[0].path.clone(), app.monitors[1].path.clone()];
        app.dir = std::env::temp_dir().join(format!("monitor-arrow-test-{}", std::process::id()));
        let ctx = egui::Context::default();
        Application::configure_egui(&ctx);
        let original = active_set(&app.monitors);
        let _ = draw(&mut app, &ctx, vec![]);
        let down = draw(&mut app, &ctx, vec![])[0];
        for pressed in [true, false] {
            draw(
                &mut app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(down),
                    egui::Event::PointerButton {
                        pos: down,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert_eq!(app.monitors[0].path, second);
        assert_eq!(app.monitors[1].path, first);
        assert_eq!(store::load(&app.dir).unwrap().0.order, vec![second, first]);
        assert_eq!(active_set(&app.monitors), original);
        assert!(!app.busy);
        std::fs::remove_dir_all(&app.dir).unwrap();
    }

    #[test]
    fn monitor_card_click_cannot_transfer_to_another_display_after_hotplug() {
        fn button_rects(shape: &egui::epaint::Shape, rectangles: &mut Vec<egui::Rect>) {
            match shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text() == "Disable" => {
                    rectangles.push(shape.galley.rect.translate(shape.pos.to_vec2()));
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        button_rects(shape, rectangles);
                    }
                }
                _ => {}
            }
        }
        fn draw(
            app: &mut Application,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> Vec<egui::Rect> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(800.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.monitors(ui, ctx));
                },
            );
            let mut rectangles = Vec::new();
            for shape in &output.shapes {
                button_rects(&shape.shape, &mut rectangles);
            }
            output.drop_without_applying_deltas();
            rectangles
        }
        fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]
        }
        for busy_frame in [false, true] {
            for remove_target in [false, true] {
                let mut app = application();
                app.dir = PathBuf::from("NUL");
                app.settings.preferences.confirm_disabling = true;
                let paths: Vec<_> = ["A", "B", "C"]
                    .into_iter()
                    .map(|name| format!(r"\\?\DISPLAY#MODEL#{name}#{{GUID}}"))
                    .collect();
                app.monitors = paths
                    .iter()
                    .map(|path| Monitor {
                        path: path.clone(),
                        name: "Same model".into(),
                        device: String::new(),
                        active: true,
                        // No native apply is possible even if a guard regresses.
                        geometry: None,
                    })
                    .collect();
                let ctx = egui::Context::default();
                ctx.global_style_mut(|style| style.animation_time = 0.0);
                let mut rectangles = draw(&mut app, &ctx, vec![]);
                if rectangles.is_empty() {
                    rectangles = draw(&mut app, &ctx, vec![]);
                }
                assert_eq!(
                    rectangles.len(),
                    3,
                    "Card action buttons not painted; card height {}",
                    app.monitor_card_height
                );
                let original_position = rectangles[1].center();
                draw(&mut app, &ctx, pointer(original_position, true));
                assert!(app.pending.is_none());
                if busy_frame {
                    app.busy = true;
                    draw(&mut app, &ctx, vec![]);
                    app.busy = false;
                }
                app.monitors
                    .retain(|monitor| monitor.path != paths[if remove_target { 1 } else { 0 }]);
                let rectangles = draw(&mut app, &ctx, pointer(original_position, false));
                if remove_target {
                    assert!(
                        app.pending.is_none(),
                        "A removed monitor's click was transferred"
                    );
                } else if let Some(targets) = &app.pending {
                    assert!(
                        !targets.contains(&paths[1]),
                        "The original display was not targeted"
                    );
                    assert!(
                        targets.contains(&paths[2]),
                        "The click was transferred to another display"
                    );
                }
                assert!(!app.busy, "This test must not start a display worker");
                app.pending = None;
                let target_index = if remove_target { 1 } else { 0 };
                let target_path = &paths[if remove_target { 2 } else { 1 }];
                let position = rectangles[target_index].center();
                draw(&mut app, &ctx, pointer(position, true));
                draw(&mut app, &ctx, pointer(position, false));
                let targets = app
                    .pending
                    .as_ref()
                    .expect("A fresh card click should work");
                assert!(!targets.contains(target_path));
                assert_eq!(targets.len(), 1);
                assert!(!app.busy);
            }
        }
    }

    #[test]
    fn disabled_monitor_popup_keeps_its_physical_target_when_the_list_changes() {
        fn label_rect(shape: &egui::epaint::Shape, text: &str) -> Option<egui::Rect> {
            match shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text() == text => {
                    Some(shape.galley.rect.translate(shape.pos.to_vec2()))
                }
                egui::epaint::Shape::Vec(shapes) => {
                    shapes.iter().find_map(|shape| label_rect(shape, text))
                }
                _ => None,
            }
        }
        fn draw(
            app: &Application,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> (
            Vec<(String, egui::Id, egui::Rect)>,
            Option<String>,
            Option<egui::Rect>,
        ) {
            let mut responses = Vec::new();
            let mut selected = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Disabled:");
                            for monitor in app.monitors.iter().filter(|monitor| !monitor.active) {
                                let response = app.disabled_monitor_button(ui, monitor);
                                responses.push((monitor.path.clone(), response.id, response.rect));
                                if app.diagram_monitor_menu(&response, monitor) {
                                    selected = Some(monitor.path.clone());
                                }
                            }
                        });
                    });
                },
            );
            let action_rect = output
                .shapes
                .iter()
                .find_map(|shape| label_rect(&shape.shape, "Enable display"));
            output.drop_without_applying_deltas();
            (responses, selected, action_rect)
        }
        fn click_events(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]
        }
        for remove_target in [false, true] {
            let mut app = application();
            let mut disabled = app.monitors[0].clone();
            disabled.active = false;
            disabled.geometry = None;
            let paths: Vec<_> = ["A", "B", "C"]
                .into_iter()
                .map(|name| format!(r"\\?\DISPLAY#MODEL#{name}#{{GUID}}"))
                .collect();
            app.monitors = paths
                .iter()
                .map(|path| Monitor {
                    path: path.clone(),
                    ..disabled.clone()
                })
                .collect();
            let ctx = egui::Context::default();
            let (before, _, _) = draw(&app, &ctx, vec![]);
            let (_, target_id, target_rect) = before
                .iter()
                .find(|(path, _, _)| path == &paths[1])
                .unwrap();
            let popup_id = target_id.with("popup");
            for pressed in [true, false] {
                assert!(
                    draw(&app, &ctx, click_events(target_rect.center(), pressed))
                        .1
                        .is_none()
                );
            }
            assert!(egui::Popup::is_id_open(&ctx, popup_id));
            app.monitors.retain(|monitor| {
                monitor.path != paths[0] && (!remove_target || monitor.path != paths[1])
            });
            app.monitors.reverse();
            app.monitors.insert(
                0,
                Monitor {
                    path: r"\\?\DISPLAY#MODEL#D#{GUID}".into(),
                    ..disabled.clone()
                },
            );
            let (after, selected, action) = draw(
                &app,
                &ctx,
                vec![egui::Event::PointerMoved(egui::pos2(500.0, 400.0))],
            );
            assert!(selected.is_none());
            if remove_target {
                assert!(
                    action.is_none(),
                    "A removed monitor's menu was transferred to another display"
                );
                assert!(!egui::Popup::is_id_open(&ctx, popup_id));
                continue;
            }
            assert_eq!(
                after
                    .iter()
                    .find(|(path, _, _)| path == &paths[1])
                    .unwrap()
                    .1,
                *target_id
            );
            assert!(egui::Popup::is_id_open(&ctx, popup_id));
            let action_rect = action.expect("The selected monitor menu should remain open");
            assert!(
                draw(&app, &ctx, click_events(action_rect.center(), true))
                    .1
                    .is_none()
            );
            assert_eq!(
                draw(&app, &ctx, click_events(action_rect.center(), false)).1,
                Some(paths[1].clone())
            );
        }
    }

    #[test]
    fn monitor_actions_open_on_left_and_right_click_for_active_and_disabled_displays() {
        fn draw(
            app: &Application,
            ctx: &egui::Context,
            input: egui::RawInput,
        ) -> (egui::Rect, bool) {
            let mut result = (egui::Rect::NOTHING, false);
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let response = ui.button("Example monitor");
                    let popup = egui::Popup::default_response_id(&response);
                    assert!(!app.diagram_monitor_menu(&response, &app.monitors[0]));
                    result = (response.rect, egui::Popup::is_id_open(ctx, popup));
                });
            });
            output.drop_without_applying_deltas();
            result
        }
        for active in [false, true] {
            for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
                let mut app = application();
                app.monitors[0].active = active;
                let ctx = egui::Context::default();
                let (rect, opened) = draw(&app, &ctx, Default::default());
                assert!(!opened);
                for pressed in [true, false] {
                    let input = egui::RawInput {
                        events: vec![
                            egui::Event::PointerMoved(rect.center()),
                            egui::Event::PointerButton {
                                pos: rect.center(),
                                button,
                                pressed,
                                modifiers: Default::default(),
                            },
                        ],
                        ..Default::default()
                    };
                    let (_, opened) = draw(&app, &ctx, input);
                    if !pressed {
                        assert!(opened, "Monitor menu did not open");
                    }
                }
            }
        }
    }

    #[test]
    fn diagram_actions_keep_one_display_and_allow_reenabling() {
        let mut app = application();
        let active_path = app.monitors[0].path.clone();
        assert!(!app.can_toggle_monitor(&active_path));
        let mut disabled = app.monitors[0].clone();
        disabled.path = r"\\?\DISPLAY#MODEL#B#{GUID}".into();
        disabled.active = false;
        disabled.geometry = None;
        let disabled_path = disabled.path.clone();
        app.monitors.push(disabled);
        assert!(app.can_toggle_monitor(&disabled_path));
        let enabled = desired_for_toggle(&app.monitors, &disabled_path).unwrap();
        assert!(enabled.contains(&active_path));
        assert!(enabled.contains(&disabled_path));
        assert!(!app.can_toggle_monitor(&active_path));
        app.monitors[1].active = true;
        assert!(app.can_toggle_monitor(&active_path));
        let remaining = desired_for_toggle(&app.monitors, &active_path).unwrap();
        assert_eq!(remaining, BTreeSet::from([disabled_path]));
        app.quarantined = true;
        assert!(!app.can_toggle_monitor(&active_path));
        app.quarantined = false;
        app.close_when_done = true;
        assert!(!app.can_toggle_monitor(&active_path));
    }

    #[test]
    fn display_sleep_deadline_wins_over_periodic_scan_and_runs_once() {
        let mut app = application();
        let ctx = egui::Context::default();
        app.last_scan = Instant::now() - Duration::from_secs(30);
        app.turn_off_displays(&ctx);
        let deadline = app.display_off_due.unwrap();
        assert!(app.background_wake_delay().unwrap() > Duration::from_millis(500));
        app.background_logic(&ctx);
        assert!(
            !app.busy,
            "Periodic detection must not interrupt the countdown"
        );
        app.process_display_off(deadline - Duration::from_millis(1), &ctx, || {
            panic!("Sleep ran before its deadline")
        });
        assert_eq!(app.display_off_due, Some(deadline));
        app.display_off_due = Some(Instant::now() - Duration::from_millis(1));
        app.background_logic(&ctx);
        assert!(!app.busy, "A due scan must not consume a due sleep request");
        let mut calls = 0;
        app.process_display_off(Instant::now(), &ctx, || {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 1);
        assert!(app.display_off_due.is_none());
        app.process_display_off(Instant::now(), &ctx, || panic!("Sleep ran twice"));
    }

    #[test]
    fn display_sleep_cancellation_and_failure_are_explicit() {
        let ctx = egui::Context::default();
        for state in 0..3 {
            let mut app = application();
            app.dir = PathBuf::from("NUL");
            app.display_off_due = Some(Instant::now() - Duration::from_millis(1));
            app.busy = state == 0;
            app.save_dialog = state == 1;
            app.close_when_done = state == 2;
            app.process_display_off(Instant::now(), &ctx, || {
                panic!("Sleep must not interrupt another action or shutdown")
            });
            assert!(app.display_off_due.is_none());
            if state < 2 {
                assert!(app.status.contains("cancelled"));
            }
        }
        let mut app = application();
        app.dir = PathBuf::from("NUL");
        app.display_off_due = Some(Instant::now());
        app.process_display_off(Instant::now(), &ctx, || {
            Err("Synthetic power request failure".into())
        });
        assert!(app.error);
        assert_eq!(app.status, "Synthetic power request failure");
    }

    #[test]
    fn tray_display_sleep_uses_the_same_delayed_guarded_action() {
        let mut app = application();
        let before = active_set(&app.monitors);
        let ctx = egui::Context::default();
        app.handle_tray_event(tray::TrayEvent::TurnOffDisplays, &ctx);
        let deadline = app.display_off_due.unwrap();
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(remaining > Duration::from_secs(1));
        assert!(remaining <= Duration::from_secs(2));
        assert_eq!(active_set(&app.monitors), before);
        app.handle_tray_event(tray::TrayEvent::TurnOffDisplays, &ctx);
        assert_eq!(app.display_off_due, Some(deadline));
        for blocked in 0..3 {
            app.display_off_due = None;
            app.busy = blocked == 0;
            app.save_dialog = blocked == 1;
            app.exit = blocked == 2;
            app.handle_tray_event(tray::TrayEvent::TurnOffDisplays, &ctx);
            assert!(app.display_off_due.is_none());
        }
    }

    fn application() -> Application {
        let path = r"\\?\DISPLAY#MODEL#A#{GUID}".to_owned();
        let other = r"\\?\DISPLAY#MODEL#B#{GUID}".to_owned();
        let (tx, rx) = mpsc::channel();
        let mut settings = Settings::default();
        settings.selected = "Work".into();
        settings.profiles = vec![
            Profile {
                name: "Work".into(),
                targets: BTreeSet::from([path.clone()]),
                primary: None,
            },
            Profile {
                name: "Default".into(),
                targets: BTreeSet::from([path.clone(), other]),
                primary: None,
            },
        ];
        Application {
            settings_draft: settings.clone(),
            settings,
            dir: PathBuf::new(),
            monitors: vec![Monitor {
                path,
                name: String::new(),
                device: String::new(),
                active: true,
                geometry: None,
            }],
            reliable: true,
            busy: false,
            quarantined: false,
            rx,
            tx,
            status: String::new(),
            error: false,
            status_expires: None,
            tab: 0,
            last_scan: Instant::now(),
            save_dialog: false,
            save_name: String::new(),
            save_primary: None,
            pending: None,
            pending_name: String::new(),
            pending_primary: None,
            delete_profile: None,
            tray: None,
            exit: false,
            close_when_done: false,
            startup_pending: false,
            storage_ok: true,
            startup_choice: false,
            startup_choice_dirty: false,
            startup_registered: Some(false),
            live_preferences: None,
            display_off_due: None,
            display_change_due: None,
            display_notifications: false,
            detection_failures: 0,
            monitor_card_height: MONITOR_CARD_HEIGHT,
            last_window_size_request: None,
            footer_runner: pixel_runner::Runner::default(),
        }
    }
    #[test]
    fn unavailable_display_choices_are_not_mislabelled() {
        let mut app = application();
        let missing = r"\\?\DISPLAY#MODEL#MISSING#{GUID}".to_owned();
        app.settings.fallback = Some(missing.clone());
        assert_eq!(
            fallback_label(&app.settings, &app.monitors),
            "Unavailable display"
        );
        app.settings.aliases.insert(missing.clone(), "Left".into());
        assert_eq!(
            fallback_label(&app.settings, &app.monitors),
            "Left · unavailable"
        );
        assert_eq!(
            save_primary_label(Some(&missing), &app.settings, &app.monitors),
            "Unavailable display — choose again"
        );
        app.settings.fallback = None;
        assert_eq!(
            fallback_label(&app.settings, &app.monitors),
            "Windows chooses"
        );
        assert_eq!(
            save_primary_label(None, &app.settings, &app.monitors),
            "Keep current main if possible"
        );
    }

    #[test]
    fn quarantine_blocks_apply_but_not_read_only_save_preflight() {
        assert!(preflight_allowed(false, true, true, true, false));
        assert!(!preflight_allowed(false, true, true, true, true));
        assert!(!preflight_allowed(true, true, true, false, false));
        assert!(!preflight_allowed(false, false, true, false, false));
    }

    #[test]
    fn save_preflight_rejects_changed_display_geometry() {
        let mut app = application();
        app.dir = PathBuf::from("NUL");
        app.monitors[0].geometry = Some(Geometry {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            rotation: 1,
        });
        app.save_dialog = true;
        app.save_name = "Work".into();
        app.save_primary = Some(app.monitors[0].path.clone());
        let baseline = active_geometry(&app.monitors).unwrap();
        let mut changed = app.monitors.clone();
        changed[0].geometry.as_mut().unwrap().rotation = 2;
        app.busy = true;
        app.tx
            .send(WorkerEvent::Checked(
                PreflightAction::Save {
                    name: app.save_name.clone(),
                    primary: app.save_primary.clone(),
                    baseline,
                },
                Ok(changed),
            ))
            .unwrap();
        app.events(&egui::Context::default());
        assert!(app.save_dialog);
        assert!(app.status.contains("changed"));
        assert!(app.settings.profiles[0].primary.is_none());
        assert!(!app.busy);
    }

    #[test]
    fn apply_preflight_rejects_unapproved_display() {
        let mut app = application();
        app.dir = PathBuf::from("NUL");
        app.monitors[0].geometry = Some(Geometry {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            rotation: 1,
        });
        let baseline = active_geometry(&app.monitors).unwrap();
        let targets = active_set(&app.monitors);
        app.pending = Some(targets.clone());
        app.pending_name = "Work".into();
        let mut changed = app.monitors.clone();
        let mut extra = changed[0].clone();
        extra.path = r"\\?\DISPLAY#MODEL#B#{GUID}".into();
        extra.geometry.as_mut().unwrap().x = 1920;
        changed.push(extra);
        app.busy = true;
        app.tx
            .send(WorkerEvent::Checked(
                PreflightAction::Apply {
                    targets,
                    name: "Work".into(),
                    primary: None,
                    baseline,
                },
                Ok(changed),
            ))
            .unwrap();
        app.events(&egui::Context::default());
        assert!(app.pending.is_none());
        assert!(!app.busy);
        assert!(app.status.contains("changed"));
        assert_eq!(app.monitors.len(), 2);
    }

    #[test]
    fn slow_scan_schedules_next_scan_from_completion() {
        let mut app = application();
        app.busy = true;
        app.last_scan = Instant::now() - Duration::from_secs(30);
        app.tx
            .send(WorkerEvent::Detected(Ok(app.monitors.clone())))
            .unwrap();
        let ctx = egui::Context::default();
        let _ = ctx.run_logic(&hidden_input(), |ctx| app.background_logic(ctx));
        assert!(!app.busy);
        assert!(app.last_scan.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn confirmation_captures_profile_primary_with_target_set() {
        let mut app = application();
        app.settings.preferences.confirm_disabling = true;
        let selected = app.monitors[0].path.clone();
        let other = r"\\?\DISPLAY#MODEL#B#{GUID}".to_owned();
        app.monitors.push(Monitor {
            path: other,
            name: String::new(),
            device: String::new(),
            active: true,
            geometry: None,
        });
        let targets = BTreeSet::from([selected.clone()]);
        app.request(
            targets.clone(),
            "Work".into(),
            Some(selected.clone()),
            &egui::Context::default(),
        );
        assert_eq!(app.pending, Some(targets));
        assert_eq!(app.pending_primary, Some(selected));
        assert!(!app.busy);
    }

    #[test]
    fn primary_only_mismatch_enables_apply() {
        let mut app = application();
        let primary = app.monitors[0].path.clone();
        let other = r"\\?\DISPLAY#MODEL#B#{GUID}".to_owned();
        app.monitors[0].geometry = Some(Geometry {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            rotation: 1,
        });
        app.monitors.push(Monitor {
            path: other.clone(),
            name: String::new(),
            device: String::new(),
            active: true,
            geometry: Some(Geometry {
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
                rotation: 1,
            }),
        });
        app.settings.profiles[0].targets.insert(other.clone());
        app.settings.profiles[0].primary = Some(other);
        assert!(app.can_apply());
        app.settings.profiles[0].primary = Some(primary);
        assert!(!app.can_apply());
        app.settings.profiles[0].primary = None;
        assert!(!app.can_apply());
    }

    #[test]
    fn apply_availability_tracks_membership_busy_state_and_detection_failures() {
        let mut app = application();
        assert!(!app.can_apply());
        app.settings.selected = "Default".into();
        assert!(app.can_apply());
        app.busy = true;
        assert!(!app.can_apply());
        app.busy = false;
        assert!(app.can_apply());
        app.reliable = false;
        assert!(!app.can_apply());
        app.reliable = true;
        assert!(app.can_apply());
        app.quarantined = true;
        assert!(!app.can_apply());
    }
    #[test]
    fn close_to_tray_does_not_exit_during_a_background_scan() {
        assert_eq!(close_action(true, true), CloseAction::Hide);
        assert_eq!(close_action(true, false), CloseAction::Hide);
        assert_eq!(close_action(false, true), CloseAction::Wait);
        assert_eq!(close_action(false, false), CloseAction::Exit);
    }

    fn hidden_input() -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .occluded = Some(true);
        input
    }

    #[test]
    fn hidden_logic_drains_worker_results_without_building_a_ui_pass() {
        let mut app = application();
        app.busy = true;
        app.reliable = false;
        app.tx
            .send(WorkerEvent::Detected(Ok(app.monitors.clone())))
            .unwrap();
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let before = ctx.cumulative_pass_nr();
        let _ = ctx.run_logic(&hidden_input(), |ctx| {
            eframe::App::logic(&mut app, ctx, &mut frame);
        });
        assert!(!app.busy);
        assert!(app.reliable);
        assert_eq!(ctx.cumulative_pass_nr(), before);
        assert_eq!(ctx.input(|input| input.viewport().visible()), Some(false));
    }

    #[test]
    fn native_close_precedes_followup_work_in_the_completion_frame() {
        for completed_apply in [false, true] {
            let mut app = application();
            app.dir = PathBuf::from("NUL");
            app.settings.preferences.minimise_to_tray = false;
            app.busy = completed_apply;
            app.last_scan = Instant::now() - Duration::from_secs(30);
            if completed_apply {
                app.tx
                    .send(WorkerEvent::Applied(display::ApplyOutcome {
                        message: "Synthetic transaction result".into(),
                        quarantined: false,
                        success: true,
                    }))
                    .unwrap();
            }
            let mut input = hidden_input();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
            let ctx = egui::Context::default();
            let mut frame = eframe::Frame::_new_kittest();
            let _ = ctx.run_logic(&input, |ctx| {
                eframe::App::logic(&mut app, ctx, &mut frame);
            });
            assert!(app.exit);
            assert!(!app.busy);
            assert!(!app.can_apply());
        }
    }

    #[test]
    fn exit_after_apply_waits_for_result_without_starting_a_scan() {
        for (success, quarantined) in [(true, false), (false, false), (false, true)] {
            let mut app = application();
            app.dir = PathBuf::from("NUL");
            app.busy = true;
            app.last_scan = Instant::now() - Duration::from_secs(30);
            let ctx = egui::Context::default();
            app.handle_tray_event(tray::TrayEvent::Exit, &ctx);
            assert!(app.close_when_done);
            assert!(!app.exit);
            assert!(app.busy);
            app.tx
                .send(WorkerEvent::Applied(display::ApplyOutcome {
                    message: "Synthetic transaction result".into(),
                    quarantined,
                    success,
                }))
                .unwrap();
            app.events(&ctx);
            assert!(app.exit);
            assert!(!app.busy);
            assert_eq!(app.quarantined, quarantined);
            assert_eq!(app.error, !success);
            assert_eq!(app.background_wake_delay(), None);
        }
    }

    #[test]
    fn queued_commands_are_ignored_after_shutdown_begins() {
        for waiting in [false, true] {
            let mut app = application();
            app.dir = PathBuf::from("NUL");
            app.settings.selected = "Default".into();
            assert!(app.can_apply());
            if waiting {
                app.close_when_done = true;
            } else {
                app.handle_tray_event(tray::TrayEvent::Exit, &egui::Context::default());
            }
            assert!(app.shutting_down());
            assert!(!app.can_apply());
            let dark = app.settings.preferences.dark;
            let status = app.status.clone();
            let ctx = egui::Context::default();
            for event in [
                tray::TrayEvent::Apply,
                tray::TrayEvent::Refresh,
                tray::TrayEvent::SaveProfile,
                tray::TrayEvent::SelectProfile("Work".into()),
                tray::TrayEvent::Settings,
                tray::TrayEvent::Diagnostics,
                tray::TrayEvent::Toggle(tray_menu::Preference::Dark),
            ] {
                app.handle_tray_event(event, &ctx);
            }
            // Incomplete synthetic geometry guarantees this test cannot reach
            // a native apply, even if a future change drops the request guard.
            let profile = app.settings.profile().unwrap().clone();
            app.request(profile.targets, profile.name, profile.primary, &ctx);
            assert!(!app.busy);
            assert!(!app.save_dialog);
            assert!(app.pending.is_none());
            assert_eq!(app.settings.selected, "Default");
            assert_eq!(app.settings.preferences.dark, dark);
            assert_eq!(app.tab, 0);
            assert_eq!(app.status, status);
        }
    }

    #[test]
    fn hidden_exit_waits_for_the_worker_and_does_not_start_another_scan() {
        let mut app = application();
        app.busy = true;
        app.close_when_done = true;
        app.last_scan = Instant::now() - Duration::from_secs(30);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run_logic(&hidden_input(), |ctx| {
            eframe::App::logic(&mut app, ctx, &mut frame);
        });
        assert!(!app.exit);
        app.tx
            .send(WorkerEvent::Detected(Ok(app.monitors.clone())))
            .unwrap();
        let output = ctx.run_logic(&hidden_input(), |ctx| {
            eframe::App::logic(&mut app, ctx, &mut frame);
        });
        assert!(app.exit);
        assert!(!app.busy);
        assert_eq!(app.background_wake_delay(), None);
        assert!(
            output.viewport_commands[&egui::ViewportId::ROOT]
                .iter()
                .any(|command| { matches!(command, egui::ViewportCommand::Close) })
        );
    }

    #[test]
    fn status_expiry_does_not_clear_newer_messages() {
        let mut app = application();
        let ctx = egui::Context::default();
        app.status = "Old message".into();
        app.status_expires = Some(Instant::now() - Duration::from_millis(1));
        app.background_logic(&ctx);
        assert!(app.status.is_empty());
        assert!(app.status_expires.is_none());
        app.status = "New error".into();
        app.error = true;
        app.status_expires = Some(Instant::now() + Duration::from_secs(15));
        app.background_logic(&ctx);
        assert_eq!(app.status, "New error");
        assert!(app.error);
    }

    #[test]
    fn display_countdown_schedules_an_intermediate_wake() {
        let mut app = application();
        app.busy = true;
        app.display_off_due = Some(Instant::now() + Duration::from_secs(2));
        let delay = app.background_wake_delay().unwrap();
        assert!(delay <= Duration::from_secs(1));
        assert!(delay > Duration::from_millis(500));
        app.display_off_due = Some(Instant::now() + Duration::from_millis(300));
        let delay = app.background_wake_delay().unwrap();
        assert!(delay <= Duration::from_millis(300));
        assert!(delay >= MIN_BACKGROUND_WAKE);
    }

    #[test]
    fn idle_background_wakes_follow_deadlines_not_continuous_repainting() {
        let mut app = application();
        let delay = app.background_wake_delay().unwrap();
        assert!(delay > Duration::from_secs(2));
        assert!(delay <= MONITOR_SCAN_INTERVAL);
        app.busy = true;
        assert_eq!(app.background_wake_delay(), None);
        app.busy = false;
        app.save_dialog = true;
        assert_eq!(app.background_wake_delay(), None);
        app.save_dialog = false;
        app.last_scan = Instant::now() - MONITOR_SCAN_INTERVAL;
        assert_eq!(app.background_wake_delay(), Some(MIN_BACKGROUND_WAKE));
    }
    #[test]
    fn missing_tray_keeps_the_window_from_being_hidden() {
        let app = application();
        assert!(app.settings.preferences.minimise_to_tray);
        assert!(!app.tray_available());
        assert_eq!(
            close_action(
                app.settings.preferences.minimise_to_tray && app.tray_available(),
                false,
            ),
            CloseAction::Exit,
        );
    }
    #[test]
    fn monitor_reordering_supports_both_directions_and_the_last_slot() {
        let original: Vec<_> = ["A", "B", "C"]
            .into_iter()
            .map(|path| Monitor {
                path: path.into(),
                name: path.into(),
                device: String::new(),
                active: true,
                geometry: None,
            })
            .collect();
        for (from, to, expected) in [
            ("A", "B", ["B", "A", "C"]),
            ("B", "C", ["A", "C", "B"]),
            ("A", "C", ["B", "C", "A"]),
            ("C", "A", ["C", "A", "B"]),
        ] {
            let mut monitors = original.clone();
            assert!(move_monitor(&mut monitors, from, to));
            assert_eq!(
                monitors
                    .iter()
                    .map(|monitor| monitor.path.as_str())
                    .collect::<Vec<_>>(),
                expected,
            );
        }
        let mut monitors = original;
        assert!(!move_monitor(&mut monitors, "A", "missing"));
        assert!(!move_monitor(&mut monitors, "A", "A"));
        assert_eq!(monitors.len(), 3);
    }
    #[test]
    fn tray_actions_cannot_replace_a_pending_modal_operation() {
        let mut app = application();
        let ctx = egui::Context::default();
        for modal in 0..3 {
            app.save_dialog = modal == 0;
            app.pending = (modal == 1).then(BTreeSet::new);
            app.delete_profile = (modal == 2).then(|| "Work".into());
            for event in [
                tray::TrayEvent::SelectProfile("Default".into()),
                tray::TrayEvent::Apply,
                tray::TrayEvent::SaveProfile,
                tray::TrayEvent::Refresh,
            ] {
                app.handle_tray_event(event, &ctx);
            }
            assert_eq!(app.settings.selected, "Work");
            assert!(!app.busy);
            assert_eq!(app.save_dialog, modal == 0);
            assert_eq!(app.pending.is_some(), modal == 1);
            assert_eq!(
                app.delete_profile.as_deref(),
                (modal == 2).then_some("Work")
            );
        }
    }
    #[test]
    fn profile_deletion_uses_the_captured_name_not_the_current_selection() {
        let mut app = application();
        app.dir = std::env::temp_dir().join(format!(
            "monitor-delete-identity-test-{}",
            std::process::id()
        ));
        app.delete_profile = Some("Work".into());
        app.settings.selected = "Default".into();
        let captured_name = app.delete_profile.clone().unwrap();
        assert!(app.delete_saved_profile(&captured_name));
        assert_eq!(app.settings.selected, "Default");
        assert_eq!(app.settings.profiles.len(), 1);
        assert_eq!(app.settings.profiles[0].name, "Default");
        let (saved, _) = store::load(&app.dir).unwrap();
        assert_eq!(saved.profiles[0].name, "Default");
        std::fs::remove_dir_all(&app.dir).unwrap();
    }
    #[test]
    fn monitor_alias_focus_stays_with_the_physical_identity_after_hotplug() {
        let ctx = egui::Context::default();
        let mut aliases = std::collections::BTreeMap::from([
            ("A", "Left".to_owned()),
            ("B", "Middle".to_owned()),
            ("C", "Right".to_owned()),
        ]);
        let render = |rows: &[&'static str],
                      aliases: &mut std::collections::BTreeMap<&'static str, String>,
                      input| {
            let mut ids = std::collections::BTreeMap::new();
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::Grid::new("monitor-name-fields").show(ui, |ui| {
                        for path in rows {
                            ui.label(*path);
                            let response = monitor_alias_editor(
                                ui,
                                path,
                                aliases.get_mut(path).unwrap(),
                                300.0,
                            );
                            ids.insert(*path, response.id);
                            ui.end_row();
                        }
                    });
                });
            });
            output.drop_without_applying_deltas();
            ids
        };
        let initial = render(&["A", "B", "C"], &mut aliases, Default::default());
        ctx.memory_mut(|memory| memory.request_focus(initial["B"]));
        let removed = render(&["B", "C"], &mut aliases, Default::default());
        assert_eq!(initial["B"], removed["B"]);
        assert_eq!(initial["C"], removed["C"]);
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Text("!".into()));
        render(&["B", "C"], &mut aliases, input);
        assert!(aliases["B"].contains('!'));
        assert_eq!(aliases["C"], "Right");
        let reordered = render(&["C", "B"], &mut aliases, Default::default());
        assert_eq!(initial["B"], reordered["B"]);
        assert_eq!(initial["C"], reordered["C"]);
    }
    #[test]
    fn failed_saves_do_not_change_the_selected_or_stored_profiles() {
        let mut app = application();
        // A regular file cannot be used as the settings directory.
        app.dir = std::env::current_exe().unwrap();
        let previous = serde_json::to_string(&app.settings).unwrap();
        let mut next = app.settings.clone();
        next.profiles.clear();
        next.selected = "Default".into();
        assert!(!app.save_settings(next));
        assert_eq!(serde_json::to_string(&app.settings).unwrap(), previous);
        assert!(app.error);
    }
    #[test]
    fn saving_a_profile_selection_does_not_save_unconfirmed_settings() {
        let mut app = application();
        app.settings_draft.preferences.confirm_disabling = false;
        app.settings_draft.preferences.apply_on_start = true;
        app.dir =
            std::env::temp_dir().join(format!("monitor-selection-test-{}", std::process::id()));
        let mut next = app.settings.clone();
        next.selected = "Default".into();
        assert!(app.save_settings(next));
        let (saved, _) = store::load(&app.dir).unwrap();
        assert!(saved.preferences.confirm_disabling);
        assert!(!saved.preferences.apply_on_start);
        std::fs::remove_dir_all(&app.dir).unwrap();
    }
    #[test]
    fn tray_preferences_persist_only_the_requested_setting() {
        let mut app = application();
        app.dir = std::env::temp_dir().join(format!(
            "monitor-tray-preference-test-{}",
            std::process::id()
        ));
        app.settings_draft.preferences.apply_on_start = true;
        app.settings_draft
            .aliases
            .insert("unsaved".into(), "Unsaved alias".into());
        app.toggle_preference(tray_menu::Preference::Dark);
        let (saved, _) = store::load(&app.dir).unwrap();
        assert!(!saved.preferences.dark);
        assert!(!saved.preferences.apply_on_start);
        assert!(saved.aliases.is_empty());
        assert!(!app.settings_draft.preferences.dark);
        assert!(app.settings_draft.preferences.apply_on_start);
        assert!(app.settings_draft.aliases.contains_key("unsaved"));
        std::fs::remove_dir_all(&app.dir).unwrap();
    }
    #[test]
    fn tray_theme_and_window_settings_apply_immediately_during_a_scan() {
        let mut app = application();
        app.dir =
            std::env::temp_dir().join(format!("monitor-live-theme-test-{}", std::process::id()));
        app.tab = 2;
        app.busy = true;
        app.settings_draft
            .aliases
            .insert("pending".into(), "Unsaved".into());
        let ctx = egui::Context::default();
        let output = ctx.run_ui(Default::default(), |_ui| {
            for preference in [
                tray_menu::Preference::Dark,
                tray_menu::Preference::AlwaysOnTop,
                tray_menu::Preference::ConfirmDisabling,
            ] {
                app.handle_tray_event(tray::TrayEvent::Toggle(preference), &ctx);
            }
        });
        assert!(!app.settings.preferences.dark);
        assert!(!app.settings_draft.preferences.dark);
        assert!(!ctx.global_style().visuals.dark_mode);
        assert!(app.settings.preferences.always_on_top);
        assert!(app.settings_draft.preferences.always_on_top);
        assert!(!app.settings.preferences.confirm_disabling);
        assert!(!app.settings_draft.preferences.confirm_disabling);
        assert_eq!(app.live_preferences, Some((false, true)));
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::SetTheme(egui::SystemTheme::Light)
        )));
        assert!(commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop)
        )));
        output.drop_without_applying_deltas();
        let (saved, _) = store::load(&app.dir).unwrap();
        assert!(!saved.preferences.dark);
        assert!(saved.preferences.always_on_top);
        assert!(saved.aliases.is_empty());
        assert!(app.settings_draft.aliases.contains_key("pending"));
        assert!(app.busy);
        std::fs::remove_dir_all(&app.dir).unwrap();
    }
    #[test]
    fn footer_hippo_follows_action_state_and_remains_present_without_status_on_every_tab() {
        use pixel_runner::Mood;
        let mut app = application();
        assert_eq!(app.footer_mood(), Mood::Content);
        app.save_dialog = true;
        assert_eq!(app.footer_mood(), Mood::Curious);
        app.busy = true;
        assert_eq!(app.footer_mood(), Mood::Thinking);
        app.error = true;
        app.status = "Synthetic error".into();
        assert_eq!(app.footer_mood(), Mood::Worried);
        app.display_off_due = Some(Instant::now() + Duration::from_secs(2));
        assert_eq!(app.footer_mood(), Mood::Surprised);
        app.display_off_due = None;
        app.error = false;
        app.status.clear();
        app.busy = false;
        app.save_dialog = false;
        for dark in [true, false] {
            for tab in 0..4 {
                app.tab = tab;
                let ctx = egui::Context::default();
                Application::set_theme(&ctx, dark);
                let output = ctx.run_ui(Default::default(), |ui| app.status_bar(ui));
                let body_pixels = output.shapes.iter().filter(|shape| {
                    matches!(&shape.shape, egui::epaint::Shape::Rect(rect) if rect.fill == pixel_runner::HIPPO_BODY)
                }).count();
                assert!(
                    body_pixels >= 8,
                    "Hippo missing from tab {tab}, dark={dark}"
                );
                output.drop_without_applying_deltas();
            }
        }
    }
    #[test]
    fn status_bar_and_renderer_background_follow_light_mode() {
        let mut app = application();
        app.settings.preferences.dark = false;
        app.status = "Settings saved.".into();
        let ctx = egui::Context::default();
        Application::set_theme(&ctx, false);
        let output = ctx.run_ui(Default::default(), |ui| app.status_bar(ui));
        let expected = theme::Palette::new(false).background;
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::epaint::Shape::Rect(rect) if rect.fill == expected && rect.fill.a() == 255)));
        assert_eq!(
            eframe::App::clear_color(&app, &ctx.global_style().visuals),
            expected.to_normalized_gamma_f32()
        );
        output.drop_without_applying_deltas();
    }
    #[test]
    fn monitor_information_has_independent_stable_ids_after_reordering() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut monitors: Vec<_> = (0..32)
            .map(|i| Monitor {
                path: format!(r"\\?\DISPLAY#MODEL#{i}#{{GUID}}"),
                name: "Same model name".into(),
                device: String::new(),
                active: true,
                geometry: None,
            })
            .collect();
        let render = |monitors: &[Monitor]| {
            let mut headers = Vec::new();
            let output = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    for monitor in monitors {
                        let response = monitor_information(ui, monitor);
                        headers.push((
                            response.header_response.id,
                            response.body_response.is_some(),
                        ));
                    }
                });
            });
            output.drop_without_applying_deltas();
            headers
        };
        let initial = render(&monitors);
        assert_eq!(
            initial
                .iter()
                .map(|(id, _)| *id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            32
        );
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            &ctx,
            initial[0].0,
            false,
        );
        state.set_open(true);
        state.store(&ctx);
        let expanded = render(&monitors);
        assert!(expanded[0].1);
        assert!(expanded[1..].iter().all(|(_, open)| !open));
        monitors.reverse();
        let reordered = render(&monitors);
        assert_eq!(reordered.last().unwrap().0, initial[0].0);
        assert!(reordered.last().unwrap().1);
        assert!(reordered[..31].iter().all(|(_, open)| !open));
    }

    include!("startup_settings_tests.rs");
}
