//! The Settings page: every config option, edited on a draft until saved.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread;

use egui::{
    Align, Color32, ComboBox, Frame, Grid, Label, Layout, Margin, Panel, RichText, ScrollArea,
    Sense, Slider, Stroke, StrokeKind, TextEdit, TextStyle, Ui, UiBuilder, vec2,
};

use crate::config::{
    CodeFont, Color, Font, ManagerSettings, Palette, Preset, TextSize, ThemeConfig,
};
use crate::exec::Escalation;
use crate::gui::app::{Action, App, NewSource, OwnSource, SettingsTab};
use crate::gui::icons;
use crate::gui::jobs::Failure;
use crate::gui::state::View;
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human::plural;
use crate::manager::custom::{CustomManagerConfig, default_pattern};
use crate::manager::git::{self, Follow, GitRepoConfig};
use crate::manager::release::{self, Forge, ReleaseConfig};
use crate::manager::{Manager, OpKind, Package};

/// Readable line length for forms.
pub(super) const FORM_WIDTH: f32 = 980.0;

/// Gap on each side of the line between the list and the editor on the
/// Custom sources tab.
const PANE_GAP: i8 = 18;

/// The list on the left of a list-and-editor tab.
fn list_frame() -> Frame {
    Frame::new().inner_margin(Margin {
        right: PANE_GAP,
        ..Margin::ZERO
    })
}

/// The editor on the right of a list-and-editor tab.
fn detail_pane(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .inner_margin(Margin {
            left: PANE_GAP,
            ..Margin::ZERO
        })
        .show(ui, add);
}

impl App {
    pub(in crate::gui) fn settings(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (SettingsTab::General, "General"),
                (SettingsTab::Appearance, "Appearance"),
                (SettingsTab::Sources, "Sources"),
                (SettingsTab::Custom, "Custom sources"),
            ] {
                ui.selectable_value(&mut self.settings_page.tab, tab, label);
            }
        });
        ui.add_space(6.0);
        self.save_bar(ui);
        if self.settings_page.tab == SettingsTab::Custom {
            return self.custom_settings(ui);
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            match self.settings_page.tab {
                SettingsTab::General => self.general_settings(ui),
                SettingsTab::Appearance => self.appearance_settings(ui),
                SettingsTab::Sources => self.source_settings(ui),
                SettingsTab::Custom => {}
            }
            ui.add_space(12.0);
        });
    }

    pub(in crate::gui) fn save_bar(&mut self, ui: &mut Ui) {
        let dirty = self.draft != self.config;
        let palette = self.palette;
        Panel::bottom("settings_bar")
            .frame(Frame::new().inner_margin(Margin::symmetric(0, 8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(err) = &self.settings_page.error {
                        ui.label(
                            RichText::new(format!("{} {err}", icons::FAILED))
                                .color(rgb(palette.danger)),
                        );
                    } else if dirty {
                        ui.label(
                            RichText::new("You have unsaved changes").color(rgb(palette.warning)),
                        );
                    } else {
                        ui.label(muted(format!(
                            "All changes saved to {}",
                            self.config_path.display()
                        )));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let save =
                            ui.add_enabled_ui(dirty, |ui| widgets::primary(ui, &palette, "Save"));
                        if save.inner.clicked() {
                            self.actions.push(Action::Save);
                        }
                        if ui
                            .add_enabled(dirty, egui::Button::new("Discard changes"))
                            .clicked()
                        {
                            self.actions.push(Action::Revert);
                        }
                    });
                });
            });
    }

    fn general_settings(&mut self, ui: &mut Ui) {
        ui.set_max_width(ui.available_width().min(FORM_WIDTH));
        let palette = self.palette;
        let current = self
            .engine
            .runner()
            .escalator()
            .unwrap_or("nothing")
            .to_owned();
        let path = self.config_path.display().to_string();
        let general = &mut self.draft.general;

        widgets::section(ui, "Updates");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Check for updates on start",
                "Look for new versions as soon as upgr opens. Nothing is installed without asking.",
                |ui| widgets::toggle(ui, &mut general.check_on_start),
            );
        });

        widgets::section(ui, "Administrator access");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Ask for my password with",
                &format!(
                    "System sources need administrator rights to install and update. {} \
                     In use now: {current}.",
                    Escalation::Auto.help()
                ),
                |ui| {
                    ComboBox::from_id_salt("escalation")
                        .width(200.0)
                        .selected_text(general.escalation.label())
                        .show_ui(ui, |ui| {
                            for &escalation in Escalation::choices() {
                                ui.selectable_value(
                                    &mut general.escalation,
                                    escalation,
                                    escalation.label(),
                                );
                            }
                        });
                },
            );
        });

        widgets::section(ui, "Command line");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Answer “yes” to every prompt",
                "Like passing --yes to each upgr command. The app always asks you first instead.",
                |ui| widgets::toggle(ui, &mut general.assume_yes),
            );
        });

        widgets::section(ui, "In the background");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Notifications and automatic updates",
                "Check for updates on a schedule, get notified, or update automatically while upgr is closed.",
                |ui| {
                    if ui.button("Open Automations").clicked() {
                        self.actions.push(Action::Navigate(View::Automations));
                    }
                },
            );
        });

        widgets::section(ui, "Getting started");
        let mut setup = false;
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Setup guide",
                "Walk through the first-launch questions again: theme, sources and password prompts.",
                |ui| setup = ui.button("Run setup again").clicked(),
            );
        });
        if setup {
            self.start_setup();
        }

        widgets::section(ui, "Config file");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                &path,
                "Everything on this page is stored here. You can also edit it by hand, or run `upgr config edit`.",
                |ui| {
                    if ui.button(format!("{}  Copy path", icons::COPY)).clicked() {
                        ui.ctx().copy_text(path.clone());
                    }
                },
            );
        });
    }

    fn appearance_settings(&mut self, ui: &mut Ui) {
        ui.set_max_width(ui.available_width().min(FORM_WIDTH));
        let palette = self.palette;
        let theme = &mut self.draft.ui;
        widgets::section(ui, "Theme");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
            for preset in Preset::ALL {
                if swatch(ui, preset, theme.preset == preset).clicked() {
                    theme.preset = preset;
                }
            }
        });

        widgets::section(ui, "Look and feel");
        let resolved = theme.palette();
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(
                ui,
                "Accent color",
                "Used for highlights, links and the main buttons.",
                |ui| color_slot(ui, &mut theme.colors.accent, resolved.accent),
            );
            widgets::divider(ui, &palette);
            widgets::setting_row(
                ui,
                "Interface scale",
                "Makes everything larger or smaller.",
                |ui| {
                    ui.add(
                        Slider::new(&mut theme.scale, ThemeConfig::SCALE_RANGE)
                            .step_by(0.05)
                            .suffix("×"),
                    )
                },
            );
            widgets::divider(ui, &palette);
            widgets::setting_row(ui, "Corner radius", "Square or rounded corners.", |ui| {
                ui.add(Slider::new(&mut theme.radius, 0..=16).suffix(" px"))
            });
            widgets::divider(ui, &palette);
            widgets::setting_row(
                ui,
                "Compact spacing",
                "Fits more on screen with tighter padding.",
                |ui| widgets::toggle(ui, &mut theme.compact),
            );
        });

        widgets::section(ui, "Text");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            widgets::setting_row(ui, "Font", "Used for everything except commands.", |ui| {
                choice(ui, "font", &mut theme.font, &Font::ALL, Font::label);
            });
            widgets::divider(ui, &palette);
            widgets::setting_row(
                ui,
                "Code font",
                "Used for commands, patterns and command output.",
                |ui| {
                    choice(
                        ui,
                        "code_font",
                        &mut theme.code_font,
                        &CodeFont::ALL,
                        CodeFont::label,
                    );
                },
            );
            widgets::divider(ui, &palette);
            widgets::setting_row(
                ui,
                "Text size",
                "Changes only the text. Interface scale changes everything.",
                |ui| {
                    // Laid out right to left, so the largest size comes first.
                    for size in TextSize::ALL.into_iter().rev() {
                        ui.selectable_value(&mut theme.text_size, size, size.label());
                    }
                },
            );
        });

        widgets::section(ui, "Colors");
        ui.label(
            muted("Override any color of the theme. Reset returns it to the theme's own.").small(),
        );
        ui.add_space(4.0);
        let base = theme.preset.palette();
        let mut slots = theme.colors.slots_mut(&base);
        let height = ui.spacing().interact_size.y + 20.0;
        widgets::tiles(ui, 210.0, height, slots.len(), |ui, index, _| {
            let slot = &mut slots[index];
            widgets::card(ui, &palette, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    color_slot(ui, slot.value, slot.fallback);
                    ui.label(slot.label);
                });
            });
        });
    }

    fn source_settings(&mut self, ui: &mut Ui) {
        let mut managers = self.engine.managers().to_vec();
        managers.sort_by_key(|m| !m.is_available());
        let installed = managers.iter().filter(|m| m.is_available()).count();
        ui.label(format!(
            "{} known, {installed} installed on this computer. Turn a source off to hide it \
             everywhere, or keep it out of “Update everything” to update it only when you choose.",
            plural(managers.len(), "source")
        ));
        ui.add_space(8.0);
        let height = source_card_height(ui);
        let palette = self.palette;
        let mut changes = Vec::new();
        widgets::tiles(ui, 340.0, height, managers.len(), |ui, index, size| {
            let manager = managers[index].as_ref();
            let mut settings = self.draft.settings(&manager.meta().id);
            let before = settings;
            source_card(ui, &palette, manager, &mut settings, size);
            if settings != before {
                changes.push((manager.meta().id.clone(), settings));
            }
        });
        for (id, settings) in changes {
            if settings == ManagerSettings::default() {
                self.draft.managers.remove(&id);
            } else {
                *self.draft.settings_mut(&id) = settings;
            }
        }
        ui.add_space(4.0);
        // Only text and a link, so the row need not be button height.
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Body);
            ui.horizontal(|ui| {
                ui.label(
                    muted(
                        "Missing a package manager, or programs you build from git or download \
                         from releases?",
                    )
                    .small(),
                );
                if ui.link("Add a custom source").clicked() {
                    self.settings_page.tab = SettingsTab::Custom;
                }
            });
        });
        self.preferred_sources(ui);
    }

    /// The order `upgr install` picks sources in when several have a package.
    fn preferred_sources(&mut self, ui: &mut Ui) {
        enum Change {
            Add(String),
            Swap(usize, usize),
            Remove(usize),
        }
        let palette = self.palette;
        let choices: Vec<(String, String)> = self
            .engine
            .managers()
            .iter()
            .filter(|m| m.is_available() && m.supports(OpKind::Install))
            .map(|m| (m.meta().id.clone(), m.meta().name.clone()))
            .collect();
        let install = &mut self.draft.install;
        let mut change = None;
        widgets::section(ui, "Preferred sources");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width().min(FORM_WIDTH));
            widgets::help(
                ui,
                "When a package is in more than one source, `upgr install <name>` uses the first \
                 of these that has it, and Discover lists them first. With none listed, upgr asks.",
            );
            ui.add_space(6.0);
            let count = install.prefer.len();
            for (index, id) in install.prefer.iter().enumerate() {
                let name = choices
                    .iter()
                    .find(|(i, _)| i == id)
                    .map_or(id.as_str(), |(_, name)| name.as_str());
                ui.horizontal(|ui| {
                    ui.label(muted(format!("{}", index + 1)).monospace());
                    ui.label(RichText::new(name).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(icons::CLOSE)
                            .on_hover_text("Remove")
                            .clicked()
                        {
                            change = Some(Change::Remove(index));
                        }
                        let down = ui
                            .add_enabled(index + 1 < count, egui::Button::new(icons::DOWN).small());
                        if down.on_hover_text("Move down").clicked() {
                            change = Some(Change::Swap(index, index + 1));
                        }
                        let up = ui.add_enabled(index > 0, egui::Button::new(icons::UP).small());
                        if up.on_hover_text("Move up").clicked() {
                            change = Some(Change::Swap(index, index - 1));
                        }
                    });
                });
            }
            let left: Vec<&(String, String)> = choices
                .iter()
                .filter(|(id, _)| !install.prefers(id))
                .collect();
            if !left.is_empty() {
                ui.menu_button(format!("{}  Add a source", icons::ADD), |ui| {
                    for (id, name) in left {
                        if ui.button(name).clicked() {
                            change = Some(Change::Add(id.clone()));
                            ui.close();
                        }
                    }
                });
            }
            widgets::divider(ui, &palette);
            widgets::setting_row(
                ui,
                "Always ask",
                "Ask in the terminal every time, even when this order settles it.",
                |ui| widgets::toggle(ui, &mut install.always_ask),
            );
        });
        match change {
            Some(Change::Add(id)) => install.prefer.push(id),
            Some(Change::Swap(a, b)) => install.prefer.swap(a, b),
            Some(Change::Remove(index)) => {
                install.prefer.remove(index);
            }
            None => {}
        }
    }

    fn custom_settings(&mut self, ui: &mut Ui) {
        let selected = OwnSource::settle(self.settings_page.selected, &self.draft);
        self.settings_page.selected = selected;
        Panel::left("custom_list")
            .resizable(false)
            .exact_size(250.0)
            .frame(list_frame())
            .show(ui, |ui| {
                self.new_menu(ui);
                ui.add_space(8.0);
                ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| self.own_sources(ui));
            });

        detail_pane(ui, |ui| {
            let Some(selected) = selected else {
                self.no_own_sources(ui);
                return;
            };
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                // Keep the cards clear of the scroll bar.
                ui.set_max_width((ui.available_width() - 16.0).min(FORM_WIDTH));
                match selected {
                    OwnSource::Custom(index) => self.custom_editor(ui, index),
                    OwnSource::Repo(index) => self.repo_editor(ui, index),
                    OwnSource::Release(index) => self.release_editor(ui, index),
                }
                ui.add_space(12.0);
            });
        });
    }

    fn new_menu(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let button = egui::Button::new(
            RichText::new(format!("{}  New source  {}", icons::ADD, icons::DOWN))
                .semibold()
                .color(rgb(palette.accent.contrast_text())),
        )
        .fill(rgb(palette.accent));
        egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            ui.set_min_width(340.0);
            for (kind, title, help) in KINDS {
                if menu_entry(ui, title, help) {
                    self.actions.push(Action::New(kind));
                    ui.close();
                }
            }
            ui.separator();
            if menu_entry(
                ui,
                "Example package manager",
                "A working definition for RubyGems to learn from",
            ) {
                self.actions.push(Action::New(NewSource::Example));
                ui.close();
            }
        });
    }

    /// Every source of the user's own, grouped by kind.
    fn own_sources(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let selected = self.settings_page.selected;
        let mut clicked = None;
        let mut row = |ui: &mut Ui, source, name: &str, detail: &str, invalid| {
            if list_row(
                ui,
                &palette,
                name,
                detail,
                selected == Some(source),
                invalid,
            ) {
                clicked = Some(source);
            }
        };
        let draft = &self.draft;

        if !draft.custom.is_empty() {
            list_heading(ui, "Package managers");
        }
        for (index, custom) in draft.custom.iter().enumerate() {
            let name = if custom.name.is_empty() {
                &custom.id
            } else {
                &custom.name
            };
            let detail = format!(
                "{} · {}",
                custom.id,
                plural(custom.commands.len(), "command")
            );
            let invalid = custom.validate().is_err();
            row(ui, OwnSource::Custom(index), name, &detail, invalid);
        }

        if !draft.git.is_empty() {
            list_heading(ui, "Built from source");
        }
        for (index, repo) in draft.git.iter().enumerate() {
            let detail = follow_label(repo.follow());
            let invalid = repo.validate().is_err();
            row(ui, OwnSource::Repo(index), &repo.name, &detail, invalid);
        }

        if !draft.release.is_empty() {
            list_heading(ui, "From releases");
        }
        for (index, entry) in draft.release.iter().enumerate() {
            let detail = [entry.repo.trim(), entry.api.trim()]
                .into_iter()
                .find(|text| !text.is_empty())
                .unwrap_or("no project yet");
            let invalid = entry.validate().is_err();
            row(ui, OwnSource::Release(index), &entry.name, detail, invalid);
        }

        if clicked.is_some() && clicked != selected {
            self.settings_page.selected = clicked;
            self.settings_page.preview = None;
        }
    }

    /// The empty Custom sources tab, offering each kind of source.
    fn no_own_sources(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        widgets::empty_state(
            ui,
            icons::PACKAGE,
            "No custom sources yet",
            "Keep things upgr can't find on its own up to date, alongside everything else.",
        );
        ui.add_space(18.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(ui.available_width().min(620.0));
            widgets::card(ui, &palette, |ui| {
                ui.set_width(ui.available_width());
                for (number, (kind, title, help)) in KINDS.into_iter().enumerate() {
                    if number > 0 {
                        widgets::divider(ui, &palette);
                    }
                    widgets::setting_row(ui, title, help, |ui| {
                        if ui.button(format!("{}  Add", icons::ADD)).clicked() {
                            self.actions.push(Action::New(kind));
                        }
                    });
                }
            });
        });
    }

    /// The title, kind and Remove button over each editor, and what stops it saving;
    /// returns whether Remove was clicked.
    fn editor_header(&self, ui: &mut Ui, title: &str, kind: &str, problem: Option<String>) -> bool {
        let palette = self.palette;
        let mut remove = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).semibold().size(20.0));
            widgets::badge(ui, kind, rgb(palette.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                remove = ui.button(format!("{}  Remove", icons::DELETE)).clicked();
            });
        });
        if let Some(err) = problem {
            ui.add_space(4.0);
            widgets::tinted(ui, palette.danger, |ui| {
                ui.label(format!("{} {err}", icons::FAILED));
            });
        }
        remove
    }

    /// Takes a source out of the draft and opens the one above it.
    fn remove_own(&mut self, source: OwnSource) {
        let draft = &mut self.draft;
        self.settings_page.selected = Some(match source {
            OwnSource::Custom(index) => {
                draft.custom.remove(index);
                OwnSource::Custom(index.saturating_sub(1))
            }
            OwnSource::Repo(index) => {
                draft.git.remove(index);
                OwnSource::Repo(index.saturating_sub(1))
            }
            OwnSource::Release(index) => {
                draft.release.remove(index);
                OwnSource::Release(index.saturating_sub(1))
            }
        });
        self.settings_page.preview = None;
    }

    fn custom_editor(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let custom = &self.draft.custom[index];
        let title = if custom.name.is_empty() {
            custom.id.clone()
        } else {
            custom.name.clone()
        };
        let problem = custom.validate().err();
        let remove = self.editor_header(ui, &title, KINDS[0].1, problem);
        let custom = &mut self.draft.custom[index];

        widgets::section(ui, "About");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            identity_fields(ui, custom);
        });

        widgets::section(ui, "Commands");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            widgets::help(
                ui,
                "Each command runs with `sh -c`. {query} becomes the search term and {packages} \
                 the package names, safely quoted. Leave a command empty if the tool can't do it.",
            );
            for kind in OpKind::ALL {
                form_row(ui, &capitalized(kind.as_str()), kind.help(), |ui| {
                    template_field(ui, &mut custom.commands, kind, example_command(kind));
                });
            }
        });

        widgets::section(ui, "Reading the output");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            widgets::help(
                ui,
                "Each line of output becomes a package. Lines like `name version` and \
                 `name old -> new` work as they are. For anything else, write a regex with the \
                 named groups `name`, `version`, `new_version` and `description`.",
            );
            for kind in OpKind::ALL.into_iter().filter(|kind| kind.is_query()) {
                form_row(ui, &capitalized(kind.as_str()), "", |ui| {
                    template_field(ui, &mut custom.patterns, kind, default_pattern(kind));
                });
            }
        });

        widgets::section(ui, "Try it");
        let custom = &self.draft.custom[index];
        let kinds: Vec<OpKind> = [OpKind::Installed, OpKind::Updates, OpKind::Search]
            .into_iter()
            .filter(|kind| custom.commands.contains_key(kind))
            .collect();
        let ready = custom.validate().is_ok();
        self.preview_card(
            ui,
            &kinds,
            ready,
            "Add an installed, updates or search command to try it here.",
            |_| {
                (
                    "It ran fine but no lines were recognised as packages. \
                     If the tool printed something, adjust the pattern above."
                        .to_owned(),
                    false,
                )
            },
        );

        if remove {
            self.remove_own(OwnSource::Custom(index));
        }
    }

    fn repo_editor(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let problem = self.draft.git[index]
            .validate()
            .and_then(|()| git::validate_all(&self.draft.git))
            .err();
        let title = self.draft.git[index].name.clone();
        let remove = self.editor_header(ui, &title, KINDS[1].1, problem);
        let repo = &mut self.draft.git[index];
        let mut suggest = false;

        widgets::section(ui, "Repository");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            repo_fields(ui, repo);
        });

        widgets::section(ui, "Updates");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            widgets::help(
                ui,
                "Checking for updates fetches the repository. Updating only ever fast-forwards, \
                 so changes of your own are never thrown away.",
            );
            form_row(ui, "Follow", "", |ui| follow_choice(ui, repo));
        });

        widgets::section(ui, "Build and install");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            widgets::help(
                ui,
                "These run in the checkout with sh after each update and stop at the first \
                 failing command. They can use $UPGR_REPO, $UPGR_DIR, and $UPGR_OLD and \
                 $UPGR_NEW: the commits before and after.",
            );
            suggest = steps_fields(ui, repo);
        });

        widgets::section(ui, "Try it");
        let ready = self.draft.git[index].validate().is_ok();
        let name = self.draft.git[index].name.clone();
        self.preview_card(
            ui,
            &[OpKind::Installed, OpKind::Updates],
            ready,
            "",
            |kind| match kind {
                OpKind::Updates => ("Up to date, or not cloned yet.".to_owned(), true),
                _ => (
                    format!(
                        "Not cloned yet. Save, then install it from Discover or with \
                         `upgr install -m {} {name}`.",
                        git::ID
                    ),
                    true,
                ),
            },
        );

        if suggest {
            self.actions.push(Action::SuggestSteps);
        }
        if remove {
            self.remove_own(OwnSource::Repo(index));
        }
    }

    fn release_editor(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let problem = self.draft.release[index]
            .validate()
            .and_then(|()| release::validate_all(&self.draft.release))
            .err();
        let title = self.draft.release[index].name.clone();
        let remove = self.editor_header(ui, &title, KINDS[2].1, problem);
        let entry = &mut self.draft.release[index];

        widgets::section(ui, "Where it's released");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            release_source_fields(ui, entry);
        });

        widgets::section(ui, "Download");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            release_download_fields(ui, entry, index);
        });

        widgets::section(ui, "Your own steps");
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = FORM_GAP;
            widgets::help(
                ui,
                "For downloads that aren't just programs, such as a .deb or fonts. Install runs \
                 instead of copying programs, in the unpacked download, and can use $UPGR_FILE, \
                 $UPGR_DIR, $UPGR_VERSION, $UPGR_OLD and $UPGR_BIN_DIR.",
            );
            snippet_row(
                ui,
                "Install",
                "Leave empty to copy the programs above",
                &mut entry.install,
                "sudo apt-get install -y \"$UPGR_FILE\"",
            );
            snippet_row(
                ui,
                "Uninstall",
                "Runs when you remove it",
                &mut entry.uninstall,
                "",
            );
        });

        widgets::section(ui, "Try it");
        let ready = self.draft.release[index].validate().is_ok();
        self.preview_card(ui, &[OpKind::Installed], ready, "", |_| {
            (
                "The forge answered, but listed no release.".to_owned(),
                false,
            )
        });

        if remove {
            self.remove_own(OwnSource::Release(index));
        }
    }

    /// Runs a read-only query of the source being edited and shows what upgr made of it.
    ///
    /// `ready` says whether the definition is complete enough to run, `missing` is shown when
    /// no query can be tried, and `nothing` words an empty result: its text, and whether that
    /// is good news.
    fn preview_card(
        &mut self,
        ui: &mut Ui,
        kinds: &[OpKind],
        ready: bool,
        missing: &str,
        nothing: impl Fn(OpKind) -> (String, bool),
    ) {
        let palette = self.palette;
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            if kinds.is_empty() {
                ui.label(muted(missing));
                return;
            }
            if !kinds.contains(&self.settings_page.preview_kind) {
                self.settings_page.preview_kind = kinds[0];
            }
            ui.label(muted("Runs the command now, without saving. These commands only read; nothing is installed.").small());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if kinds.len() > 1 {
                    for kind in kinds {
                        ui.selectable_value(
                            &mut self.settings_page.preview_kind,
                            *kind,
                            kind.as_str(),
                        );
                    }
                }
                if self.settings_page.preview_kind == OpKind::Search {
                    ui.add(
                        TextEdit::singleline(&mut self.settings_page.preview_query)
                            .hint_text("search term")
                            .desired_width(180.0),
                    );
                }
                let running = self
                    .settings_page
                    .preview
                    .as_ref()
                    .is_some_and(|p| p.result.is_none());
                let ready = ready
                    && (self.settings_page.preview_kind != OpKind::Search
                        || !self.settings_page.preview_query.trim().is_empty());
                let run = ui.add_enabled_ui(ready && !running, |ui| {
                    widgets::primary(ui, &palette, &format!("{}  Run", icons::RUN))
                });
                if run.inner.clicked() {
                    self.actions.push(Action::Preview);
                }
                if running {
                    widgets::spinner(ui);
                }
            });
            let Some(Some(result)) = self
                .settings_page
                .preview
                .as_ref()
                .map(|p| p.result.as_ref())
            else {
                return;
            };
            ui.add_space(6.0);
            preview_result(ui, &palette, result, || {
                nothing(self.settings_page.preview_kind)
            });
        });
    }
}

/// What a trial run of a source read, or why it failed.
fn preview_result(
    ui: &mut Ui,
    palette: &Palette,
    result: &Result<Vec<Package>, Failure>,
    nothing: impl FnOnce() -> (String, bool),
) {
    match result {
        Ok(packages) if packages.is_empty() => {
            let (text, good) = nothing();
            let color = if good {
                palette.success
            } else {
                palette.warning
            };
            ui.label(RichText::new(text).color(rgb(color)));
        }
        Ok(packages) => {
            ui.label(
                RichText::new(format!(
                    "{} Read {}",
                    icons::OK,
                    plural(packages.len(), "package")
                ))
                .color(rgb(palette.success)),
            );
            Grid::new("preview_rows")
                .striped(true)
                .num_columns(3)
                .spacing(vec2(18.0, 4.0))
                .show(ui, |ui| {
                    ui.label(muted("name").small());
                    ui.label(muted("version").small());
                    ui.label(muted("description").small());
                    ui.end_row();
                    for package in packages.iter().take(8) {
                        ui.label(RichText::new(&package.name).semibold());
                        let version = match (&package.version, &package.new_version) {
                            (Some(old), Some(new)) => format!("{old} → {new}"),
                            (old, new) => old.clone().or_else(|| new.clone()).unwrap_or_default(),
                        };
                        ui.label(RichText::new(version).monospace());
                        ui.label(muted(package.description.clone().unwrap_or_default()));
                        ui.end_row();
                    }
                });
            if packages.len() > 8 {
                ui.label(muted(format!("…and {} more", packages.len() - 8)).small());
            }
        }
        Err(failure) => widgets::explanation(ui, palette, failure),
    }
}

/// Fits a source card: title, two lines of description, capabilities and two switches.
fn source_card_height(ui: &Ui) -> f32 {
    let body = ui.text_style_height(&TextStyle::Body);
    let small = ui.text_style_height(&TextStyle::Small);
    let row = ui.spacing().interact_size.y.max(body);
    let gap = ui.spacing().item_spacing.y;
    28.0 + body + 3.0 * small + 2.0 * row + 6.0 * gap + 14.0
}

fn source_card(
    ui: &mut Ui,
    palette: &Palette,
    manager: &dyn Manager,
    settings: &mut ManagerSettings,
    size: egui::Vec2,
) {
    let meta = manager.meta();
    let available = manager.is_available();
    let can_upgrade = manager.supports(OpKind::Upgrade);
    widgets::card(ui, palette, |ui| {
        ui.set_min_size(size - vec2(30.0, 30.0));
        ui.set_max_width(size.x - 30.0);
        ui.horizontal(|ui| {
            let name = RichText::new(&meta.name).semibold().size(15.0);
            ui.label(if available { name } else { name.weak() });
            widgets::badge(ui, meta.category.label(), rgb(palette.muted));
            if !available {
                widgets::badge(ui, "not installed", rgb(palette.warning));
            }
        });
        widgets::clamped(ui, muted(&meta.description).small(), 2);
        let abilities: Vec<&str> = manager.capabilities().into_iter().map(ability).collect();
        ui.add(
            Label::new(RichText::new(format!("Can {}", abilities.join(" · "))).small()).truncate(),
        )
        .on_hover_text(abilities.join(", "));
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            switch_row(
                ui,
                "Include in “Update everything”",
                available && settings.enabled && can_upgrade,
                &mut settings.upgrade,
            );
            switch_row(ui, "Show in upgr", available, &mut settings.enabled);
            widgets::divider(ui, palette);
        });
    });
}

/// A label with a switch at the far right.
fn switch_row(ui: &mut Ui, label: &str, enabled: bool, value: &mut bool) {
    ui.horizontal(|ui| {
        ui.add_enabled(enabled, Label::new(label));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(enabled, |ui| widgets::toggle(ui, value))
                .inner
                .on_hover_text(label);
        });
    });
}

/// What an operation lets the user do, in everyday words.
fn ability(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Search => "search",
        OpKind::Installed => "list",
        OpKind::Updates => "check",
        OpKind::Refresh => "refresh",
        OpKind::Upgrade => "update",
        OpKind::Install => "install",
        OpKind::Remove => "remove",
        OpKind::Clean => "clean up",
    }
}

/// The kinds of source the user can add, in the order the list groups them: what the New
/// menu calls them, and what they're for.
const KINDS: [(NewSource, &str, &str); 3] = [
    (
        NewSource::Commands,
        "Package manager",
        "Any tool with a command line: write the commands it runs, upgr does the rest",
    ),
    (
        NewSource::Repo,
        "Built from source",
        "Git repositories upgr pulls, builds and installs when they change",
    ),
    (
        NewSource::Release,
        "From releases",
        "Programs downloaded from GitHub, GitLab, Codeberg or Forgejo releases",
    ),
];

/// One choice in a drop-down menu, with a line of explanation under it.
fn menu_entry(ui: &mut Ui, title: &str, help: &str) -> bool {
    let mut job = egui::text::LayoutJob::default();
    RichText::new(title).semibold().append_to(
        &mut job,
        ui.style(),
        egui::FontSelection::Default,
        Align::Min,
    );
    RichText::new(format!("\n{help}"))
        .small()
        .color(ui.visuals().weak_text_color())
        .append_to(
            &mut job,
            ui.style(),
            egui::FontSelection::Default,
            Align::Min,
        );
    ui.add(egui::Button::new(job).frame(false).wrap()).clicked()
}

/// A group title in the list on the Custom sources tab.
fn list_heading(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(muted(text).small().medium());
    ui.add_space(2.0);
}

/// A selectable entry in a list of things being edited; returns whether it was clicked.
fn list_row(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    detail: &str,
    selected: bool,
    invalid: bool,
) -> bool {
    let height =
        ui.text_style_height(&TextStyle::Body) + ui.text_style_height(&TextStyle::Small) + 14.0;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let radius = ui.visuals().window_corner_radius;
    if selected {
        ui.painter()
            .rect_filled(rect, radius, rgb(palette.surface.mix(palette.accent, 0.22)));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, rgb(palette.surface));
    }
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(10.0, 5.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    if invalid {
        row.label(RichText::new(icons::WARNING).color(rgb(palette.warning)))
            .on_hover_text("Has a problem to fix before saving");
    }
    row.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.add(Label::new(RichText::new(name).semibold()).truncate());
        ui.add(Label::new(muted(detail).small()).truncate());
    });
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    response.clicked()
}

fn identity_fields(ui: &mut Ui, custom: &mut CustomManagerConfig) {
    let field = |ui: &mut Ui, label: &str, help: &str, value: &mut String, hint: &str| {
        form_row(ui, label, help, |ui| {
            ui.add(text_input(ui, value, TextStyle::Body).hint_text(hint));
        });
    };
    field(ui, "Name", "Shown in the app", &mut custom.name, "My tool");
    field(
        ui,
        "Id",
        "Lowercase; used in the config file and with -m",
        &mut custom.id,
        "mytool",
    );
    field(
        ui,
        "Description",
        "One line for newcomers",
        &mut custom.description,
        "What it installs, in a few words",
    );
    field(
        ui,
        "Requires",
        "Only offered when this program is installed",
        &mut custom.requires,
        "mytool",
    );
    form_row(
        ui,
        "Run as root",
        "Install, update and remove through sudo or pkexec",
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), input_height(ui)),
                Layout::left_to_right(Align::Center),
                |ui| widgets::toggle(ui, &mut custom.root).on_hover_text("Run as root"),
            );
        },
    );
}

/// A one-line form field.
fn text_row(ui: &mut Ui, label: &str, help: &str, value: &mut String, hint: &str, code: bool) {
    form_row(ui, label, help, |ui| {
        let style = if code {
            TextStyle::Monospace
        } else {
            TextStyle::Body
        };
        let mut input = text_input(ui, value, style).hint_text(hint);
        if code {
            input = input.code_editor();
        }
        ui.add(input);
    });
}

/// The directory picked in an open dialog: unset while it's open, `None` if cancelled.
type Picked = Arc<OnceLock<Option<PathBuf>>>;

/// A directory field with a button beside it that opens the system's directory picker
/// at `start`, or the nearest directory above it that exists.
fn dir_row(ui: &mut Ui, label: &str, help: &str, value: &mut String, hint: &str, start: &Path) {
    form_row(ui, label, help, |ui| {
        let id = ui.make_persistent_id(("dir_picker", label));
        let pending = ui.data(|data| data.get_temp::<Picked>(id));
        let picked = pending.as_ref().and_then(|picked| picked.get());
        if let Some(choice) = picked {
            if let Some(dir) = choice {
                *value = dir.to_string_lossy().into_owned();
            }
            ui.data_mut(|data| data.remove::<Picked>(id));
        }
        let open = pending.is_some() && picked.is_none();

        let height = input_height(ui);
        ui.horizontal(|ui| {
            let width = ui.available_width() - height - ui.spacing().item_spacing.x;
            ui.add(
                text_input(ui, value, TextStyle::Monospace)
                    .code_editor()
                    .hint_text(hint)
                    .desired_width(width),
            );
            let button = egui::Button::new(icons::DIRECTORY).min_size(vec2(height, height));
            if ui
                .add_enabled(!open, button)
                .on_hover_text("Choose a directory")
                .clicked()
            {
                let picked = pick_dir(ui.ctx(), start);
                ui.data_mut(|data| data.insert_temp(id, picked));
            }
        });
    });
}

/// Opens the system's directory picker and waits for it on another thread, so the
/// window keeps drawing meanwhile.
fn pick_dir(ctx: &egui::Context, start: &Path) -> Picked {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(dir) = start.ancestors().find(|dir| dir.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    // Asked for here rather than on the thread: macOS only opens dialogs from the main thread.
    let choice = dialog.pick_folder();
    let picked = Picked::default();
    let (slot, ctx) = (picked.clone(), ctx.clone());
    thread::spawn(move || {
        let dir = pollster::block_on(choice).map(|handle| handle.path().to_owned());
        slot.set(dir).expect("only this thread sets the choice");
        ctx.request_repaint();
    });
    picked
}

/// A shell snippet that may span a few lines.
fn snippet_row(ui: &mut Ui, label: &str, help: &str, value: &mut String, hint: &str) {
    form_row(ui, label, help, |ui| {
        ui.add(
            TextEdit::multiline(value)
                .code_editor()
                .desired_width(f32::INFINITY)
                .desired_rows(1)
                .margin(vec2(10.0, 7.0))
                .hint_text(RichText::new(hint).monospace()),
        );
    });
}

fn repo_fields(ui: &mut Ui, repo: &mut GitRepoConfig) {
    text_row(
        ui,
        "Name",
        &format!(
            "Used on the command line, as in upgr install -m {} <name>",
            git::ID
        ),
        &mut repo.name,
        "my-program",
        false,
    );
    text_row(
        ui,
        "Description",
        "One line for newcomers",
        &mut repo.description,
        "What it is, in a few words",
        false,
    );
    text_row(
        ui,
        "Clone from",
        "Where to get it. Not needed for a directory you already have.",
        &mut repo.url,
        "https://example.com/owner/project.git",
        true,
    );
    let default = git::default_root().join(if repo.name.is_empty() {
        "<name>"
    } else {
        repo.name.trim()
    });
    let start = repo.path();
    dir_row(
        ui,
        "Directory",
        "Leave empty to let upgr keep it. To adopt a checkout you already build by hand, \
         give its directory.",
        &mut repo.dir,
        &default.to_string_lossy(),
        &start,
    );
}

/// Picks what the repository follows; typing in a field selects its option.
fn follow_choice(ui: &mut Ui, repo: &mut GitRepoConfig) {
    let (upstream, branch, tags) = match repo.follow() {
        Follow::Upstream => (true, false, false),
        Follow::Branch(_) => (false, true, false),
        Follow::Tags(_) => (false, false, true),
    };
    if ui
        .radio(upstream, "The branch it's on, as it tracks its remote")
        .clicked()
    {
        repo.branch.clear();
        repo.tags.clear();
    }
    ui.horizontal(|ui| {
        if ui.radio(branch, "Branch").clicked() && repo.branch.trim().is_empty() {
            repo.tags.clear();
            repo.branch = "main".into();
        }
        let edit = ui.add(
            TextEdit::singleline(&mut repo.branch)
                .code_editor()
                .desired_width(200.0)
                .hint_text("main"),
        );
        if edit.changed() {
            repo.tags.clear();
        }
    });
    ui.horizontal(|ui| {
        if ui.radio(tags, "Newest tag matching").clicked() && repo.tags.trim().is_empty() {
            repo.branch.clear();
            repo.tags = "v*".into();
        }
        let edit = ui.add(
            TextEdit::singleline(&mut repo.tags)
                .code_editor()
                .desired_width(200.0)
                .hint_text("v*"),
        );
        if edit.changed() {
            repo.branch.clear();
        }
    });
    widgets::help(
        ui,
        "Tags are compared as versions, so v1.10 is newer than v1.9 and v2.0-rc1 comes \
         before v2.0.",
    );
}

/// The build and install steps; returns whether a suggestion was asked for.
fn steps_fields(ui: &mut Ui, repo: &mut GitRepoConfig) -> bool {
    snippet_row(ui, "Build", "Runs as you", &mut repo.build, "make");
    snippet_row(
        ui,
        "Install",
        "Puts the build where it belongs",
        &mut repo.install,
        "make install",
    );
    form_row(
        ui,
        "Install as root",
        "Runs install and uninstall through sudo or pkexec; building never needs it",
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), input_height(ui)),
                Layout::left_to_right(Align::Center),
                |ui| widgets::toggle(ui, &mut repo.root).on_hover_text("Install as root"),
            );
        },
    );
    snippet_row(
        ui,
        "Uninstall",
        "Runs before the directory is deleted when you remove it",
        &mut repo.uninstall,
        "make uninstall",
    );
    let mut suggest = false;
    form_row(ui, "", "", |ui| {
        if repo.path().is_dir() {
            suggest = ui
                .button(format!("{}  Suggest steps from its files", icons::HINT))
                .on_hover_text("Recognises Cargo, Meson, CMake, Autotools, Make, Go and Python")
                .clicked();
        } else {
            widgets::help(
                ui,
                "Once it's cloned, upgr can suggest steps from its files.",
            );
        }
    });
    suggest
}

fn release_source_fields(ui: &mut Ui, entry: &mut ReleaseConfig) {
    text_row(
        ui,
        "Name",
        &format!(
            "Used on the command line, as in upgr install -m {} <name>",
            release::ID
        ),
        &mut entry.name,
        "my-program",
        false,
    );
    text_row(
        ui,
        "Description",
        "One line for newcomers",
        &mut entry.description,
        "What it is, in a few words",
        false,
    );
    text_row(
        ui,
        "Project",
        "owner/name on GitHub, or the project's address on GitLab, Codeberg, Forgejo or Gitea",
        &mut entry.repo,
        "BurntSushi/ripgrep",
        true,
    );
    form_row(
        ui,
        "Forge",
        "Only needed for a forge on your own server",
        |ui| {
            let label = |forge: Option<Forge>| forge.map_or("Work it out", Forge::label);
            ComboBox::from_id_salt("release_forge")
                .width(240.0)
                .selected_text(label(entry.forge))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut entry.forge, None, label(None));
                    for forge in Forge::ALL {
                        ui.selectable_value(&mut entry.forge, Some(forge), label(Some(forge)));
                    }
                });
        },
    );
    form_row(
        ui,
        "Pre-releases",
        "Also take releases marked as pre-releases",
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), input_height(ui)),
                Layout::left_to_right(Align::Center),
                |ui| widgets::toggle(ui, &mut entry.prerelease).on_hover_text("Pre-releases"),
            );
        },
    );
}

fn release_download_fields(ui: &mut Ui, entry: &mut ReleaseConfig, index: usize) {
    text_row(
        ui,
        "File",
        "A pattern for the download's file name, with * and | between alternatives. \
         Left empty, upgr picks the download for this computer.",
        &mut entry.asset,
        "*linux*x86_64*.tar.gz",
        true,
    );
    let name = entry.name.trim().to_owned();
    form_row(
        ui,
        "Programs",
        "The files to install from it, separated by commas",
        |ui| {
            list_field(
                ui,
                ui.make_persistent_id(("release_bin", index)),
                &mut entry.bin,
                &name,
            );
        },
    );
    let dir = entry.bin_path();
    dir_row(
        ui,
        "Install into",
        "A directory on your PATH",
        &mut entry.bin_dir,
        &dir.to_string_lossy(),
        &dir,
    );
    form_row(
        ui,
        "Install as root",
        "For directories outside your home, such as /usr/local/bin",
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), input_height(ui)),
                Layout::left_to_right(Align::Center),
                |ui| widgets::toggle(ui, &mut entry.root).on_hover_text("Install as root"),
            );
        },
    );
}

/// Edits a list as comma-separated text, keeping the text as typed while it means the same list.
fn list_field(ui: &mut Ui, id: egui::Id, values: &mut Vec<String>, hint: &str) {
    let split = |text: &str| -> Vec<String> {
        text.split([',', ' '])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let mut text = ui
        .data(|data| data.get_temp::<String>(id))
        .filter(|text| split(text) == *values)
        .unwrap_or_else(|| values.join(", "));
    let edit = text_input(ui, &mut text, TextStyle::Monospace)
        .code_editor()
        .hint_text(RichText::new(hint).monospace());
    if ui.add(edit).changed() {
        *values = split(&text);
    }
    ui.data_mut(|data| data.insert_temp(id, text));
}

/// What a repository follows, in a few words.
fn follow_label(follow: Follow<'_>) -> String {
    match follow {
        Follow::Upstream => "follows its branch".to_owned(),
        Follow::Branch(branch) => format!("follows {branch}"),
        Follow::Tags(pattern) => format!("newest tag {pattern}"),
    }
}

/// Width of the label column in editor forms.
const LABEL_WIDTH: f32 = 130.0;

/// Gap between a form label and its control, and between form rows.
const FORM_GAP: f32 = 12.0;

/// Height every form input shares, so labels line up with them.
fn input_height(ui: &Ui) -> f32 {
    let body = ui.text_style_height(&TextStyle::Body);
    let mono = ui.text_style_height(&TextStyle::Monospace);
    body.max(mono) + 14.0
}

/// A full-width single-line input of [`input_height`], its text centred vertically.
fn text_input<'t>(ui: &Ui, value: &'t mut String, style: TextStyle) -> TextEdit<'t> {
    let height = input_height(ui);
    let pad = (height - ui.text_style_height(&style)) / 2.0;
    TextEdit::singleline(value)
        .font(style)
        .desired_width(f32::INFINITY)
        .margin(vec2(10.0, pad))
        .min_size(vec2(0.0, height))
        .align(egui::Align2::LEFT_CENTER)
}

/// One form row: the label centred on the control, with any help text under the control.
fn form_row(ui: &mut Ui, label: &str, help: &str, control: impl FnOnce(&mut Ui)) {
    let height = input_height(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = FORM_GAP;
        ui.allocate_ui_with_layout(
            vec2(LABEL_WIDTH, height),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_size(vec2(LABEL_WIDTH, height));
                ui.add(Label::new(RichText::new(label).medium()).truncate());
            },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            control(ui);
            if !help.is_empty() {
                widgets::help(ui, help);
            }
        });
    });
}

/// `text` with its first letter in upper case, for labels named after config keys.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A placeholder showing what a command typically looks like.
fn example_command(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Search => "tool search {query}",
        OpKind::Installed => "tool list",
        OpKind::Updates => "tool outdated",
        OpKind::Refresh => "tool update",
        OpKind::Upgrade => "tool upgrade",
        OpKind::Install => "tool install {packages}",
        OpKind::Remove => "tool uninstall {packages}",
        OpKind::Clean => "tool cleanup",
    }
}

/// Edits one template or pattern; clearing the text removes the entry, so untouched maps stay equal.
fn template_field(ui: &mut Ui, map: &mut BTreeMap<OpKind, String>, kind: OpKind, hint: &str) {
    let mut text = map.get(&kind).cloned().unwrap_or_default();
    let edit = text_input(ui, &mut text, TextStyle::Monospace)
        .code_editor()
        .hint_text(RichText::new(hint).monospace());
    if ui.add(edit).changed() {
        if text.is_empty() {
            map.remove(&kind);
        } else {
            map.insert(kind, text);
        }
    }
}

/// A drop-down picking one of `options`.
fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[T],
    label: impl Fn(T) -> &'static str,
) {
    ComboBox::from_id_salt(id)
        .width(240.0)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, *option, label(*option));
            }
        });
}

/// A color button for an optional override, with a reset button when it is set.
fn color_slot(ui: &mut Ui, value: &mut Option<Color>, fallback: Color) {
    let mut rgb_value = value.unwrap_or(fallback).0;
    if value.is_some() && ui.small_button("Reset").clicked() {
        *value = None;
    }
    if ui.color_edit_button_srgb(&mut rgb_value).changed() {
        *value = Some(Color(rgb_value));
    }
}

/// A clickable preview of a preset.
pub(in crate::gui) fn swatch(ui: &mut Ui, preset: Preset, selected: bool) -> egui::Response {
    let p = preset.palette();
    let (rect, response) = ui.allocate_exact_size(vec2(150.0, 84.0), Sense::click());
    let radius = ui.visuals().widgets.noninteractive.corner_radius;
    let painter = ui.painter();
    painter.rect_filled(rect, radius, rgb(p.background));
    let bar = egui::Rect::from_min_size(rect.min, vec2(34.0, rect.height()));
    painter.rect_filled(bar, radius, rgb(p.surface));
    for i in 0..3 {
        let y = rect.top() + 14.0 + i as f32 * 10.0;
        painter.hline(
            (rect.left() + 8.0)..=(rect.left() + 26.0),
            y,
            Stroke::new(3.0, rgb(if i == 0 { p.accent } else { p.border })),
        );
    }
    let card = egui::Rect::from_min_size(rect.min + vec2(44.0, 12.0), vec2(94.0, 30.0));
    painter.rect_filled(card, 4.0, rgb(p.surface));
    painter.circle_filled(card.right_center() - vec2(12.0, 0.0), 6.0, rgb(p.accent));
    painter.hline(
        (card.left() + 8.0)..=(card.left() + 50.0),
        card.center().y,
        Stroke::new(3.0, rgb(p.text).gamma_multiply(0.6)),
    );
    painter.text(
        rect.left_bottom() + vec2(44.0, -16.0),
        egui::Align2::LEFT_CENTER,
        preset.label(),
        egui::FontId::proportional(13.0),
        rgb(p.text),
    );
    let stroke = if selected {
        Stroke::new(
            2.5,
            ui.visuals()
                .selection
                .bg_fill
                .lerp_to_gamma(Color32::WHITE, 0.2),
        )
    } else if response.hovered() {
        Stroke::new(1.5, rgb(p.accent))
    } else {
        Stroke::new(1.0, rgb(p.border))
    };
    painter.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, preset.label())
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_has_wording() {
        for kind in OpKind::ALL {
            assert_ne!(ability(kind), "");
            assert_ne!(example_command(kind), "");
        }
    }
}
