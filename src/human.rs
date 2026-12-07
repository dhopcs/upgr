//! Counts and times the way people say them, shared by the CLI, the GUI and notifications.

use jiff::SignedDuration;

/// `1 update`, `0 updates`, `3 updates`.
pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// "a", "a and b", "a, b and c".
pub(crate) fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// `just now`, `5 min ago`, `3 h ago`, `2 days ago`.
pub(crate) fn ago(elapsed: SignedDuration) -> String {
    match elapsed.as_mins() {
        ..1 => "just now".to_owned(),
        minutes => format!("{} ago", span(minutes)),
    }
}

/// `due now`, `next in 5 min`, `next in 3 h`.
pub(crate) fn until(left: SignedDuration) -> String {
    match left.as_mins() {
        ..1 => "due now".to_owned(),
        minutes => format!("next in {}", span(minutes)),
    }
}

fn span(minutes: i64) -> String {
    match minutes {
        ..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => {
            let days = minutes / 1440;
            if days == 1 {
                "1 day".to_owned()
            } else {
                format!("{days} days")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_times() {
        assert_eq!(plural(1, "update"), "1 update");
        assert_eq!(plural(0, "update"), "0 updates");
        assert_eq!(ago(SignedDuration::from_secs(20)), "just now");
        assert_eq!(ago(SignedDuration::from_mins(5)), "5 min ago");
        assert_eq!(ago(SignedDuration::from_hours(3)), "3 h ago");
        assert_eq!(ago(SignedDuration::from_hours(30)), "1 day ago");
        assert_eq!(until(SignedDuration::from_mins(-3)), "due now");
        assert_eq!(until(SignedDuration::from_hours(50)), "next in 2 days");
    }
}
