//! Working out which package a name refers to, and which source it comes from.
//!
//! `upgr install firefox` doesn't say where firefox should come from, and the
//! name may not even be what the source calls it (Flatpak knows it as
//! `org.mozilla.firefox`). Every source is asked, the packages whose name
//! matches are kept, and they are ranked by the sources the user prefers.

use std::sync::Arc;

use crate::config::Install;
use crate::engine::QueryResult;
use crate::manager::{Category, Manager, Package};

/// How closely a package name matches what was typed, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Match {
    /// Found by the source's search, but not by name (usually the description).
    Related,
    /// The name contains the query.
    Contains,
    /// The name starts with the query.
    Prefix,
    /// The package's short name is the query: `org.mozilla.firefox` or
    /// `docker.io/library/nginx:latest` for `firefox` and `nginx`.
    Alias,
    /// The name is the query, ignoring case.
    Exact,
}

impl Match {
    /// Whether the package is very likely the one that was meant.
    pub(crate) fn is_name(self) -> bool {
        self >= Self::Alias
    }
}

/// Scores `name` against `query`.
pub(crate) fn score(query: &str, name: &str) -> Match {
    let query = query.trim().to_lowercase();
    let name = name.to_lowercase();
    let short = short_name(&name);
    if name == query {
        Match::Exact
    } else if short == query {
        Match::Alias
    } else if name.starts_with(&query) || short.starts_with(&query) {
        Match::Prefix
    } else if name.contains(&query) {
        Match::Contains
    } else {
        Match::Related
    }
}

/// The part of a name people type: no registry, tag or reverse-DNS prefix.
fn short_name(name: &str) -> &str {
    // Only a registry host or Docker's `library/` is dropped from an image:
    // `someone/nginx` is someone else's nginx, not nginx.
    let mut rest = name;
    while let Some((head, tail)) = rest.split_once('/') {
        if head == "library" || head.contains('.') || head.contains(':') {
            rest = tail;
        } else {
            break;
        }
    }
    let untagged = rest.split(':').next().unwrap_or(rest);
    if !untagged.contains('/') && untagged.split('.').count() >= 3 {
        untagged.rsplit('.').next().unwrap_or(untagged)
    } else {
        untagged
    }
}

/// A package one source offers for a name.
#[derive(Clone)]
pub(crate) struct Candidate {
    /// The source it comes from.
    pub manager: Arc<dyn Manager>,
    /// The package, as the source reported it.
    pub package: Package,
    /// How well its name matches what was asked for.
    pub matched: Match,
}

impl Candidate {
    /// The source's id, as written in the config and on the command line.
    pub(crate) fn source(&self) -> &str {
        &self.manager.meta().id
    }
}

/// The best-named package from each source that has one, preferred sources first.
pub(crate) fn candidates(
    query: &str,
    results: &[QueryResult],
    install: &Install,
) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = results
        .iter()
        .filter_map(|(manager, result)| {
            let best = result
                .as_ref()
                .ok()?
                .iter()
                .map(|package| (score(query, &package.name), package))
                .filter(|(matched, _)| matched.is_name())
                .max_by_key(|(matched, _)| *matched)?;
            Some(Candidate {
                manager: Arc::clone(manager),
                package: best.1.clone(),
                matched: best.0,
            })
        })
        .collect();
    found.sort_by_key(|c| (install.rank(c.source()), is_broad(c, install)));
    found
}

/// Whether a candidate comes from a source with a package for nearly every
/// word: language registries and container images. The user's preferred
/// sources never count as broad.
fn is_broad(candidate: &Candidate, install: &Install) -> bool {
    !install.prefers(candidate.source())
        && matches!(
            candidate.manager.meta().category,
            Category::Dev | Category::Containers
        )
}

/// Drops broad candidates when any other source has the name.
///
/// `upgr install firefox` should offer the system's and Flathub's firefox,
/// not also an npm package and a stranger's container image of that name.
pub(crate) fn first_tier(mut candidates: Vec<Candidate>, install: &Install) -> Vec<Candidate> {
    if candidates.iter().any(|c| !is_broad(c, install)) {
        candidates.retain(|c| !is_broad(c, install));
    }
    candidates
}

/// Every result, best match first, then by preferred source; at most `limit`.
pub(crate) fn suggestions(
    query: &str,
    results: &[QueryResult],
    install: &Install,
    limit: usize,
) -> Vec<Candidate> {
    let mut all: Vec<Candidate> = results
        .iter()
        .filter_map(|(manager, result)| Some((manager, result.as_ref().ok()?)))
        .flat_map(|(manager, list)| {
            list.iter().map(|package| Candidate {
                manager: Arc::clone(manager),
                package: package.clone(),
                matched: score(query, &package.name),
            })
        })
        .collect();
    all.sort_by_key(|c| {
        (
            std::cmp::Reverse(c.matched),
            install.rank(c.source()),
            is_broad(c, install),
            c.package.name.len(),
        )
    });
    all.truncate(limit);
    all
}

/// Orders a source's results by how well they match `query`, keeping ties in place.
pub(crate) fn sort_by_relevance(query: &str, packages: &mut [Package]) {
    packages.sort_by_key(|p| std::cmp::Reverse(score(query, &p.name)));
}

/// How a source was picked among several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Only one source has it.
    Only,
    /// The config prefers the first candidate.
    Preferred,
    /// Nothing settles it: the user should choose.
    Ask,
}

/// Whether `candidates` (as ordered by [`candidates`]) can be settled without asking.
pub(crate) fn decide(candidates: &[Candidate], install: &Install) -> Decision {
    match candidates {
        [_] => Decision::Only,
        [first, ..] if !install.always_ask && install.prefers(first.source()) => {
            Decision::Preferred
        }
        _ => Decision::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;
    use crate::manager::custom::{CustomManager, CustomManagerConfig};
    use crate::manager::{CommandSpec, Meta, OpKind, Operation, Options};

    /// A source of the given category, from its id: ids starting with `dev-`
    /// are language registries.
    fn source(id: &str) -> Arc<dyn Manager> {
        let manager = CustomManager::new(CustomManagerConfig {
            id: id.into(),
            ..CustomManagerConfig::default()
        })
        .unwrap();
        if id.starts_with("dev-") {
            let meta = Meta::new(id, id, "", Category::Dev);
            Arc::new(Dev(manager, meta))
        } else {
            Arc::new(manager)
        }
    }

    /// A custom manager that reports itself as a language registry.
    struct Dev(CustomManager, Meta);

    impl Manager for Dev {
        fn meta(&self) -> &Meta {
            &self.1
        }
        fn is_available(&self) -> bool {
            true
        }
        fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
            self.0.commands(op, opts)
        }
        fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
            self.0.parse(kind, stdout)
        }
    }

    fn results(sources: &[(&str, &[&str])]) -> Vec<QueryResult> {
        sources
            .iter()
            .map(|(id, names)| {
                let list = names.iter().map(|n| Package::named(*n)).collect();
                (source(id), Ok(list))
            })
            .collect()
    }

    fn prefer(ids: &[&str]) -> Install {
        Install {
            prefer: ids.iter().map(ToString::to_string).collect(),
            always_ask: false,
        }
    }

    #[test]
    fn scores_names() {
        assert_eq!(score("firefox", "Firefox"), Match::Exact);
        assert_eq!(score("firefox", "org.mozilla.firefox"), Match::Alias);
        assert_eq!(
            score("nginx", "docker.io/library/nginx:latest"),
            Match::Alias
        );
        assert_eq!(score("firefox", "firefox-esr"), Match::Prefix);
        assert_eq!(score("fox", "firefox"), Match::Contains);
        assert_eq!(score("browser", "firefox"), Match::Related);
        assert_eq!(
            score("12", "python3.12"),
            Match::Contains,
            "two dots aren't a reverse-DNS id"
        );
        assert!(Match::Alias.is_name() && !Match::Prefix.is_name());
    }

    #[test]
    fn finds_one_candidate_per_source_in_preferred_order() {
        let found = results(&[
            ("pacman", &["firefox-esr", "firefox"]),
            ("aur", &["firefox-nightly"]),
            ("flatpak", &["org.mozilla.firefox"]),
        ]);
        let list = candidates("firefox", &found, &prefer(&["flatpak"]));
        let picked: Vec<_> = list.iter().map(|c| c.package.name.as_str()).collect();
        assert_eq!(picked, ["org.mozilla.firefox", "firefox"]);
        assert_eq!(decide(&list, &prefer(&["flatpak"])), Decision::Preferred);
        assert_eq!(decide(&list, &prefer(&[])), Decision::Ask);
        assert_eq!(decide(&list[..1], &prefer(&[])), Decision::Only);
        let always = Install {
            always_ask: true,
            ..prefer(&["flatpak"])
        };
        assert_eq!(decide(&list, &always), Decision::Ask);
    }

    #[test]
    fn registries_only_count_when_nothing_else_has_it() {
        let found = results(&[("dev-npm", &["firefox"]), ("pacman", &["firefox"])]);
        let list = candidates("firefox", &found, &prefer(&[]));
        assert_eq!(list[0].source(), "pacman", "broad sources sort last");
        let tier: Vec<_> = first_tier(list, &prefer(&[]))
            .iter()
            .map(|c| c.source().to_owned())
            .collect();
        assert_eq!(tier, ["pacman"]);

        let preferred = prefer(&["dev-npm"]);
        let list = first_tier(candidates("firefox", &found, &preferred), &preferred);
        assert_eq!(list.len(), 2, "a preferred registry is a first-tier source");
        assert_eq!(list[0].source(), "dev-npm");

        let only_npm = results(&[("dev-npm", &["leftpad"]), ("pacman", &[])]);
        let list = first_tier(candidates("leftpad", &only_npm, &prefer(&[])), &prefer(&[]));
        assert_eq!(list.len(), 1, "falls back to registries");
    }

    #[test]
    fn failed_sources_are_skipped() {
        let mut found = results(&[("pacman", &["htop"])]);
        found.push((source("broken"), Err(Error::Cancelled)));
        assert_eq!(candidates("htop", &found, &prefer(&[])).len(), 1);
    }

    #[test]
    fn suggestions_rank_by_match_then_preference() {
        let found = results(&[
            ("pacman", &["chromium", "firefox-developer-edition"]),
            (
                "flatpak",
                &["io.gitlab.librewolf-community", "org.mozilla.firefox"],
            ),
        ]);
        let list = suggestions("firef", &found, &prefer(&["flatpak"]), 3);
        let picked: Vec<_> = list.iter().map(|c| c.package.name.as_str()).collect();
        assert_eq!(
            picked,
            [
                "org.mozilla.firefox",
                "firefox-developer-edition",
                "io.gitlab.librewolf-community"
            ]
        );
    }

    #[test]
    fn sorts_results_by_relevance() {
        let mut list = vec![
            Package::named("python-ripgrep"),
            Package::named("ripgrep-all"),
            Package::named("ripgrep"),
        ];
        sort_by_relevance("ripgrep", &mut list);
        assert_eq!(list[0].name, "ripgrep");
        assert_eq!(list[1].name, "ripgrep-all");
    }
}
