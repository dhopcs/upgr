//! The scripted demos. Each is a few seconds of someone using upgr.
//!
//! Widgets are found by their accessible labels; when one is missing the
//! error lists every label on screen. `probe` dumps them for every page.

use anyhow::Result;
use egui::Key;
use egui_kittest::kittest::Queryable;

use crate::director::{Director, Find, at};

type Scene = fn(&mut Director<'_>) -> Result<()>;

pub const ALL: &[(&str, &str, Scene)] = &[
    (
        "upgrade",
        "Open the app, see 15 updates, update everything",
        upgrade,
    ),
    (
        "discover",
        "Search every source for firefox and install it with pacman",
        discover,
    ),
    (
        "probe",
        "Stills of every page and their widget labels (for writing scenes)",
        probe,
    ),
];

/// Waits for the start-up update check to finish.
fn loaded(d: &mut Director<'_>) -> Result<()> {
    d.wait_for(Find::Contains("updates available"), 6.0)
}

fn sidebar(page: &'static str) -> Find<'static> {
    Find::Contains(page)
}

fn upgrade(d: &mut Director<'_>) -> Result<()> {
    let rest = at(&d.h, 0.62, 0.62);
    d.place_pointer(rest);
    loaded(d)?;
    d.hold(0.9)?;
    d.click_on(Find::Contains("Update everything"))?;
    d.hold(0.7)?;
    d.click_on(Find::Last("Update"))?;
    d.hold(0.3)?;
    d.click_on(sidebar("Activity"))?;
    d.move_to(at(&d.h, 0.8, 0.8))?;
    d.wait_until("the update to finish", 12.0, |h| {
        h.query_all_by_label_contains(" finished").next().is_some()
    })?;
    d.hold(1.4)?;
    d.still("done")?;
    Ok(())
}

fn discover(d: &mut Director<'_>) -> Result<()> {
    d.place_pointer(at(&d.h, 0.3, 0.45));
    d.hold(0.3)?;
    d.click_on(sidebar("Discover"))?;
    d.hold(0.3)?;
    let search = d.rect(Find::Label("Search"))?;
    d.move_to(egui::pos2(search.left() - 260.0, search.center().y))?;
    d.click()?;
    d.type_text("firefox", 0.07)?;
    d.hold(0.2)?;
    d.key(Key::Enter)?;
    d.wait_for(Find::Label("firefox"), 5.0)?;
    d.hold(0.9)?;
    d.still("results")?;
    d.click_on(Find::InRow("Install", "firefox"))?;
    d.hold(0.7)?;
    d.click_on(Find::Last("Install"))?;
    d.wait_until("the install to finish", 8.0, |h| {
        h.query_all_by_label_contains(" finished").next().is_some()
    })?;
    d.hold(1.5)?;
    d.still("installed")?;
    Ok(())
}

const PAGES: [&str; 7] = [
    "Overview",
    "Updates",
    "Discover",
    "Installed",
    "Activity",
    "Automations",
    "Settings",
];

fn probe(d: &mut Director<'_>) -> Result<()> {
    loaded(d)?;
    for page in PAGES {
        d.click_on(sidebar(page))?;
        d.hold(0.4)?;
        d.still(&page.to_lowercase())?;
        eprintln!("--- {page}\n{}", d.tree());
    }
    Ok(())
}
