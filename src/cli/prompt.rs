//! Questions asked in the terminal.

use std::io::{self, BufRead, IsTerminal, Write as _};

use anstream::{eprint, eprintln};

use super::output::{ACCENT, BOLD, DIM, GOOD, fit, pad, width};
use crate::resolve::Candidate;

/// Whether there is someone at a terminal to answer questions.
pub(crate) fn interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// What was picked from a [`menu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    /// The candidate at this index.
    One(usize),
    /// Every candidate (only offered when asked for).
    All,
    /// None of them; carry on with the rest.
    Skip,
    /// Stop altogether.
    Quit,
}

/// Lists `candidates` as a numbered menu and asks for one.
///
/// Enter takes `default`, or skips when there is none. Besides a number, a
/// source id (`flatpak`) picks that source's candidate.
pub(crate) fn menu(
    title: &str,
    question: &str,
    candidates: &[Candidate],
    default: Option<usize>,
    offer_all: bool,
) -> Pick {
    eprintln!("{ACCENT}::{ACCENT:#} {title}\n");
    print_candidates(candidates, default);
    let count = candidates.len();
    let mut keys = vec![format!("1-{count}")];
    keys.push(match default {
        Some(index) => format!("Enter={}", index + 1),
        None => "Enter=skip".to_owned(),
    });
    if offer_all {
        keys.push("a=all".to_owned());
    }
    keys.push("q=quit".to_owned());
    loop {
        eprint!(
            "\n{ACCENT}::{ACCENT:#} {BOLD}{question}{BOLD:#} {DIM}[{}]{DIM:#} ",
            keys.join(", ")
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 {
            eprintln!();
            return Pick::Quit;
        }
        match answer(line.trim(), candidates, default, offer_all) {
            Some(pick) => return pick,
            None => eprint!("{DIM}  Type a number from 1 to {count}, or q to quit.{DIM:#}"),
        }
    }
}

/// Interprets one line typed at a [`menu`].
fn answer(
    input: &str,
    candidates: &[Candidate],
    default: Option<usize>,
    offer_all: bool,
) -> Option<Pick> {
    let input = input.to_lowercase();
    match input.as_str() {
        "" => return Some(default.map_or(Pick::Skip, Pick::One)),
        "q" | "quit" | "n" | "no" => return Some(Pick::Quit),
        "s" | "skip" => return Some(Pick::Skip),
        "a" | "all" if offer_all => return Some(Pick::All),
        _ => {}
    }
    if let Ok(number) = input.parse::<usize>() {
        return (1..=candidates.len())
            .contains(&number)
            .then(|| Pick::One(number - 1));
    }
    let mut by_source = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.source() == input);
    match (by_source.next(), by_source.next()) {
        (Some((index, _)), None) => Some(Pick::One(index)),
        _ => None,
    }
}

fn print_candidates(candidates: &[Candidate], default: Option<usize>) {
    let column = |f: &dyn Fn(&Candidate) -> usize| candidates.iter().map(f).max().unwrap_or(0);
    let number_width = candidates.len().to_string().len();
    let source_width = column(&|c| c.manager.meta().name.chars().count());
    let name_width = column(&|c| c.package.name.chars().count());
    let version_width = column(&|c| c.package.version.as_deref().map_or(0, str::len));
    let used = 2 + number_width + 2 + source_width + 2 + name_width + 2 + version_width + 2;
    let room = width().map_or(usize::MAX, |w| w.saturating_sub(used).max(20));
    for (index, candidate) in candidates.iter().enumerate() {
        let number = format!("{:>number_width$}", index + 1);
        let marker = if Some(index) == default { "›" } else { " " };
        let source = pad(&candidate.manager.meta().name, source_width);
        let name = pad(&candidate.package.name, name_width);
        let version = pad(
            candidate.package.version.as_deref().unwrap_or(""),
            version_width,
        );
        let installed = if candidate.package.installed {
            "installed "
        } else {
            ""
        };
        let description = candidate.package.description.as_deref().unwrap_or("");
        let description = fit(description, room.saturating_sub(installed.len()));
        eprintln!(
            "{ACCENT}{marker}{number}{ACCENT:#}  {source}  {BOLD}{name}{BOLD:#}  {DIM}{version}{DIM:#}  \
             {GOOD}{installed}{GOOD:#}{DIM}{description}{DIM:#}"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::manager::Package;
    use crate::manager::custom::{CustomManager, CustomManagerConfig};
    use crate::resolve::Match;

    fn candidate(id: &str) -> Candidate {
        let manager = CustomManager::new(CustomManagerConfig {
            id: id.into(),
            ..CustomManagerConfig::default()
        })
        .unwrap();
        Candidate {
            manager: Arc::new(manager),
            package: Package::named("firefox"),
            matched: Match::Exact,
        }
    }

    #[test]
    fn understands_answers() {
        let list = [candidate("pacman"), candidate("flatpak")];
        assert_eq!(answer("", &list, Some(0), false), Some(Pick::One(0)));
        assert_eq!(answer("", &list, None, false), Some(Pick::Skip));
        assert_eq!(answer("2", &list, None, false), Some(Pick::One(1)));
        assert_eq!(answer("3", &list, None, false), None);
        assert_eq!(answer("0", &list, None, false), None);
        assert_eq!(answer("Flatpak", &list, None, false), Some(Pick::One(1)));
        assert_eq!(answer("q", &list, None, false), Some(Pick::Quit));
        assert_eq!(answer("a", &list, None, false), None);
        assert_eq!(answer("a", &list, None, true), Some(Pick::All));
    }
}
