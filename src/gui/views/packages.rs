//! Package list pages: Updates, Discover and Installed.

use egui::{Align, Layout, RichText, ScrollArea, TextEdit, Ui};

use crate::gui::app::{Action, App, Request};
use crate::gui::icons;
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, RowButton, Weight, muted};
use crate::human::plural;
use crate::manager::{OpKind, Package};

/// Padding inside the search and filter boxes.
const FIELD_MARGIN: egui::Vec2 = egui::vec2(10.0, 7.0);

/// A package ready to draw, with the display name of its source.
struct Row<'a> {
    package: &'a Package,
    source: &'a str,
    installed: bool,
}

impl App {
    pub(in crate::gui) fn updates(&mut self, ui: &mut Ui) {
        let sources = self.sources(OpKind::Updates);
        widgets::source_chips(ui, &sources, &mut self.browse.source);
        ui.add_space(4.0);
        let shown: Vec<_> = sources
            .iter()
            .filter(|(id, _)| self.browse.source.as_ref().is_none_or(|s| s == id))
            .collect();
        let loading = shown
            .iter()
            .any(|(id, _)| self.store.is_loading(OpKind::Updates, id));
        let total: usize = shown
            .iter()
            .map(|(id, _)| self.store.packages(OpKind::Updates, id).len())
            .sum();
        if total == 0 && !loading {
            self.problems(ui, OpKind::Updates, &sources);
            widgets::empty_state(
                ui,
                icons::OK,
                "Everything is up to date",
                "Check again any time with F5.",
            );
            return;
        }
        let palette = self.palette;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            self.problems(ui, OpKind::Updates, &sources);
            for (id, name) in shown {
                let packages = self.store.packages(OpKind::Updates, id);
                let busy = self.store.is_loading(OpKind::Updates, id);
                if packages.is_empty() && !busy {
                    continue;
                }
                let mut action = None;
                widgets::list_card(ui, &palette, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_space(f32::from(widgets::ROW_PAD));
                        ui.label(RichText::new(name).semibold().size(15.0));
                        if busy {
                            widgets::spinner(ui);
                        } else {
                            widgets::badge(
                                ui,
                                plural(packages.len(), "update"),
                                rgb(palette.accent),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(f32::from(widgets::ROW_PAD));
                            let can_upgrade = self
                                .engine
                                .manager(id)
                                .is_ok_and(|m| m.supports(OpKind::Upgrade));
                            if !busy && can_upgrade && ui.button(format!("Update {name}")).clicked()
                            {
                                action = Some(Action::Request(Request::upgrade(
                                    vec![id.clone()],
                                    format!("Update {name}"),
                                )));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for package in packages {
                        let height = widgets::fitting_row_height(ui, package);
                        widgets::package_row(
                            ui,
                            &palette,
                            package,
                            None,
                            false,
                            RowButton::None,
                            height,
                        );
                    }
                });
                self.actions.extend(action);
                ui.add_space(6.0);
            }
        });
    }

    pub(in crate::gui) fn discover(&mut self, ui: &mut Ui) {
        let sources = self.sources(OpKind::Search);
        // The button matches the field's height and the row ends flush with the page.
        let height = ui.text_style_height(&egui::TextStyle::Body) + 2.0 * FIELD_MARGIN.y;
        let row = egui::vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().interact_size.y = height;
            let clicked = widgets::primary(ui, &self.palette, "Search").clicked();
            let field = TextEdit::singleline(&mut self.browse.query)
                .id_salt("search")
                .hint_text("Search for apps, tools and libraries…  (Ctrl+F)")
                .desired_width(ui.available_width())
                .margin(FIELD_MARGIN);
            let response = ui.add(field);
            if self.browse.focus_search {
                response.request_focus();
                self.browse.focus_search = false;
            }
            let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if submitted || clicked {
                self.actions.push(Action::Search);
            }
        });
        widgets::source_chips(ui, &sources, &mut self.browse.source);

        if self.browse.searched.is_empty() {
            let names: Vec<&str> = sources.iter().map(|(_, name)| name.as_str()).collect();
            let hint = if names.is_empty() {
                "No enabled source supports searching.".to_owned()
            } else {
                format!("Searches {} at once.", names.join(", "))
            };
            widgets::empty_state(ui, icons::SEARCH, "Find something to install", &hint);
            return;
        }
        let searching: Vec<&str> = sources
            .iter()
            .filter(|(id, _)| self.store.is_loading(OpKind::Search, id))
            .map(|(_, name)| name.as_str())
            .collect();
        let rows = self.rows(OpKind::Search, &sources);
        ui.horizontal(|ui| {
            if searching.is_empty() {
                ui.label(muted(format!(
                    "{} for “{}”",
                    plural(rows.len(), "result"),
                    self.browse.searched
                )));
            } else {
                widgets::spinner(ui);
                ui.label(muted(format!("Searching {}…", searching.join(", "))));
            }
        });
        self.problems(ui, OpKind::Search, &sources);
        if rows.is_empty() && searching.is_empty() {
            widgets::empty_state(
                ui,
                icons::NO_MATCH,
                "No matches",
                "Try a shorter or different search term.",
            );
            return;
        }
        if let Some((id, name)) = self.package_list(ui, &rows, RowButton::Install) {
            self.actions
                .push(Action::Request(Request::install(&id, &name)));
        }
    }

    pub(in crate::gui) fn installed(&mut self, ui: &mut Ui) {
        let sources = self.sources(OpKind::Installed);
        ui.add(
            TextEdit::singleline(&mut self.browse.filter)
                .hint_text("Filter installed packages…")
                .desired_width(f32::INFINITY)
                .margin(FIELD_MARGIN),
        );
        widgets::source_chips(ui, &sources, &mut self.browse.source);
        let filter = self.browse.filter.trim();
        let mut rows = self.rows(OpKind::Installed, &sources);
        rows.retain(|row| contains_ignoring_case(&row.package.name, filter));
        let loading = sources
            .iter()
            .any(|(id, _)| self.store.is_loading(OpKind::Installed, id));
        ui.horizontal(|ui| {
            ui.label(muted(plural(rows.len(), "package")));
            if loading {
                widgets::spinner(ui);
            }
        });
        self.problems(ui, OpKind::Installed, &sources);
        if rows.is_empty() && !loading {
            widgets::empty_state(
                ui,
                icons::LIST,
                "Nothing here",
                "No installed packages match.",
            );
            return;
        }
        let removable = |id: &str| {
            self.engine
                .manager(id)
                .is_ok_and(|m| m.supports(OpKind::Remove))
        };
        if let Some((id, name)) = self.package_list(ui, &rows, RowButton::Remove)
            && removable(&id)
        {
            self.actions
                .push(Action::Request(Request::remove(&id, &name)));
        }
    }

    /// Ready results of `kind`, in source order, honouring the source filter.
    fn rows<'a>(&'a self, kind: OpKind, sources: &'a [(String, String)]) -> Vec<Row<'a>> {
        sources
            .iter()
            .filter(|(id, _)| self.browse.source.as_ref().is_none_or(|s| s == id))
            .flat_map(|(id, name)| {
                self.store
                    .packages(kind, id)
                    .iter()
                    .map(move |package| Row {
                        package,
                        source: name,
                        installed: package.installed || self.store.is_installed(id, &package.name),
                    })
            })
            .collect()
    }

    /// A virtualised list of rows; returns the manager id and name of a clicked package.
    fn package_list(
        &self,
        ui: &mut Ui,
        rows: &[Row<'_>],
        button: RowButton,
    ) -> Option<(String, String)> {
        let mut clicked = None;
        let height = widgets::row_height(ui);
        ScrollArea::vertical()
            .auto_shrink(false)
            .show_rows(ui, height, rows.len(), |ui, range| {
                for row in &rows[range] {
                    if widgets::package_row(
                        ui,
                        &self.palette,
                        row.package,
                        Some(row.source),
                        row.installed,
                        button,
                        height,
                    ) {
                        clicked = Some((row.package.manager.clone(), row.package.name.clone()));
                    }
                }
            });
        clicked
    }

    /// Warnings for sources whose query failed.
    fn problems(&self, ui: &mut Ui, kind: OpKind, sources: &[(String, String)]) {
        for (id, name) in sources {
            if let Some(err) = self.store.error(kind, id) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::WARNING).color(rgb(self.palette.warning)));
                    let text = format!("{name}: {}", err.diagnosis.headline());
                    ui.add(egui::Label::new(muted(text).small()).truncate())
                        .on_hover_text(err.tooltip());
                });
            }
        }
    }
}

/// Whether `haystack` contains `needle`, ignoring case, without allocating
/// for the usual ASCII package names.
fn contains_ignoring_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if !needle.is_ascii() {
        return haystack.to_lowercase().contains(&needle.to_lowercase());
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::contains_ignoring_case;

    #[test]
    fn filters_ignoring_case() {
        assert!(contains_ignoring_case("LibreOffice-Fresh", "office"));
        assert!(contains_ignoring_case("anything", ""));
        assert!(!contains_ignoring_case("vim", "emacs"));
        assert!(contains_ignoring_case("Ärger", "ärg"));
    }
}
