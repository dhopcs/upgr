//! Small reusable widgets that follow the active palette.

use egui::text::TextWrapping;
use egui::{
    Align, Button, Color32, CornerRadius, FontSelection, Frame, Label, Layout, Margin, Response,
    RichText, Role, Sense, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, WidgetInfo, vec2,
};

use super::icons;
use super::jobs::Failure;
use super::theme::{self, rgb};
use crate::config::Palette;
use crate::manager::Package;

/// Space between a card's border and its content.
const CARD_PAD: i8 = 14;

/// A raised panel grouping related content.
pub(crate) fn card<R>(ui: &mut Ui, palette: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame(ui, palette)
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, add)
        .inner
}

/// A card of [`package_row`]s. The rows bring their own side padding, so their
/// hover highlight reaches almost to the border while the text lines up with other cards.
pub(crate) fn list_card<R>(ui: &mut Ui, palette: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    let side = CARD_PAD - ROW_PAD;
    card_frame(ui, palette)
        .inner_margin(Margin {
            left: side,
            right: side,
            top: 10,
            bottom: side,
        })
        .show(ui, add)
        .inner
}

fn card_frame(ui: &Ui, palette: &Palette) -> Frame {
    Frame::new()
        .fill(rgb(palette.surface))
        .stroke(Stroke::new(1.0, rgb(palette.border)))
        .corner_radius(ui.visuals().window_corner_radius)
}

/// A spinner the height of a line of text; egui's default matches a button.
pub(crate) fn spinner(ui: &mut Ui) -> Response {
    let size = ui.text_style_height(&TextStyle::Body);
    ui.add(egui::Spinner::new().size(size))
}

/// A small pill with tinted background, sized to its text.
pub(crate) fn badge(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    let text = text.into();
    let font = TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(text.clone(), font, color);
    let padding = vec2(7.0, 2.0);
    let (rect, response) = ui.allocate_exact_size(galley.size() + padding * 2.0, Sense::hover());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(u8::MAX),
        color.gamma_multiply(0.18),
    );
    ui.painter().galley(rect.min + padding, galley, color);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    response
}

/// The main call to action on a page.
pub(crate) fn primary(ui: &mut Ui, palette: &Palette, text: &str) -> Response {
    filled(ui, palette.accent, text)
}

/// A destructive action.
pub(crate) fn danger(ui: &mut Ui, palette: &Palette, text: &str) -> Response {
    filled(ui, palette.danger, text)
}

fn filled(ui: &mut Ui, color: crate::config::Color, text: &str) -> Response {
    let label = RichText::new(text)
        .semibold()
        .color(rgb(color.contrast_text()));
    ui.add(Button::new(label).fill(rgb(color)))
}

/// Muted secondary text.
pub(crate) fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).weak()
}

/// A heading over a group of content.
pub(crate) fn section(ui: &mut Ui, text: &str) {
    ui.add_space(16.0);
    ui.label(RichText::new(text).size(15.0).semibold());
    ui.add_space(4.0);
}

/// Real font weights for inline text: egui's own `strong` only brightens the color.
pub(crate) trait Weight {
    /// Medium weight, for labels.
    fn medium(self) -> Self;
    /// Semibold weight with the strong color, for titles and names.
    fn semibold(self) -> Self;
}

impl Weight for RichText {
    fn medium(self) -> Self {
        self.variation("wght", theme::MEDIUM)
    }

    fn semibold(self) -> Self {
        self.strong().variation("wght", theme::SEMIBOLD)
    }
}

/// Small muted help text, with `backticked` spans and `{placeholders}` set as code.
pub(crate) fn help(ui: &mut Ui, text: &str) -> Response {
    let style = ui.style().clone();
    let small = TextStyle::Small.resolve(&style).size;
    let mut job = egui::text::LayoutJob::default();
    for (span, code) in code_spans(text) {
        let part = if code {
            RichText::new(span)
                .code()
                .size(small - 0.5)
                .color(ui.visuals().text_color())
        } else {
            muted(span).small()
        };
        part.append_to(&mut job, &style, FontSelection::Default, Align::Center);
    }
    ui.add(Label::new(job).wrap())
}

/// Splits `text` into plain and code spans: `backticked` text and `{placeholders}`.
fn code_spans(text: &str) -> Vec<(&str, bool)> {
    let mut spans = Vec::new();
    for (index, part) in text.split('`').enumerate() {
        if index % 2 == 1 {
            spans.push((part, true));
            continue;
        }
        let mut rest = part;
        while let Some(start) = rest.find('{') {
            let Some(len) = rest[start..].find('}') else {
                break;
            };
            spans.push((&rest[..start], false));
            spans.push((&rest[start..=start + len], true));
            rest = &rest[start + len + 1..];
        }
        spans.push((rest, false));
    }
    spans.retain(|(span, _)| !span.is_empty());
    spans
}

/// Text wrapped to at most `rows` lines, ending in an ellipsis if cut short.
pub(crate) fn clamped(ui: &mut Ui, text: RichText, rows: usize) -> Response {
    let mut job = egui::text::LayoutJob::default();
    text.append_to(&mut job, ui.style(), FontSelection::Default, Align::Min);
    job.wrap = TextWrapping {
        max_width: ui.available_width(),
        max_rows: rows,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    ui.add(Label::new(galley))
}

/// An on/off switch.
pub(crate) fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let size = vec2(2.0, 1.1) * ui.spacing().interact_size.y * 0.8;
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let visuals = ui.style().interact_selectable(&response, *on);
        let fill = if *on {
            ui.visuals().hyperlink_color
        } else {
            ui.visuals().widgets.inactive.bg_fill
        };
        let fill = if ui.is_enabled() {
            fill
        } else {
            fill.gamma_multiply(0.4)
        };
        let radius = rect.height() / 2.0;
        ui.painter()
            .rect(rect, radius, fill, visuals.bg_stroke, StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = if *on {
            Color32::WHITE
        } else {
            ui.visuals().widgets.inactive.fg_stroke.color
        };
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), radius * 0.72, knob);
    }
    response
}

/// One setting: a title and explanation on the left, its control on the right.
///
/// The text starts at the top of the row and the control is centered against it.
/// A title on its own is instead centered on a control-sized row.
pub(crate) fn setting_row<R>(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width();
    let text_width = width - (width * 0.4).clamp(120.0, 320.0) - 16.0;
    let title = RichText::new(title).semibold();
    ui.horizontal_top(|ui| {
        let height = if description.is_empty() {
            let height = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(
                vec2(text_width, height),
                Layout::left_to_right(Align::Center),
                |ui| ui.label(title),
            );
            height
        } else {
            let text = ui.allocate_ui_with_layout(
                vec2(text_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(title);
                    ui.add(Label::new(muted(description).small()).wrap());
                },
            );
            text.response.rect.height()
        };
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), height),
            Layout::right_to_left(Align::Center),
            control,
        )
        .inner
    })
    .inner
}

/// A thin line between rows of a card, halfway between them.
pub(crate) fn divider(ui: &mut Ui, palette: &Palette) {
    const GAP: f32 = 5.0;
    // Item spacing already sits above the line, so it is added again below.
    ui.add_space(GAP);
    let rect = ui.available_rect_before_wrap();
    let y = ui.cursor().top();
    ui.painter()
        .hline(rect.x_range(), y, Stroke::new(1.0, rgb(palette.border)));
    ui.add_space(GAP + ui.spacing().item_spacing.y);
}

/// Lays out `count` equally sized tiles in as many columns of at least `min_width` as fit.
pub(crate) fn tiles(
    ui: &mut Ui,
    min_width: f32,
    height: f32,
    count: usize,
    mut add: impl FnMut(&mut Ui, usize, egui::Vec2),
) {
    const GAP: f32 = 12.0;
    let width = ui.available_width();
    let columns = (1..count.max(1))
        .take_while(|n| (*n + 1) as f32 * (min_width + GAP) - GAP <= width)
        .count()
        + 1;
    let tile_width = (width - GAP * (columns - 1) as f32) / columns as f32;
    let indices: Vec<usize> = (0..count).collect();
    for row in indices.chunks(columns) {
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for &index in row {
                let size = vec2(tile_width, height);
                ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    add(ui, index, size);
                });
            }
        });
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }
}

/// A dashed-looking placeholder tile inviting the user to add something.
pub(crate) fn add_tile(ui: &mut Ui, palette: &Palette, title: &str, hint: &str) -> Response {
    let rect = ui.max_rect();
    let response = ui.interact(rect, ui.make_persistent_id("add_tile"), Sense::click());
    let hovered = response.hovered();
    let color = if hovered {
        palette.accent
    } else {
        palette.muted
    };
    let radius = ui.visuals().window_corner_radius;
    if hovered {
        ui.painter()
            .rect_filled(rect, radius, rgb(palette.accent).gamma_multiply(0.06));
    }
    dashed_rect(ui, rect.shrink(0.5), rgb(color).gamma_multiply(0.7));
    let center = rect.center();
    ui.painter().text(
        center - vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(34.0),
        rgb(color),
    );
    ui.painter().text(
        center + vec2(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        title,
        egui::FontId::proportional(14.0),
        rgb(if hovered {
            palette.accent
        } else {
            palette.text
        }),
    );
    ui.painter().text(
        center + vec2(0.0, 36.0),
        egui::Align2::CENTER_CENTER,
        hint,
        egui::FontId::proportional(11.5),
        rgb(palette.muted),
    );
    let label = format!("{title}. {hint}");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn dashed_rect(ui: &Ui, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    ui.painter()
        .extend(egui::Shape::dashed_line(&corners, stroke, 6.0, 4.0));
}

/// A friendly placeholder for pages without content.
pub(crate) fn empty_state(ui: &mut Ui, icon: &str, title: &str, hint: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon).size(36.0).weak());
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(17.0).semibold());
        ui.label(muted(hint));
    });
}

/// "All" plus one toggle per source; `selected` is `None` for all.
pub(crate) fn source_chips(
    ui: &mut Ui,
    sources: &[(String, String)],
    selected: &mut Option<String>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(selected.is_none(), "All sources")
            .clicked()
        {
            *selected = None;
        }
        for (id, name) in sources {
            let active = selected.as_deref() == Some(id);
            if ui.selectable_label(active, name).clicked() {
                *selected = if active { None } else { Some(id.clone()) };
            }
        }
    });
}

/// What the button at the end of a package row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowButton {
    Install,
    Remove,
    None,
}

/// Height of a [`package_row`] with a description, for the current style.
pub(crate) fn row_height(ui: &Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body)
        + ui.text_style_height(&egui::TextStyle::Small)
        + 18.0
}

/// Height of a [`package_row`] for this package: shorter when it has no description.
pub(crate) fn fitting_row_height(ui: &Ui, package: &Package) -> f32 {
    if package
        .description
        .as_deref()
        .is_some_and(|d| !d.is_empty())
    {
        row_height(ui)
    } else {
        ui.text_style_height(&egui::TextStyle::Body) + 14.0
    }
}

/// Side padding inside a [`package_row`], clear of its hover highlight.
pub(crate) const ROW_PAD: i8 = 10;

/// One package: name and description on the left, version, source and an action on the right.
///
/// `source` is omitted when the surrounding list is already grouped by source.
///
/// Returns whether the action button was clicked.
pub(crate) fn package_row(
    ui: &mut Ui,
    palette: &Palette,
    package: &Package,
    source: Option<&str>,
    installed: bool,
    button: RowButton,
    height: f32,
) -> bool {
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            ui.visuals().window_corner_radius,
            ui.visuals().faint_bg_color,
        );
    }
    let content = rect.shrink2(vec2(f32::from(ROW_PAD), 4.0));
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(content)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let clicked = match button {
        RowButton::Install if installed => {
            badge(
                &mut row,
                format!("{} Installed", icons::OK),
                rgb(palette.success),
            );
            false
        }
        RowButton::Install => row.button("Install").clicked(),
        RowButton::Remove => row.button("Remove").clicked(),
        RowButton::None => false,
    };
    if let Some(source) = source {
        badge(&mut row, source, rgb(palette.muted));
    }
    let version = match (&package.version, &package.new_version) {
        (Some(old), Some(new)) => format!("{old} → {new}"),
        (None, Some(new)) => format!("→ {new}"),
        (Some(version), None) => version.clone(),
        (None, None) => String::new(),
    };
    if !version.is_empty() {
        row.add(Label::new(RichText::new(version).monospace().weak()).truncate());
    }
    let name = Label::new(RichText::new(&package.name).semibold()).truncate();
    match package.description.as_deref().filter(|d| !d.is_empty()) {
        Some(description) => {
            row.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(name);
                ui.add(Label::new(muted(description).small()).truncate());
            });
        }
        None => {
            row.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(name));
        }
    }
    clicked
}

/// A softly tinted full-width panel.
pub(crate) fn tinted(ui: &mut Ui, color: crate::config::Color, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(rgb(color).gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, rgb(color).gamma_multiply(0.45)))
        .corner_radius(ui.visuals().window_corner_radius)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// The plain-language diagnosis of a failure, with the raw error tucked away.
pub(crate) fn explanation(ui: &mut Ui, palette: &Palette, failure: &Failure) {
    let diagnosis = &failure.diagnosis;
    tinted(ui, palette.danger, |ui| {
        ui.label(
            RichText::new(&diagnosis.summary)
                .semibold()
                .size(15.0)
                .color(rgb(palette.text)),
        );
        if !diagnosis.items.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for item in &diagnosis.items {
                    badge(ui, item, rgb(palette.danger));
                }
            });
        }
        ui.add_space(2.0);
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(icons::HINT).color(rgb(palette.warning)));
            let width = ui.available_width();
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_max_width(width);
                ui.add(
                    Label::new(RichText::new(&diagnosis.advice).color(rgb(palette.text))).wrap(),
                );
            });
        });
        egui::CollapsingHeader::new(muted("Technical details").small())
            .id_salt("technical")
            .show(ui, |ui| technical_details(ui, palette, failure));
    });
}

/// The failed command and the tool's message in a wrapped code block, with a copy button.
fn technical_details(ui: &mut Ui, palette: &Palette, failure: &Failure) {
    let width = ui.available_width();
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(Stroke::new(1.0, rgb(palette.border)))
        .corner_radius(ui.visuals().window_corner_radius)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(width - 20.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            let code = |text: String| RichText::new(text).monospace().size(12.0);
            if let Some(command) = &failure.command {
                ui.add(Label::new(code(format!("$ {command}")).color(rgb(palette.accent))).wrap());
            }
            ui.add(Label::new(code(failure.message.clone()).color(rgb(palette.text))).wrap());
        });
    if ui
        .small_button(format!("{}  Copy", icons::COPY))
        .on_hover_text("Copy the command and error, for a bug report or forum post")
        .clicked()
    {
        ui.ctx().copy_text(failure.error.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::code_spans;

    #[test]
    fn help_marks_backticks_and_placeholders_as_code() {
        assert_eq!(
            code_spans("Run `sh -c`; {query} is the term"),
            [
                ("Run ", false),
                ("sh -c", true),
                ("; ", false),
                ("{query}", true),
                (" is the term", false),
            ]
        );
        assert_eq!(code_spans("unclosed {brace"), [("unclosed {brace", false)]);
    }
}
