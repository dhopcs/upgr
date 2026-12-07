//! Parsing helpers shared by built-in managers.

use super::{OpKind, Package};

/// Non-blank lines with trailing whitespace removed.
pub(crate) fn lines(out: &str) -> impl Iterator<Item = &str> {
    out.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
}

/// `Some(trimmed)` unless the string is blank.
pub(crate) fn text(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// Parses `name version` lines.
pub(crate) fn name_version(out: &str) -> Vec<Package> {
    lines(out)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next()?;
            Some(Package::named(name).version(words.next().map(str::to_owned)))
        })
        .collect()
}

/// Parses `name old -> new` lines, as printed by pacman-like tools.
pub(crate) fn arrow_updates(out: &str) -> Vec<Package> {
    lines(out)
        .filter_map(
            |line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                [name, old, "->", new, ..] => Some(
                    Package::named(name)
                        .version(Some(old.to_owned()))
                        .new_version(Some(new.to_owned())),
                ),
                _ => None,
            },
        )
        .collect()
}

/// Splits tab-separated lines into columns, skipping lines without tabs.
///
/// Trailing tabs are kept, so a row whose last column is empty still counts.
pub(crate) fn tab_rows(out: &str) -> impl Iterator<Item = Vec<&str>> {
    out.lines()
        .filter(|line| line.contains('\t') && !line.trim().is_empty())
        .map(|line| line.trim_end_matches(['\r', '\n']).split('\t').collect())
}

/// Lines after the header row of a column-aligned table whose first column is `first_column`.
pub(crate) fn table_body<'a>(out: &'a str, first_column: &str) -> impl Iterator<Item = &'a str> {
    lines(out)
        .skip_while(move |line| line.split_whitespace().next() != Some(first_column))
        .skip(1)
}

/// A table with `|`-separated cells and a header row, as printed by zypper.
pub(crate) struct PipeTable<'a> {
    header: Vec<&'a str>,
    rows: Vec<Vec<&'a str>>,
}

impl<'a> PipeTable<'a> {
    /// Takes the first line with cells as the header. Rule lines (`--+--`) and
    /// lines without cells, such as progress messages, are skipped. Both ASCII
    /// and box-drawing separators are understood.
    pub(crate) fn parse(out: &'a str) -> Self {
        let mut cells = lines(out)
            .filter(|line| line.contains(['|', '│']))
            .filter(|line| !line.chars().all(|c| "-+|─┼│ ".contains(c)))
            .map(|line| line.split(['|', '│']).map(str::trim).collect::<Vec<_>>());
        let header = cells.next().unwrap_or_default();
        Self {
            header,
            rows: cells.collect(),
        }
    }

    /// Index of the column titled `name`, ignoring case.
    pub(crate) fn column(&self, name: &str) -> Option<usize> {
        self.header
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name))
    }

    pub(crate) fn rows(&self) -> &[Vec<&'a str>] {
        &self.rows
    }
}

/// The non-blank cell at `column` of `row`.
pub(crate) fn cell(row: &[&str], column: Option<usize>) -> Option<String> {
    row.get(column?).and_then(|value| text(value))
}

/// Parses the queries of pacman and the AUR helpers, which share its output format.
pub(crate) fn pacman(kind: OpKind, out: &str) -> Vec<Package> {
    match kind {
        OpKind::Search => pacman_search(out),
        OpKind::Installed => name_version(out),
        OpKind::Updates => arrow_updates(out),
        _ => Vec::new(),
    }
}

/// Parses `name<TAB>version` lines, as printed by `dpkg-query` and `rpm --qf`.
pub(crate) fn tab_name_version(out: &str) -> Vec<Package> {
    tab_rows(out)
        .map(|cols| Package::named(cols[0]).version(cols.get(1).and_then(|v| text(v))))
        .collect()
}

/// Parses pacman-style search output: `repo/name version [flags]` followed by an indented description.
pub(crate) fn pacman_search(out: &str) -> Vec<Package> {
    let mut packages: Vec<Package> = Vec::new();
    for line in lines(out) {
        if line.starts_with(char::is_whitespace) {
            if let Some(last) = packages.last_mut() {
                last.description = text(line);
            }
            continue;
        }
        let mut words = line.split_whitespace();
        let Some(qualified) = words.next() else {
            continue;
        };
        let name = qualified.rsplit('/').next().unwrap_or(qualified);
        let installed = line.to_ascii_lowercase().contains("[installed");
        packages.push(
            Package::named(name)
                .version(words.next().map(str::to_owned))
                .installed(installed),
        );
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_name_version() {
        let out = "7zip 26.06-1\naalib 1.4rc5-19\n\nlonely\n";
        let packages = name_version(out);
        assert_eq!(packages.len(), 3);
        assert_eq!(packages[1].name, "aalib");
        assert_eq!(packages[1].version.as_deref(), Some("1.4rc5-19"));
        assert_eq!(packages[2].version, None);
    }

    #[test]
    fn parses_arrow_updates() {
        let out =
            "audit 4.2.1-1 -> 4.2.2-1\nnoise line\nlib32-libffi 3.8.2-1 -> 3.8.3-1 [ignored]\n";
        let packages = arrow_updates(out);
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].name, "audit");
        assert_eq!(packages[0].version.as_deref(), Some("4.2.1-1"));
        assert_eq!(packages[1].new_version.as_deref(), Some("3.8.3-1"));
    }

    #[test]
    fn parses_pacman_search() {
        let out = "extra/ripgrep 16.0.0-1 [installed]\n    A search tool\naur/paru-bin 2.2.1-1 [+326 ~1.72]\n    Feature packed AUR helper\n";
        let packages = pacman_search(out);
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].name, "ripgrep");
        assert!(packages[0].installed);
        assert_eq!(packages[0].description.as_deref(), Some("A search tool"));
        assert_eq!(packages[1].name, "paru-bin");
        assert!(!packages[1].installed);
    }

    #[test]
    fn parses_pipe_tables() {
        let out = "Loading repository data...\nS  | Name    | Type\n---+---------+--------\ni+ | ripgrep | package\n   | rg-doc  | package\n";
        let table = PipeTable::parse(out);
        let name = table.column("name");
        assert_eq!(name, Some(1));
        assert_eq!(table.rows().len(), 2);
        assert_eq!(cell(&table.rows()[1], name).as_deref(), Some("rg-doc"));
        assert_eq!(cell(&table.rows()[1], Some(0)), None);
        assert_eq!(cell(&table.rows()[1], table.column("Missing")), None);

        let unicode = PipeTable::parse("S │ Name\n──┼─────\ni │ vim\n");
        assert_eq!(unicode.rows(), [vec!["i", "vim"]]);
        assert_eq!(
            PipeTable::parse(
                "No matching items found.
"
            )
            .rows()
            .len(),
            0
        );
    }

    #[test]
    fn skips_table_header() {
        let out = "Name  Version\nfoo   1.0\nbar   2.0\n";
        assert_eq!(
            table_body(out, "Name").collect::<Vec<_>>(),
            ["foo   1.0", "bar   2.0"]
        );
        assert_eq!(table_body("All snaps up to date.", "Name").count(), 0);
    }
}
