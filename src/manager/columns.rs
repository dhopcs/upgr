//! Column-aligned tables with a header and a rule of dashes under it, as
//! printed by winget, Scoop (through PowerShell's `Format-Table`) and
//! `softwareupdate --history`.
//!
//! Cells are found by position, not by name, because some tools translate
//! their headers. Each column starts where a run of dashes in the rule
//! starts, or, under winget's unbroken rule, where a header word starts.

/// The rows of every table in `out`, as trimmed cells.
///
/// A table is a header line followed by a line of dashes (spaces allowed
/// between the dashes). Its rows run until a blank line or the next table.
/// Progress output that redraws itself with carriage returns is reduced to
/// what was drawn last. Lines that aren't rows, such as a closing
/// "3 upgrades available.", are dropped: their text runs across a column's
/// start, or doesn't reach the second column.
pub(crate) fn rows(out: &str) -> Vec<Vec<String>> {
    let lines: Vec<&str> = out.lines().map(last_frame).collect();
    let mut rows = Vec::new();
    let mut starts: Option<Vec<usize>> = None;
    for (index, line) in lines.iter().enumerate() {
        if is_rule(line) {
            starts = index
                .checked_sub(1)
                .map(|header| column_starts(lines[header], line))
                .filter(|starts| starts.len() > 1);
            continue;
        }
        let Some(cols) = &starts else { continue };
        if line.trim().is_empty() {
            starts = None;
            continue;
        }
        // The next table's header: leave it for the rule that follows.
        if lines.get(index + 1).is_some_and(|next| is_rule(next)) {
            continue;
        }
        if let Some(cells) = split(line, cols)
            && !cells[1].is_empty()
        {
            rows.push(cells);
        }
    }
    rows
}

/// What a terminal would show for a line that redraws itself with `\r`.
fn last_frame(line: &str) -> &str {
    line.trim_end_matches('\r')
        .rsplit('\r')
        .find(|part| !part.trim().is_empty())
        .unwrap_or("")
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3 && line.starts_with('-') && line.chars().all(|c| c == '-' || c == ' ')
}

/// Character offsets where columns begin. Headers such as "Display Name"
/// hold spaces, so a rule with gaps between its dashes says best.
fn column_starts(header: &str, rule: &str) -> Vec<usize> {
    let dashes = word_starts(rule);
    if dashes.len() > 1 {
        dashes
    } else {
        word_starts(header)
    }
}

/// Character offsets where words begin.
fn word_starts(line: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut previous = ' ';
    for (index, c) in line.chars().enumerate() {
        if c != ' ' && previous == ' ' {
            starts.push(index);
        }
        previous = c;
    }
    starts
}

/// The cells of `line`, or `None` when it isn't a row of these columns.
fn split(line: &str, starts: &[usize]) -> Option<Vec<String>> {
    let chars: Vec<char> = line.chars().collect();
    // Cells are padded, so each column starts after a space.
    let aligned = starts[1..]
        .iter()
        .all(|&start| chars.get(start - 1).is_none_or(|&c| c == ' '));
    if !aligned {
        return None;
    }
    let cells = starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(chars.len());
            chars
                .get(start.min(chars.len())..end.min(chars.len()))
                .map(|cell| cell.iter().collect::<String>().trim().to_owned())
                .unwrap_or_default()
        })
        .collect();
    Some(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cells_by_position() {
        let out = "\r   - \r   \\ \r\
Name               Id                       Version   Available Source\r\n\
------------------------------------------------------------------------\r\n\
Mozilla Firefox    Mozilla.Firefox          132.0     133.0     winget\r\n\
7-Zip 23.01 (x64)  7zip.7zip                23.01     24.08     winget\r\n\
2 upgrades available.\r\n";
        let rows = rows(out);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(
            rows[0],
            [
                "Mozilla Firefox",
                "Mozilla.Firefox",
                "132.0",
                "133.0",
                "winget"
            ]
        );
        assert_eq!(rows[1][0], "7-Zip 23.01 (x64)");
        assert_eq!(rows[1][3], "24.08");
    }

    #[test]
    fn reads_several_tables_and_short_rows() {
        let out = "Name  Id   Version\n----  --   -------\nA     a.a  1.0\n\n\
The following packages have an upgrade available, but require explicit targeting:\n\
Name  Id   Version  Available\n----  --   -------  ---------\nB     b.b  2.0      3.0\nC     c.c\n";
        let rows = rows(out);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[1], ["B", "b.b", "2.0", "3.0"]);
        assert_eq!(rows[2], ["C", "c.c", "", ""]);
    }

    #[test]
    fn spaced_rules_and_no_table() {
        let out = "Name   Version Source\n----   ------- ------\ngit    2.47.0  main\n";
        assert_eq!(rows(out), [["git", "2.47.0", "main"]]);
        assert_eq!(
            rows("No package found matching input criteria.\n"),
            Vec::<Vec<String>>::new()
        );
    }
}
