//! The set of managers known to upgr.

use std::sync::Arc;

use super::builtin;
use super::custom::{CustomManager, CustomManagerConfig};
use super::git::{GitRepoConfig, GitSource};
use super::release::{ReleaseConfig, ReleaseSource};
use super::{CommandSpec, Manager, Meta, OpKind, Operation, Options, Package};

/// Built-in and custom managers, in display order.
#[derive(Clone, Default)]
pub struct Registry {
    managers: Vec<Arc<dyn Manager>>,
}

impl Registry {
    /// Detects built-in managers and adds the custom ones from `custom`.
    pub fn detect(custom: &[CustomManagerConfig]) -> Result<Self, String> {
        Self::new(builtin::detect(), custom)
    }

    /// Combines `builtins` with `custom` definitions.
    ///
    /// A custom manager whose id matches a built-in replaces it in place.
    pub fn new(
        builtins: Vec<Arc<dyn Manager>>,
        custom: &[CustomManagerConfig],
    ) -> Result<Self, String> {
        let mut managers: Vec<Arc<dyn Manager>> = builtins.into_iter().map(Probed::wrap).collect();
        for config in custom {
            let manager = Probed::wrap(Arc::new(CustomManager::new(config.clone())?));
            match managers.iter_mut().find(|m| m.meta().id == config.id) {
                Some(slot) => *slot = manager,
                None => managers.push(manager),
            }
        }
        Ok(Self { managers })
    }

    /// Adds the source made of `repos`, if there are any.
    pub fn with_git(mut self, repos: &[GitRepoConfig]) -> Result<Self, String> {
        if !repos.is_empty() {
            let git = Arc::new(GitSource::new(repos.to_vec())?);
            self.managers.push(Probed::wrap(git));
        }
        Ok(self)
    }

    /// Adds the source made of `releases`, if there are any.
    pub fn with_releases(mut self, releases: &[ReleaseConfig]) -> Result<Self, String> {
        if !releases.is_empty() {
            let source = Arc::new(ReleaseSource::new(releases.to_vec())?);
            self.managers.push(Probed::wrap(source));
        }
        Ok(self)
    }

    /// Every manager, available or not.
    pub fn all(&self) -> &[Arc<dyn Manager>] {
        &self.managers
    }

    /// The manager with the given id.
    pub fn get(&self, id: &str) -> Option<&Arc<dyn Manager>> {
        self.managers.iter().find(|m| m.meta().id == id)
    }
}

/// A manager whose capabilities were worked out once, up front.
///
/// [`Manager::supports`] builds commands just to see whether any come back,
/// and the GUI asks it for every source on every frame.
struct Probed {
    inner: Arc<dyn Manager>,
    kinds: Vec<OpKind>,
    upgrade_needs_root: bool,
}

impl Probed {
    fn wrap(inner: Arc<dyn Manager>) -> Arc<dyn Manager> {
        Arc::new(Self {
            kinds: inner.capabilities(),
            upgrade_needs_root: inner.upgrade_needs_root(),
            inner,
        })
    }
}

impl Manager for Probed {
    fn meta(&self) -> &Meta {
        self.inner.meta()
    }

    fn is_available(&self) -> bool {
        self.inner.is_available()
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        self.inner.commands(op, opts)
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        self.inner.parse(kind, stdout)
    }

    fn supports(&self, kind: OpKind) -> bool {
        self.kinds.contains(&kind)
    }

    fn capabilities(&self) -> Vec<OpKind> {
        self.kinds.clone()
    }

    fn upgrade_needs_root(&self) -> bool {
        self.upgrade_needs_root
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::manager::{Category, OpKind};

    fn custom(id: &str) -> CustomManagerConfig {
        CustomManagerConfig {
            id: id.into(),
            commands: BTreeMap::from([(OpKind::Upgrade, "true".into())]),
            ..CustomManagerConfig::default()
        }
    }

    #[test]
    fn custom_overrides_builtin_in_place() {
        let registry = Registry::detect(&[custom("cargo"), custom("mine")]).unwrap();
        let builtin_count = builtin::detect().len();
        assert_eq!(registry.all().len(), builtin_count + 1);
        let cargo = registry.get("cargo").unwrap();
        assert_eq!(cargo.meta().category, Category::Custom);
        assert_eq!(
            registry.all().last().map(|m| m.meta().id.as_str()),
            Some("mine")
        );
    }

    #[test]
    fn git_repositories_form_one_source() {
        let repo = |name: &str| GitRepoConfig {
            name: name.into(),
            url: format!("https://example.com/{name}.git"),
            ..GitRepoConfig::default()
        };
        let none = Registry::new(Vec::new(), &[]).and_then(|r| r.with_git(&[]));
        assert!(none.unwrap().all().is_empty());
        let registry = Registry::new(Vec::new(), &[custom("mine")])
            .and_then(|r| r.with_git(&[repo("a"), repo("b")]))
            .unwrap();
        let ids: Vec<_> = registry.all().iter().map(|m| m.meta().id.clone()).collect();
        assert_eq!(ids, ["mine", "git"]);
        assert!(
            Registry::default()
                .with_git(&[repo("a"), repo("a")])
                .is_err()
        );
    }

    #[test]
    fn reports_invalid_custom() {
        assert!(Registry::new(Vec::new(), &[custom("NOPE")]).is_err());
    }
}
