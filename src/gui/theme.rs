//! Turns a [`ThemeConfig`] into egui styling.

use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::style::{Spacing, WidgetVisuals};
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak,
    Margin, Shadow, Stroke, TextStyle, Theme, Visuals, vec2,
};

use crate::config::{CodeFont, Color, Font, Palette, ThemeConfig};

/// Converts a config color to an egui color.
pub(crate) fn rgb(color: Color) -> Color32 {
    let [r, g, b] = color.0;
    Color32::from_rgb(r, g, b)
}

/// The variable font file of an interface font.
fn sans_bytes(font: Font) -> &'static [u8] {
    match font {
        Font::Hyperlegible => include_bytes!("../../assets/fonts/AtkinsonHyperlegibleNext.ttf"),
        Font::Geist => include_bytes!("../../assets/fonts/Geist.ttf"),
        Font::Instrument => include_bytes!("../../assets/fonts/InstrumentSans.ttf"),
    }
}

/// The variable font file of a code font.
fn mono_bytes(font: CodeFont) -> &'static [u8] {
    match font {
        CodeFont::Hyperlegible => include_bytes!("../../assets/fonts/AtkinsonHyperlegibleMono.ttf"),
        CodeFont::Geist => include_bytes!("../../assets/fonts/GeistMono.ttf"),
    }
}

/// `wght` of body text.
pub(crate) const REGULAR: f32 = 400.0;
/// `wght` of buttons and form labels.
pub(crate) const MEDIUM: f32 = 500.0;
/// `wght` of titles and strong text.
pub(crate) const SEMIBOLD: f32 = 640.0;

/// The family for medium-weight text styles.
pub(crate) fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

/// The family for semibold text styles.
pub(crate) fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// The fonts `theme` asks for, with egui's own kept as fallbacks for symbols and emoji.
pub(crate) fn font_definitions(theme: &ThemeConfig) -> FontDefinitions {
    let scale = theme.text_size.factor();
    let mut fonts = FontDefinitions::default();
    for data in fonts.font_data.values_mut() {
        Arc::make_mut(data).tweak.scale *= scale;
    }
    let face = |bytes: &'static [u8], weight: f32| {
        Arc::new(FontData::from_static(bytes).tweak(FontTweak {
            scale,
            coords: VariationCoords::new([("wght", weight)]),
            ..FontTweak::default()
        }))
    };
    let sans_fallbacks = fonts.families[&FontFamily::Proportional].clone();
    let mono_fallbacks = fonts.families[&FontFamily::Monospace].clone();
    let chain = |first: &str, rest: &[String]| {
        std::iter::once(first.to_owned())
            .chain(rest.iter().cloned())
            .collect::<Vec<_>>()
    };
    let sans = sans_bytes(theme.font);
    let mono = mono_bytes(theme.code_font);
    for (name, bytes, weight, family, fallbacks) in [
        (
            "sans",
            sans,
            REGULAR,
            FontFamily::Proportional,
            &sans_fallbacks,
        ),
        ("sans-medium", sans, MEDIUM, medium(), &sans_fallbacks),
        ("sans-semibold", sans, SEMIBOLD, semibold(), &sans_fallbacks),
        (
            "mono",
            mono,
            REGULAR,
            FontFamily::Monospace,
            &mono_fallbacks,
        ),
    ] {
        fonts.font_data.insert(name.to_owned(), face(bytes, weight));
        fonts.families.insert(family, chain(name, fallbacks));
    }
    fonts
}

/// Applies `theme` to every style of `ctx`, so it holds whatever the system theme is.
///
/// Returns false while the chosen fonts are still loading: egui loads fonts at the start
/// of the next frame, so the theme should be applied again until this returns true.
pub(crate) fn apply(ctx: &Context, theme: &ThemeConfig) -> bool {
    let wanted = font_definitions(theme);
    let loaded = ctx.fonts(|fonts| *fonts.definitions() == wanted);
    if !loaded {
        ctx.set_fonts(wanted);
    }
    // Before the first fonts load, the weighted families do not exist yet.
    let has_weights = ctx.fonts(|fonts| fonts.definitions().families.contains_key(&semibold()));
    let weighted = |family: FontFamily| {
        if has_weights {
            family
        } else {
            FontFamily::Proportional
        }
    };
    let palette = theme.palette();
    let radius = CornerRadius::same(theme.radius);
    ctx.set_theme(if palette.is_dark() {
        Theme::Dark
    } else {
        Theme::Light
    });
    ctx.all_styles_mut(|style| {
        style.visuals = visuals(&palette, radius);
        spacing(&mut style.spacing, theme.compact);
        // A 1.2 scale from 12 to 22 points.
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::new(14.0, weighted(medium()))),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (TextStyle::Heading, FontId::new(22.0, weighted(semibold()))),
        ]
        .into();
    });
    ctx.set_zoom_factor(theme.clamped_scale());
    loaded
}

fn visuals(p: &Palette, radius: CornerRadius) -> Visuals {
    let dark = p.is_dark();
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let text = rgb(p.text);
    let raised = rgb(p.surface.mix(p.text, 0.07));
    let hovered = rgb(p.surface.mix(p.accent, 0.2));
    let pressed = rgb(p.surface.mix(p.accent, 0.35));
    let border = Stroke::new(1.0, rgb(p.border));
    let widget = |fill: Color32, stroke: Stroke| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: stroke,
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, text),
        expansion: 0.0,
    };

    v.override_text_color = None;
    v.weak_text_color = Some(rgb(p.muted));
    v.panel_fill = rgb(p.background);
    v.window_fill = rgb(p.surface);
    v.window_stroke = border;
    v.window_corner_radius = radius;
    v.menu_corner_radius = radius;
    v.faint_bg_color = raised;
    v.extreme_bg_color = if dark {
        rgb(p.background.mix(Color::rgb(0, 0, 0), 0.25))
    } else {
        rgb(p.surface)
    };
    v.hyperlink_color = rgb(p.accent);
    v.warn_fg_color = rgb(p.warning);
    v.error_fg_color = rgb(p.danger);
    v.selection.bg_fill = rgb(p.surface.mix(p.accent, 0.4));
    v.selection.stroke = Stroke::new(1.0, text);
    let shadow_alpha = if dark { 110 } else { 35 };
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha / 2),
    };
    v.widgets.noninteractive = widget(rgb(p.surface), border);
    v.widgets.inactive = widget(raised, Stroke::NONE);
    v.widgets.hovered = widget(hovered, Stroke::new(1.0, rgb(p.accent.mix(p.surface, 0.4))));
    v.widgets.active = widget(pressed, Stroke::new(1.0, rgb(p.accent)));
    v.widgets.open = widget(hovered, border);
    v
}

fn spacing(spacing: &mut Spacing, compact: bool) {
    let (item, button, height, margin) = if compact {
        (vec2(6.0, 4.0), vec2(8.0, 3.0), 22.0, 8)
    } else {
        (vec2(8.0, 7.0), vec2(12.0, 5.0), 28.0, 12)
    };
    spacing.item_spacing = item;
    spacing.button_padding = button;
    spacing.interact_size.y = height;
    spacing.window_margin = Margin::same(margin);
    spacing.menu_margin = Margin::same(margin / 2);
}
