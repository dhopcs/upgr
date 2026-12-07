//! The setup guide shown on first launch: the few choices worth making before
//! anything runs. It edits the settings draft, so the theme previews live and
//! nothing is written until the last step.

use egui::color_picker::{self, Alpha};
use egui::{
    Align, Align2, Button, Color32, CornerRadius, CursorIcon, Direction, FontId, Frame, Id, Key,
    Label, Layout, Margin, Modal, Popup, PopupCloseBehavior, Rect, Response, RichText, Role,
    ScrollArea, Sense, Shadow, Stroke, StrokeKind, Ui, WidgetInfo, vec2,
};

use crate::config::{Color, ManagerSettings, Palette, Preset, TextSize};
use crate::exec::{Escalation, which};
use crate::gui::app::{Action, App};
use crate::gui::icons;
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human::plural;
use crate::manager::OpKind;

/// Horizontal padding inside the guide.
const PAD: i8 = 32;
/// The footer's buttons.
const BUTTON_HEIGHT: f32 = 38.0;
/// Width of the "Use" and "Update everything" columns on the sources page.
const USE_WIDTH: f32 = 64.0;
const UPGRADE_WIDTH: f32 = 136.0;

/// Accent colors offered on the welcome page, after the theme's own.
const ACCENTS: [(&str, u32); 8] = [
    ("Blue", 0x3b82f6),
    ("Indigo", 0x6366f1),
    ("Violet", 0x8b5cf6),
    ("Pink", 0xec4899),
    ("Red", 0xef4444),
    ("Orange", 0xf97316),
    ("Green", 0x22c55e),
    ("Teal", 0x14b8a6),
];

/// The pages of the setup guide, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum SetupStep {
    Welcome,
    Sources,
    Access,
    Updates,
    Ready,
}

impl SetupStep {
    const ALL: [Self; 5] = [
        Self::Welcome,
        Self::Sources,
        Self::Access,
        Self::Updates,
        Self::Ready,
    ];

    fn index(self) -> usize {
        self as usize
    }

    fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    fn previous(self) -> Option<Self> {
        self.index().checked_sub(1).map(|index| Self::ALL[index])
    }

    fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome to upgr",
            Self::Sources => "Your package sources",
            Self::Access => "Administrator access",
            Self::Updates => "Checking for updates",
            Self::Ready => "You're all set",
        }
    }
}

impl App {
    /// Opens the setup guide at its first page.
    pub(in crate::gui) fn start_setup(&mut self) {
        self.setup = Some(SetupStep::Welcome);
    }

    /// Draws the setup guide while it is open. Escape and clicks outside are
    /// ignored: it ends only through its own buttons, so it is never lost by accident.
    pub(in crate::gui) fn setup_modal(&mut self, ctx: &egui::Context) {
        let Some(step) = self.setup else { return };
        let screen = ctx.content_rect();
        let width = (screen.width() - 64.0).clamp(400.0, 720.0);
        // Every page gets the same height, so the buttons stay put while clicking through.
        let body_height = (screen.height() - 290.0).clamp(150.0, 400.0);
        let palette = self.palette;
        let radius = CornerRadius::same(14);
        let frame = Frame::new()
            .fill(rgb(palette.surface))
            .stroke(Stroke::new(1.0, rgb(palette.border)))
            .corner_radius(radius)
            .shadow(Shadow {
                offset: [0, 16],
                blur: 48,
                spread: 0,
                color: Color32::from_black_alpha(if palette.is_dark() { 120 } else { 50 }),
            });
        let backdrop = Color32::from_black_alpha(if palette.is_dark() { 170 } else { 110 });
        Modal::new(Id::unique("setup"))
            .frame(frame)
            .backdrop_color(backdrop)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                self.setup_header(ui, step);
                ScrollArea::vertical()
                    .id_salt(("setup_body", step.index()))
                    .max_height(body_height)
                    .min_scrolled_height(body_height)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        Frame::new()
                            .inner_margin(Margin {
                                left: PAD,
                                right: PAD,
                                top: 6,
                                bottom: 20,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 8.0;
                                match step {
                                    SetupStep::Welcome => self.setup_welcome(ui),
                                    SetupStep::Sources => self.setup_sources(ui),
                                    SetupStep::Access => self.setup_access(ui),
                                    SetupStep::Updates => self.setup_updates(ui),
                                    SetupStep::Ready => self.setup_ready(ui),
                                }
                            });
                    });
                self.setup_footer(ui, step, radius);
            });
    }

    fn setup_header(&self, ui: &mut Ui, step: SetupStep) {
        let palette = self.palette;
        Frame::new()
            .inner_margin(Margin {
                left: PAD,
                right: PAD,
                top: 28,
                bottom: 18,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                progress(ui, &palette, step);
                ui.add_space(22.0);
                ui.label(
                    RichText::new(format!(
                        "STEP {} OF {}",
                        step.index() + 1,
                        SetupStep::ALL.len()
                    ))
                    .size(11.5)
                    .medium()
                    .color(rgb(palette.accent)),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(step.title()).size(25.0).semibold());
                ui.add_space(8.0);
                let lead = self.setup_lead(step);
                let font = FontId::proportional(14.5);
                let line = ui
                    .painter()
                    .layout_no_wrap("Ag".into(), font.clone(), Color32::WHITE)
                    .size()
                    .y;
                let shown = ui.add(
                    Label::new(RichText::new(lead).font(font).color(rgb(palette.muted))).wrap(),
                );
                ui.add_space((line * 2.0 - shown.rect.height()).max(0.0));
            });
    }

    /// The sentence under each page's title.
    fn setup_lead(&self, step: SetupStep) -> String {
        match step {
            SetupStep::Welcome => "One place to keep everything on this computer up to date. A \
                                   few quick choices and you're ready; each one can be changed \
                                   later in Settings."
                .into(),
            SetupStep::Sources => {
                let found = self
                    .engine
                    .managers()
                    .iter()
                    .filter(|m| m.is_available())
                    .count();
                if found == 0 {
                    "upgr didn't find a package manager it knows on this computer.".into()
                } else {
                    format!(
                        "upgr found {} on this computer. Choose which ones it manages, and \
                         which ones “Update everything” upgrades.",
                        plural(found, "package source")
                    )
                }
            }
            SetupStep::Access => "Changing system packages needs administrator rights. upgr \
                                  always shows the exact commands and waits for your OK; this \
                                  decides how it then asks for your password."
                .into(),
            SetupStep::Updates => {
                "How eagerly upgr looks for new versions, and how it behaves in a terminal.".into()
            }
            SetupStep::Ready => {
                "Here's how upgr is set up. Change anything now, or later in Settings.".into()
            }
        }
    }

    fn setup_footer(&mut self, ui: &mut Ui, step: SetupStep, radius: CornerRadius) {
        let palette = self.palette;
        let fill = palette.surface.mix(palette.background, 0.55);
        let advance =
            ui.input(|i| i.key_pressed(Key::Enter)) && !ui.ctx().egui_wants_keyboard_input();
        Frame::new()
            .fill(rgb(fill))
            .corner_radius(CornerRadius {
                nw: 0,
                ne: 0,
                sw: radius.sw,
                se: radius.se,
            })
            .inner_margin(Margin::symmetric(PAD, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let top = ui.max_rect().top() - 16.0;
                let line = ui.max_rect().x_range().expand(f32::from(PAD));
                ui.painter()
                    .hline(line, top, Stroke::new(1.0, rgb(palette.border)));
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);

                if let Some(err) = self.settings_page.error.clone() {
                    widgets::tinted(ui, palette.danger, |ui| {
                        ui.label(
                            RichText::new(format!("{} Could not save: {err}", icons::FAILED))
                                .color(rgb(palette.danger)),
                        );
                        if ui.link("Continue without saving").clicked() {
                            self.setup = None;
                        }
                    });
                }

                // As tall as the buttons, so "Skip setup" centers on them.
                let row = vec2(ui.available_width(), BUTTON_HEIGHT);
                ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                    if step == SetupStep::Ready {
                        ui.label(muted(format!("Saved to {}", self.config_path.display())).small());
                    } else if ui
                        .add(
                            Button::new(RichText::new("Skip setup").color(rgb(palette.muted)))
                                .frame(false),
                        )
                        .on_hover_text(
                            "Keep the defaults. Everything can be changed later in Settings.",
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.draft = self.config.clone();
                        self.actions.push(Action::FinishSetup);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (label, next) = match step.next() {
                            Some(next) => ("Continue", Some(next)),
                            None => ("Start using upgr", None),
                        };
                        let primary = Button::new(
                            RichText::new(label)
                                .medium()
                                .color(rgb(palette.accent.contrast_text())),
                        )
                        .fill(rgb(palette.accent))
                        .min_size(vec2(112.0, BUTTON_HEIGHT));
                        if ui.add(primary).clicked() || advance {
                            match next {
                                Some(next) => self.setup = Some(next),
                                None => self.actions.push(Action::FinishSetup),
                            }
                        }
                        if let Some(previous) = step.previous()
                            && ui
                                .add(Button::new("Back").min_size(vec2(84.0, BUTTON_HEIGHT)))
                                .clicked()
                        {
                            self.setup = Some(previous);
                        }
                    });
                });
            });
    }

    fn setup_welcome(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let theme = &mut self.draft.ui;

        widgets::section(ui, "Theme");
        let gap = 10.0;
        let count = Preset::ALL.len() as f32;
        let tile = ((ui.available_width() - gap * (count - 1.0)) / count - 0.5)
            .floor()
            .clamp(96.0, 150.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for preset in Preset::ALL {
                if theme_tile(ui, preset, theme.preset == preset, tile).clicked() {
                    theme.preset = preset;
                }
            }
        });

        ui.add_space(10.0);
        widgets::section(ui, "Accent color");
        let base = theme.preset.palette().accent;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if accent_dot(
                ui,
                &palette,
                base,
                theme.colors.accent.is_none(),
                "Theme default",
            )
            .clicked()
            {
                theme.colors.accent = None;
            }
            ui.add_space(6.0);
            for (name, hex) in ACCENTS {
                let color = Color::hex(hex);
                if accent_dot(
                    ui,
                    &palette,
                    color,
                    theme.colors.accent == Some(color),
                    name,
                )
                .clicked()
                {
                    theme.colors.accent = Some(color);
                }
            }
            ui.add_space(6.0);
            let custom = theme
                .colors
                .accent
                .filter(|c| !ACCENTS.iter().any(|(_, hex)| Color::hex(*hex) == *c));
            let dot = custom_dot(ui, &palette, custom);
            Popup::from_toggle_button_response(&dot)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    let mut value = rgb(custom.unwrap_or(base));
                    if color_picker::color_picker_color32(ui, &mut value, Alpha::Opaque) {
                        theme.colors.accent = Some(Color([value.r(), value.g(), value.b()]));
                    }
                });
        });

        ui.add_space(10.0);
        widgets::section(ui, "Text size");
        segmented(
            ui,
            &palette,
            &mut theme.text_size,
            &TextSize::ALL,
            TextSize::label,
        );
    }

    fn setup_sources(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let managers = self.engine.managers().to_vec();
        let (found, missing): (Vec<_>, Vec<_>) =
            managers.into_iter().partition(|m| m.is_available());
        if found.is_empty() {
            widgets::empty_state(
                ui,
                icons::PACKAGE,
                "No package sources yet",
                "Install one and it appears on its own, or teach upgr your own tool under \
                 Settings → Custom sources.",
            );
            return;
        }

        let list = Frame::new()
            .fill(rgb(palette.background))
            .stroke(Stroke::new(1.0, rgb(palette.border)))
            .corner_radius(CornerRadius::same(10));
        list.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            source_row(ui, |ui| {
                ui.label(column_label(&palette, "SOURCE"));
            });
            column_headers(ui, &palette);
            for manager in &found {
                widgets::divider(ui, &palette);
                let meta = manager.meta();
                let mut settings = self.draft.settings(&meta.id);
                let before = settings;
                let enabled = settings.enabled;
                let row_height = source_row(ui, |ui| {
                    ui.horizontal(|ui| {
                        let name = RichText::new(&meta.name).size(14.5).semibold();
                        ui.label(if enabled { name } else { name.weak() });
                        widgets::badge(ui, meta.category.label(), rgb(palette.muted));
                    });
                    ui.add_space(3.0);
                    ui.add(Label::new(muted(&meta.description).small()).wrap());
                });
                {
                    toggle_cell(ui, USE_WIDTH, row_height, |ui| {
                        widgets::toggle(ui, &mut settings.enabled)
                            .on_hover_text(format!("Let upgr manage {}", meta.name));
                    });
                    toggle_cell(ui, UPGRADE_WIDTH, row_height, |ui| {
                        if manager.supports(OpKind::Upgrade) {
                            ui.add_enabled_ui(settings.enabled, |ui| {
                                widgets::toggle(ui, &mut settings.upgrade).on_hover_text(format!(
                                    "Upgrade {} with “Update everything”",
                                    meta.name
                                ));
                            });
                        } else {
                            ui.label(muted("—"))
                                .on_hover_text(format!("{} can't upgrade in bulk", meta.name));
                        }
                    });
                }
                if settings != before {
                    if settings == ManagerSettings::default() {
                        self.draft.managers.remove(&meta.id);
                    } else {
                        *self.draft.settings_mut(&meta.id) = settings;
                    }
                }
            }
        });

        if !missing.is_empty() {
            ui.add_space(6.0);
            let names: Vec<&str> = missing.iter().map(|m| m.meta().name.as_str()).collect();
            ui.add(
                Label::new(
                    muted(format!(
                        "Also supported, but not installed here: {}. They appear on their own \
                         once installed.",
                        names.join(", ")
                    ))
                    .small(),
                )
                .wrap(),
            );
        }
    }

    fn setup_access(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let general = &mut self.draft.general;
        for &escalation in Escalation::choices() {
            let program = match escalation {
                Escalation::Auto | Escalation::None => None,
                explicit => explicit.resolve(true),
            };
            let installed = program.as_deref().is_none_or(|p| which(p).is_some());
            let badge = if escalation == Escalation::Auto {
                Some(("Recommended", palette.success))
            } else if !installed {
                Some(("Not installed", palette.muted))
            } else {
                None
            };
            let selected = general.escalation == escalation;
            let enabled = installed || selected;
            if option_card(
                ui,
                &palette,
                selected,
                enabled,
                escalation.label(),
                badge,
                &escalation.help(),
            )
            .clicked()
                && enabled
            {
                general.escalation = escalation;
            }
        }
    }

    fn setup_updates(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let general = &mut self.draft.general;
        let card = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            Frame::new()
                .fill(rgb(palette.background))
                .stroke(Stroke::new(1.0, rgb(palette.border)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(18, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui);
                });
        };
        card(ui, &mut |ui| {
            widgets::setting_row(
                ui,
                "Check for updates when upgr opens",
                "Asks every source for newer versions in the background each time the app \
                 starts. Turn this off on slow or metered connections; you can always check by \
                 hand with F5.",
                |ui| widgets::toggle(ui, &mut general.check_on_start),
            );
        });
        ui.add_space(4.0);
        card(ui, &mut |ui| {
            widgets::setting_row(
                ui,
                "Skip package manager prompts in the terminal",
                "Like always passing --yes to upgr up and friends. The app is unaffected: it \
                 always shows you the commands first.",
                |ui| widgets::toggle(ui, &mut general.assume_yes),
            );
        });
    }

    fn setup_ready(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let draft = &self.draft;
        let available: Vec<_> = self
            .engine
            .managers()
            .iter()
            .filter(|m| m.is_available())
            .collect();
        let enabled = available
            .iter()
            .filter(|m| draft.settings(&m.meta().id).enabled)
            .count();
        let upgraded = available
            .iter()
            .filter(|m| {
                let settings = draft.settings(&m.meta().id);
                settings.enabled && settings.upgrade && m.supports(OpKind::Upgrade)
            })
            .count();
        let access = match draft.general.escalation {
            Escalation::Auto => format!(
                "Automatic, {} in the app",
                Escalation::Auto
                    .resolve(true)
                    .unwrap_or_else(|| "nothing needed".into())
            ),
            other => other.label().to_owned(),
        };
        let checks = if draft.general.check_on_start {
            "When upgr opens"
        } else {
            "Only when you ask"
        };
        let accent = if draft.ui.colors.accent.is_some() {
            ", custom accent"
        } else {
            ""
        };
        let rows = [
            (
                "Look",
                format!("{}{accent}", draft.ui.preset.label()),
                SetupStep::Welcome,
            ),
            (
                "Sources",
                format!("{enabled} in use, {upgraded} in “Update everything”"),
                SetupStep::Sources,
            ),
            ("Administrator access", access, SetupStep::Access),
            ("Update checks", checks.to_owned(), SetupStep::Updates),
        ];

        let mut jump = None;
        Frame::new()
            .fill(rgb(palette.background))
            .stroke(Stroke::new(1.0, rgb(palette.border)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(18, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, (name, value, step)) in rows.into_iter().enumerate() {
                    if index > 0 {
                        widgets::divider(ui, &palette);
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            vec2(170.0, 20.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(170.0);
                                ui.label(muted(name));
                            },
                        );
                        ui.label(RichText::new(value).medium());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .link(RichText::new("Change").small())
                                .on_hover_text(format!("Back to {}", step.title()))
                                .clicked()
                            {
                                jump = Some(step);
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        if jump.is_some() {
            self.setup = jump;
        }

        next_steps(ui, &palette);
    }
}

/// Pointers to the main features, as a two-by-two grid of small cards.
fn next_steps(ui: &mut Ui, palette: &Palette) {
    widgets::section(ui, "Where to go from here");
    let tips = [
        (
            icons::UPGRADE,
            "Update everything",
            "Top right. Upgrades every source in one go.",
        ),
        (
            icons::SEARCH,
            "Discover",
            "Ctrl+F searches every source at once.",
        ),
        (
            icons::SETTINGS,
            "Settings",
            "All of this, plus themes and custom sources.",
        ),
        (
            icons::RUN,
            "Terminal",
            "`upgr up` does the same as Update everything.",
        ),
    ];
    let gap = 10.0;
    let tile_width = (ui.available_width() - gap) / 2.0;
    for pair in tips.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (icon, title, text) in pair {
                tip(ui, palette, tile_width, icon, title, text);
            }
        });
    }
}

/// The step bar at the top: one segment per page, filling smoothly as pages change.
fn progress(ui: &mut Ui, palette: &Palette, step: SetupStep) {
    let count = SetupStep::ALL.len();
    let gap = 6.0;
    let height = 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let segment = (rect.width() - gap * (count - 1) as f32) / count as f32;
    let filled = ui.ctx().animate_value_with_time(
        Id::unique("setup_progress"),
        (step.index() + 1) as f32,
        0.3,
    );
    let painter = ui.painter();
    for index in 0..count {
        let left = rect.left() + index as f32 * (segment + gap);
        let track = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(segment, height));
        painter.rect_filled(track, 2.0, rgb(palette.border));
        let fraction = (filled - index as f32).clamp(0.0, 1.0);
        if fraction > 0.0 {
            let mut bar = track;
            bar.set_width(segment * fraction);
            painter.rect_filled(bar, 2.0, rgb(palette.accent));
        }
    }
}

/// Small uppercase text over a column.
fn column_label(palette: &Palette, text: &str) -> RichText {
    RichText::new(text)
        .size(10.5)
        .medium()
        .color(rgb(palette.muted))
}

/// The "Use" and "Update everything" headings, aligned with the toggles beneath them.
fn column_headers(ui: &mut Ui, palette: &Palette) {
    let rect = ui.min_rect();
    let right = rect.right() - 16.0;
    let y = rect.bottom() - 18.0;
    for (text, width, offset) in [
        ("UPDATE EVERYTHING", UPGRADE_WIDTH, 0.0),
        ("USE", USE_WIDTH, UPGRADE_WIDTH),
    ] {
        ui.painter().text(
            egui::pos2(right - offset - width / 2.0, y),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(10.5),
            rgb(palette.muted),
        );
    }
}

/// One row of the sources list: text on the left in the room the toggles leave.
/// Returns the height of the text, so the toggles can be centered on it.
fn source_row(ui: &mut Ui, text: impl FnOnce(&mut Ui)) -> f32 {
    let mut height = 0.0;
    Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let width = (ui.available_width() - USE_WIDTH - UPGRADE_WIDTH).max(120.0);
                let inner = ui.allocate_ui_with_layout(
                    vec2(width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        text(ui);
                    },
                );
                height = inner.response.rect.height();
            });
        });
    height
}

/// A fixed-width cell with its content centered on a row of `height`.
fn toggle_cell(ui: &mut Ui, width: f32, height: f32, add: impl FnOnce(&mut Ui)) {
    // The row's frame has already been laid out; place the cell at the right edge of it.
    let row = ui.min_rect();
    let right = row.right()
        - 16.0
        - if width == USE_WIDTH {
            UPGRADE_WIDTH
        } else {
            0.0
        };
    let cell = Rect::from_min_max(
        egui::pos2(right - width, row.bottom() - 12.0 - height),
        egui::pos2(right, row.bottom() - 12.0),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(cell)
            .layout(Layout::centered_and_justified(Direction::TopDown)),
        add,
    );
}

/// A tile previewing a theme preset, scaled to `width`.
fn theme_tile(ui: &mut Ui, preset: Preset, selected: bool, width: f32) -> Response {
    let p = preset.palette();
    let size = vec2(width, (width * 0.62).round());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let radius = CornerRadius::same(8);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, rgb(p.background));
    let sidebar = rect.width() * 0.22;
    let bar = Rect::from_min_size(rect.min, vec2(sidebar, rect.height()));
    painter.rect_filled(
        bar,
        CornerRadius {
            nw: 8,
            sw: 8,
            ne: 0,
            se: 0,
        },
        rgb(p.surface),
    );
    for i in 0..3 {
        let y = rect.top() + 12.0 + i as f32 * 8.0;
        painter.hline(
            (rect.left() + 6.0)..=(rect.left() + sidebar - 6.0),
            y,
            Stroke::new(2.5, rgb(if i == 0 { p.accent } else { p.border })),
        );
    }
    let card = Rect::from_min_max(
        rect.min + vec2(sidebar + 8.0, 10.0),
        egui::pos2(rect.right() - 8.0, rect.top() + 10.0 + rect.height() * 0.32),
    );
    painter.rect_filled(card, 4.0, rgb(p.surface));
    painter.circle_filled(
        card.right_center() - vec2(10.0, 0.0),
        (card.height() * 0.22).min(5.0),
        rgb(p.accent),
    );
    painter.hline(
        (card.left() + 7.0)..=(card.left() + card.width() * 0.5),
        card.center().y,
        Stroke::new(2.5, rgb(p.text).gamma_multiply(0.5)),
    );
    painter.text(
        egui::pos2(rect.left() + sidebar + 8.0, rect.bottom() - 13.0),
        Align2::LEFT_CENTER,
        preset.label(),
        FontId::proportional(12.5),
        rgb(p.text),
    );
    let ring = ui.visuals().selection.bg_fill;
    if selected {
        painter.rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(11),
            Stroke::new(2.0, ring),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, rgb(p.border)),
            StrokeKind::Inside,
        );
    } else {
        let stroke = if response.hovered() {
            Stroke::new(1.5, rgb(p.accent))
        } else {
            Stroke::new(1.0, rgb(p.border))
        };
        painter.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, preset.label()));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A round accent color choice.
fn accent_dot(
    ui: &mut Ui,
    palette: &Palette,
    color: Color,
    selected: bool,
    name: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let painter = ui.painter();
    let center = rect.center();
    painter.circle_filled(center, 11.0, rgb(color));
    if selected {
        painter.circle_stroke(center, 14.0, Stroke::new(2.0, rgb(color)));
        painter.text(
            center,
            Align2::CENTER_CENTER,
            icons::OK,
            FontId::proportional(11.0),
            rgb(color.contrast_text()),
        );
    } else if response.hovered() {
        painter.circle_stroke(center, 14.0, Stroke::new(1.5, rgb(palette.border)));
    }
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    response
        .on_hover_text(name)
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// The custom accent choice: a rainbow ring, filled with the custom color once one is picked.
fn custom_dot(ui: &mut Ui, palette: &Palette, custom: Option<Color>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let painter = ui.painter();
    let center = rect.center();
    let hues = [
        0xef4444, 0xf97316, 0xeab308, 0x22c55e, 0x14b8a6, 0x3b82f6, 0x8b5cf6, 0xec4899,
    ];
    let step = std::f32::consts::TAU / hues.len() as f32;
    for (i, hex) in hues.into_iter().enumerate() {
        let from = i as f32 * step;
        let points: Vec<egui::Pos2> = (0..=6)
            .map(|k| {
                let angle = from + step * k as f32 / 6.0;
                center + 9.5 * vec2(angle.cos(), angle.sin())
            })
            .collect();
        painter.add(egui::Shape::line(
            points,
            Stroke::new(3.0, rgb(Color::hex(hex))),
        ));
    }
    if let Some(color) = custom {
        painter.circle_filled(center, 6.5, rgb(color));
        painter.circle_stroke(center, 14.0, Stroke::new(2.0, rgb(color)));
    } else {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(13.0),
            rgb(palette.text),
        );
        if response.hovered() {
            painter.circle_stroke(center, 14.0, Stroke::new(1.5, rgb(palette.border)));
        }
    }
    response
        .widget_info(|| WidgetInfo::selected(Role::Button, true, custom.is_some(), "Custom color"));
    response
        .on_hover_text("Pick any color")
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// A row of mutually exclusive choices in one pill.
fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    palette: &Palette,
    value: &mut T,
    options: &[T],
    label: fn(T) -> &'static str,
) {
    Frame::new()
        .fill(rgb(palette.background))
        .stroke(Stroke::new(1.0, rgb(palette.border)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for option in options {
                    let selected = *value == *option;
                    let text = RichText::new(label(*option))
                        .medium()
                        .color(rgb(if selected {
                            palette.text
                        } else {
                            palette.muted
                        }));
                    let fill = if selected {
                        rgb(palette.surface.mix(palette.text, 0.10))
                    } else {
                        Color32::TRANSPARENT
                    };
                    let button = Button::new(text)
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(7))
                        .min_size(vec2(84.0, 30.0))
                        .selected(false);
                    if ui.add(button).clicked() {
                        *value = *option;
                    }
                }
            });
        });
}

/// A selectable card with a radio mark, a title, an optional badge and a description.
fn option_card(
    ui: &mut Ui,
    palette: &Palette,
    selected: bool,
    enabled: bool,
    title: &str,
    badge: Option<(&str, Color)>,
    description: &str,
) -> Response {
    let mut prepared = Frame::new()
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .begin(ui);
    {
        let ui = &mut prepared.content_ui;
        ui.set_width(ui.available_width());
        if !enabled {
            ui.disable();
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (mark, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
            let center = mark.center();
            if selected {
                ui.painter().circle_filled(center, 9.0, rgb(palette.accent));
                ui.painter()
                    .circle_filled(center, 3.5, rgb(palette.accent.contrast_text()));
            } else {
                ui.painter()
                    .circle_stroke(center, 8.0, Stroke::new(1.5, rgb(palette.border)));
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).size(14.5).semibold());
                    if let Some((text, color)) = badge {
                        widgets::badge(ui, text, rgb(color));
                    }
                });
                ui.add(Label::new(muted(description).small()).wrap());
            });
        });
    }
    let response = prepared.allocate_space(ui).interact(Sense::click());
    let hovered = enabled && response.hovered();
    prepared.frame.fill = if selected {
        rgb(palette.accent).gamma_multiply(0.10)
    } else if hovered {
        rgb(palette.background.mix(palette.accent, 0.04))
    } else {
        rgb(palette.background)
    };
    prepared.frame.stroke = if selected {
        Stroke::new(1.5, rgb(palette.accent))
    } else if hovered {
        Stroke::new(1.0, rgb(palette.accent).gamma_multiply(0.6))
    } else {
        Stroke::new(1.0, rgb(palette.border))
    };
    prepared.paint(ui);
    let response = response.on_hover_cursor(if enabled {
        CursorIcon::PointingHand
    } else {
        CursorIcon::NotAllowed
    });
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, title));
    response
}

/// A small card with an icon, a title and one line of help.
fn tip(ui: &mut Ui, palette: &Palette, width: f32, icon: &str, title: &str, text: &str) {
    Frame::new()
        .fill(rgb(palette.background))
        .stroke(Stroke::new(1.0, rgb(palette.border)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(width - 26.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let (chip, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                ui.painter()
                    .rect_filled(chip, 8.0, rgb(palette.accent).gamma_multiply(0.15));
                ui.painter().text(
                    chip.center(),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(14.0),
                    rgb(palette.accent),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).semibold());
                    widgets::help(ui, text);
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_walk_forward_and_back() {
        assert_eq!(SetupStep::Welcome.previous(), None);
        assert_eq!(SetupStep::Welcome.next(), Some(SetupStep::Sources));
        assert_eq!(SetupStep::Ready.previous(), Some(SetupStep::Updates));
        assert_eq!(SetupStep::Ready.next(), None);
    }
}
