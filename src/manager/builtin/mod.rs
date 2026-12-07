//! Managers that ship with upgr.
//!
//! To add one, create a module implementing [`Manager`] and list it in [`detect`].
//! Every module builds everywhere, so its tests run everywhere; `detect` only
//! offers the ones that belong on the current system.

mod apk;
mod apt;
mod aur;
mod brew;
mod cargo;
mod choco;
mod container;
mod dnf;
mod flatpak;
mod macports;
mod mas;
mod npm;
mod pacman;
mod pipx;
mod rustup;
mod scoop;
mod snap;
mod softwareupdate;
mod uv;
mod winget;
mod xbps;
mod zypper;

use std::sync::Arc;

use super::{CommandSpec, Manager};

/// Lists installed RPM packages as `name<TAB>version-release`, for DNF and zypper.
fn rpm_installed() -> CommandSpec {
    CommandSpec::new("rpm").args(["-qa", "--qf", "%{NAME}\\t%{VERSION}-%{RELEASE}\\n"])
}

/// Every built-in manager for this system, with availability detected from `PATH`.
pub(crate) fn detect() -> Vec<Arc<dyn Manager>> {
    let mut managers: Vec<Arc<dyn Manager>> = Vec::new();
    if cfg!(windows) {
        managers.push(Arc::new(winget::Winget::detect()));
        managers.push(Arc::new(scoop::Scoop::detect()));
        managers.push(Arc::new(choco::Choco::detect()));
    } else if cfg!(target_os = "macos") {
        managers.push(Arc::new(softwareupdate::SoftwareUpdate::detect()));
        managers.push(Arc::new(mas::Mas::detect()));
        managers.push(Arc::new(brew::Brew::detect()));
        managers.push(Arc::new(macports::MacPorts::detect()));
    } else {
        managers.extend([
            Arc::new(pacman::Pacman::detect()) as Arc<dyn Manager>,
            Arc::new(aur::Aur::detect()),
            Arc::new(apt::Apt::detect()),
            Arc::new(dnf::Dnf::detect()),
            Arc::new(zypper::Zypper::detect()),
            Arc::new(apk::Apk::detect()),
            Arc::new(xbps::Xbps::detect()),
            Arc::new(flatpak::Flatpak::detect()),
            Arc::new(snap::Snap::detect()),
        ]);
    }
    managers.extend([
        Arc::new(container::Container::docker()) as Arc<dyn Manager>,
        Arc::new(container::Container::podman()),
        Arc::new(cargo::Cargo::detect()),
        Arc::new(pipx::Pipx::detect()),
        Arc::new(uv::Uv::detect()),
        Arc::new(npm::Npm::detect()),
        Arc::new(rustup::Rustup::detect()),
    ]);
    if !cfg!(any(windows, target_os = "macos")) {
        managers.push(Arc::new(brew::Brew::detect()));
    }
    managers
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::manager::OpKind;

    #[test]
    fn ids_are_unique_and_every_manager_can_upgrade_or_list() {
        let managers = detect();
        let ids: HashSet<_> = managers.iter().map(|m| m.meta().id.clone()).collect();
        assert_eq!(ids.len(), managers.len());
        for manager in &managers {
            assert!(
                manager.supports(OpKind::Installed),
                "{} cannot list packages",
                manager.meta().id
            );
        }
    }
}
