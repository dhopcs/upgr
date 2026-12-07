//! Every symbol the interface draws, kept in one place so font coverage is tested.

pub(crate) const HOME: &str = "🏠";
pub(crate) const UPDATES: &str = "⟳";
pub(crate) const SEARCH: &str = "🔍";
pub(crate) const LIST: &str = "☰";
pub(crate) const ACTIVITY: &str = "▶";
pub(crate) const SETTINGS: &str = "⚙";
pub(crate) const UPGRADE: &str = "⬆";
pub(crate) const OK: &str = "✔";
pub(crate) const FAILED: &str = "✖";
pub(crate) const STOPPED: &str = "■";
pub(crate) const WARNING: &str = "⚠";
pub(crate) const PACKAGE: &str = "📦";
pub(crate) const NO_MATCH: &str = "🔎";
pub(crate) const ADD: &str = "➕";
pub(crate) const DELETE: &str = "🗑";
pub(crate) const WAITING: &str = "○";
pub(crate) const SKIPPED: &str = "⏭";
pub(crate) const COPY: &str = "📋";
pub(crate) const RUN: &str = "▶";
pub(crate) const HINT: &str = "💡";
pub(crate) const AUTOMATIONS: &str = "⚡";
pub(crate) const CLOCK: &str = "⏰";
pub(crate) const UP: &str = "⏶";
pub(crate) const DOWN: &str = "⏷";
pub(crate) const DUPLICATE: &str = "🗐";
pub(crate) const CLOSE: &str = "×";
pub(crate) const DIRECTORY: &str = "📂";

#[cfg(test)]
mod tests {
    use super::*;

    /// Icons plus punctuation that appears in proportional text, including manager output like `★`.
    const PROPORTIONAL: &[&str] = &[
        HOME,
        UPDATES,
        SEARCH,
        LIST,
        ACTIVITY,
        SETTINGS,
        UPGRADE,
        OK,
        FAILED,
        STOPPED,
        WARNING,
        PACKAGE,
        NO_MATCH,
        ADD,
        DELETE,
        WAITING,
        SKIPPED,
        COPY,
        RUN,
        HINT,
        AUTOMATIONS,
        CLOCK,
        UP,
        DOWN,
        DUPLICATE,
        CLOSE,
        "·×—“”…★",
    ];

    #[test]
    fn bundled_fonts_cover_every_symbol() {
        use crate::config::{CodeFont, Font, ThemeConfig};

        for (font, code_font) in Font::ALL.into_iter().zip(CodeFont::ALL.into_iter().cycle()) {
            let theme = ThemeConfig {
                font,
                code_font,
                ..ThemeConfig::default()
            };
            let mut harness = egui_kittest::Harness::new_ui(|_| {});
            harness
                .ctx
                .set_fonts(crate::gui::theme::font_definitions(&theme));
            harness.run();
            let missing: Vec<String> = harness.ctx.fonts_mut(|fonts| {
                let proportional = egui::FontId::proportional(14.0);
                let monospace = egui::FontId::monospace(14.0);
                let mut missing: Vec<String> = PROPORTIONAL
                    .iter()
                    .flat_map(|text| text.chars())
                    .filter(|c| !fonts.has_glyph(&proportional, *c))
                    .map(String::from)
                    .collect();
                if !fonts.has_glyphs(&monospace, "→") {
                    missing.push("→ (monospace)".into());
                }
                missing
            });
            assert!(missing.is_empty(), "{font:?}: no glyph for {missing:?}");
        }
    }
}
