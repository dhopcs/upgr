//! One module per page; each adds a drawing method to [`App`](super::App).

mod activity;
mod automations;
mod chrome;
mod overview;
mod packages;
mod settings;
mod setup;

pub(super) use setup::SetupStep;
