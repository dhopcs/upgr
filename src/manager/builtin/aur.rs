//! The Arch User Repository through an AUR helper.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Supported helpers, in order of preference. Both share pacman's flag syntax.
const HELPERS: [&str; 2] = ["paru", "yay"];

/// AUR packages via `paru` or `yay`.
pub(crate) struct Aur {
    meta: Meta,
    helper: Option<&'static str>,
}

impl Aur {
    pub(crate) fn detect() -> Self {
        Self::new(HELPERS.into_iter().find(|helper| which(helper).is_some()))
    }

    pub(crate) fn new(helper: Option<&'static str>) -> Self {
        let name = helper.map_or_else(|| "AUR".to_owned(), |helper| format!("AUR ({helper})"));
        Self {
            meta: Meta::new(
                "aur",
                name,
                "Community-made packages for Arch, built on your computer from shared recipes",
                Category::System,
            ),
            helper,
        }
    }

    /// Flags that let the helper run unattended: it escalates on its own, so it
    /// must use the same tool as everything else and must not wait for a review.
    fn unattended(&self, spec: CommandSpec, opts: &Options) -> CommandSpec {
        let foreign_escalator = opts.escalator.as_deref().filter(|e| *e != "sudo");
        let spec = match foreign_escalator {
            Some(escalator) => spec.args(["--sudo", escalator]),
            None => spec,
        };
        let spec = spec.arg_if(opts.assume_yes, "--noconfirm");
        spec.arg_if(
            opts.assume_yes && self.helper == Some("paru"),
            "--skipreview",
        )
    }
}

impl Manager for Aur {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.helper.is_some()
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let helper = CommandSpec::new(self.helper.unwrap_or(HELPERS[0]));
        let spec = match op {
            Operation::Search(query) => helper.args(["-Ss", "--aur", query]),
            Operation::Installed => CommandSpec::new("pacman").arg("-Qm"),
            Operation::Updates => helper.args(["-Qu", "--aur"]),
            Operation::Upgrade => self.unattended(helper.args(["-Su", "--aur"]), opts),
            Operation::Install(packages) => self
                .unattended(helper.args(["-S", "--aur"]), opts)
                .args(packages),
            Operation::Remove(packages) => CommandSpec::new("pacman")
                .arg("-Rns")
                .arg_if(opts.assume_yes, "--noconfirm")
                .args(packages)
                .root(),
            Operation::Refresh | Operation::Clean => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::pacman(kind, stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn helper_runs_unprivileged() {
        let aur = Aur::new(Some("paru"));
        assert_eq!(render(&aur, &Operation::Upgrade, false), ["paru -Su --aur"]);
        assert_eq!(
            render(&aur, &Operation::Install(pkgs(&["paru-bin"])), true),
            ["paru -S --aur --noconfirm --skipreview paru-bin"]
        );
        assert_eq!(
            render(&Aur::new(Some("yay")), &Operation::Upgrade, true),
            ["yay -Su --aur --noconfirm"]
        );
    }

    #[test]
    fn passes_graphical_escalator() {
        let aur = Aur::new(Some("paru"));
        let opts = Options {
            assume_yes: true,
            escalator: Some("pkexec".into()),
        };
        let specs = aur.commands(&Operation::Upgrade, &opts).unwrap();
        assert_eq!(
            specs[0].to_string(),
            "paru -Su --aur --sudo pkexec --noconfirm --skipreview"
        );
        let sudo = Options {
            escalator: Some("sudo".into()),
            ..opts
        };
        let specs = aur.commands(&Operation::Upgrade, &sudo).unwrap();
        assert!(!specs[0].args.contains(&"--sudo".to_owned()));
    }

    #[test]
    fn availability_follows_helper() {
        assert!(!Aur::new(None).is_available());
        assert_eq!(Aur::new(Some("yay")).meta().name, "AUR (yay)");
        let updates = Aur::new(Some("paru")).parse(
            OpKind::Updates,
            "ida-free 8.4.240527-2 -> 9.5.0-1\njdk21-graalvm-ee-bin 21.0.10-1 -> 21.0.12+7.1-1\n",
        );
        assert_eq!(updates.len(), 2);
    }
}
