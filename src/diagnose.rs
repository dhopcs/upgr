//! Plain-language explanations of package manager failures.
//!
//! Package managers report problems in their own jargon. [`diagnose`] recognises
//! the common ones and says what happened and what to do about it, so people who
//! never use a terminal can still act on a failed update.

use crate::Error;

/// What went wrong and what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnosis {
    /// One short sentence describing the problem.
    pub summary: String,
    /// What the user can do about it.
    pub advice: String,
    /// The packages or images the problem is about, when the output names them.
    pub items: Vec<String>,
    /// The tool's own last words, without the command line.
    pub detail: String,
    /// Whether the problem was recognised, as opposed to a generic fallback.
    pub recognised: bool,
}

impl Diagnosis {
    /// The best single line to show: the summary if recognised, otherwise the tool's message.
    pub fn headline(&self) -> &str {
        if self.recognised || self.detail.is_empty() {
            &self.summary
        } else {
            &self.detail
        }
    }
}

/// Explains an error, looking only at what the tool said and never at the command line itself.
pub(crate) fn explain(error: &Error, output: &[&str]) -> Diagnosis {
    match error {
        Error::Failed { reason, .. } => diagnose(reason, output),
        other => diagnose(&other.to_string(), output),
    }
}

/// A recognisable failure.
struct Rule {
    /// Lowercase fragments; any one of them identifies the failure.
    needles: &'static [&'static str],
    summary: &'static str,
    advice: &'static str,
    /// Pulls the affected names out of the original text.
    items: fn(&str) -> Vec<String>,
}

/// Rules in priority order: the first match wins.
const RULES: &[Rule] = &[
    // Before the password rule: git says "Authentication failed for '<url>'" about a repository.
    Rule {
        needles: &[
            "could not read from remote repository",
            "does not appear to be a git repository",
            "repository not found",
            "authentication failed for '",
            "terminal prompts disabled",
            "could not read username",
        ],
        summary: "A git repository couldn't be reached",
        advice: "Check your internet connection and the repository's url. Private repositories \
                 need an SSH key or saved credentials, because upgr can't type a password for git.",
        items: none,
    },
    Rule {
        needles: &[
            "not possible to fast-forward",
            "diverging branches",
            "would be overwritten by",
            "please commit your changes or stash them",
            "aren't committed",
            "aren't pushed anywhere",
        ],
        summary: "A checkout has changes of its own",
        advice: "upgr only fast-forwards a checkout, so it never throws away your work. Look at it \
                 with git status and git log, then commit, stash, push or discard the changes and \
                 try again.",
        items: none,
    },
    Rule {
        needles: &[
            "not authorized",
            "request dismissed",
            "authentication failed",
            "incorrect password",
            "a password is required",
            "a terminal is required",
            "sorry, try again",
            // A task's password window was cancelled.
            "administrator access was not granted",
            // macOS: the password dialog was cancelled.
            "no askpass program",
            "user canceled",
            // Windows: UAC was refused, or no elevation was tried.
            "operation was canceled by the user",
            "operation cancelled by user",
            "requires elevation",
            "not running from an elevated",
            "run as administrator",
        ],
        summary: "Administrator access was not granted",
        advice: "This source needs your password to change the system. Try again and enter it when asked. \
                 You can choose how upgr asks for it in Settings › General.",
        items: none,
    },
    Rule {
        needles: &[
            "could not lock database",
            "unable to lock database",
            "could not get lock",
            "waiting for cache lock",
            "is another process using it",
            "database is locked",
            // Windows Installer runs one installation at a time.
            "another installation is already in progress",
        ],
        summary: "Another program is already changing packages",
        advice: "Wait for other updates or software installers to finish, then try again. \
                 If nothing else is running, restarting the computer clears a stuck lock.",
        items: none,
    },
    Rule {
        needles: &[
            "no space left on device",
            "not enough free disk space",
            "not enough space on the disk",
        ],
        summary: "The disk is full",
        advice: "Free up some space, for example by cleaning old package caches, then try again.",
        items: none,
    },
    Rule {
        needles: &["permission denied while trying to connect to the docker daemon"],
        summary: "Your account isn't allowed to use Docker",
        advice: "Add yourself to the docker group (sudo usermod -aG docker $USER), \
                 then log out and back in.",
        items: none,
    },
    Rule {
        needles: &[
            "cannot connect to the docker daemon",
            "is the docker daemon running",
        ],
        summary: "Docker isn't running",
        advice: if cfg!(any(windows, target_os = "macos")) {
            "Start Docker Desktop, then try again."
        } else {
            "Start the Docker service (sudo systemctl start docker), then try again."
        },
        items: none,
    },
    Rule {
        needles: &[
            "pull access denied",
            "requested access to the resource is denied",
            "manifest unknown",
        ],
        summary: "Some images couldn't be downloaded",
        advice: "These images aren't available from a registry. They may have been built on this \
                 computer, need a login (docker login), or have been removed. Other images were \
                 still updated.",
        items: denied_images,
    },
    Rule {
        needles: &[
            "packages failed to build",
            "error making:",
            "a failure occurred in build()",
            "a failure occurred in package()",
            "failed to build",
        ],
        summary: "Some packages couldn't be built",
        advice: "AUR packages are built on your computer from scripts written by the community, \
                 and a script sometimes breaks after other software updates. Check the comments on \
                 the package's AUR page, or try again in a few days.",
        items: failed_builds,
    },
    Rule {
        needles: &[
            "invalid or corrupted package (pgp signature)",
            "unknown trust",
            "could not be looked up remotely",
            "nokey",
            "gpg: keyserver",
        ],
        summary: "A package's signature couldn't be verified",
        advice: "The list of trusted signing keys is probably out of date. Update the keyring first \
                 (on Arch, the archlinux-keyring package), then try again.",
        items: none,
    },
    Rule {
        needles: &[
            "conflicting files",
            "conflicting dependencies",
            "are in conflict",
            "unresolvable package conflicts",
            "held broken packages",
            "unmet dependencies",
            "could not satisfy dependencies",
        ],
        summary: "Some packages conflict with each other",
        advice: "This needs a decision only you can make. Run the update in a terminal to see the \
                 choices, and check your distribution's news for manual steps.",
        items: none,
    },
    Rule {
        needles: &[
            "target not found",
            "unable to locate package",
            "no match for argument",
            "no package found",
            "could not find package",
            "no such ref",
            "nothing matches",
            "not found in any repository",
        ],
        summary: "The package wasn't found",
        advice: "Check the spelling, or check for updates to refresh the package lists, then try again.",
        items: none,
    },
    Rule {
        needles: &[
            "could not resolve host",
            "temporary failure in name resolution",
            "network is unreachable",
            "connection timed out",
            "failed retrieving file",
            "failed to download",
            "unable to connect",
            "could not connect",
        ],
        summary: "Couldn't reach the download servers",
        advice: "Check your internet connection. If it works, the servers may be busy; try again later.",
        items: none,
    },
    Rule {
        needles: &[
            "command not found",
            "no such file or directory (os error 2)",
            "program not found",
            "is not recognized as",
            "cannot find the file specified",
        ],
        summary: "A program this source needs is missing",
        advice: "Install it, or turn this source off in Settings › Sources.",
        items: none,
    },
    Rule {
        needles: &["killed by a signal"],
        summary: "The task was stopped unexpectedly",
        advice: "It may have been closed from outside or run out of memory. Try again.",
        items: none,
    },
];

/// How many trailing output lines are searched when the error itself is not recognised.
const OUTPUT_TAIL: usize = 60;

/// Explains a failure from the tool's message (such as `exit code 1: error: …`) and its output.
///
/// The message is checked first because it holds the line the tool ended on;
/// the end of the output is the fallback.
pub(crate) fn diagnose(message: &str, output: &[&str]) -> Diagnosis {
    let detail = strip_status(message).to_owned();
    let tail = output[output.len().saturating_sub(OUTPUT_TAIL)..].join("\n");
    for text in [message, tail.as_str()] {
        let lower = text.to_ascii_lowercase();
        if let Some(rule) = RULES
            .iter()
            .find(|rule| rule.needles.iter().any(|needle| lower.contains(needle)))
        {
            let mut items = (rule.items)(message);
            if items.is_empty() {
                items = (rule.items)(&tail);
            }
            return Diagnosis {
                summary: rule.summary.to_owned(),
                advice: rule.advice.to_owned(),
                items,
                detail,
                recognised: true,
            };
        }
    }
    let advice = if detail.is_empty() {
        "It didn't say why. The output may have more information.".to_owned()
    } else {
        format!("The last message was \"{detail}\". The output has the full story.")
    };
    Diagnosis {
        summary: "Something went wrong".to_owned(),
        advice,
        items: Vec::new(),
        detail,
        recognised: false,
    }
}

/// `error: lock held` from `exit code 1: error: lock held`; empty when only a status is left.
fn strip_status(message: &str) -> &str {
    let message = message.trim();
    let is_status = |s: &str| s.starts_with("exit code ") || s == "killed by a signal";
    match message.split_once(": ") {
        Some((status, rest)) if is_status(status) => rest.trim(),
        _ if is_status(message) => "",
        _ => message,
    }
}

fn none(_: &str) -> Vec<String> {
    Vec::new()
}

/// The words after each `marker` up to the end of its line.
fn rest_of_line(text: &str, marker: &str) -> Vec<String> {
    occurrences(text, marker)
        .flat_map(|rest| rest.lines().next().unwrap_or_default().split_whitespace())
        .map(str::to_owned)
        .collect()
}

/// The first word after each `marker`.
fn first_word(text: &str, marker: &str) -> Vec<String> {
    occurrences(text, marker)
        .filter_map(|rest| rest.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

/// The text following each case-insensitive occurrence of the lowercase `marker`.
fn occurrences<'a>(text: &'a str, marker: &str) -> impl Iterator<Item = &'a str> {
    text.to_ascii_lowercase()
        .match_indices(marker)
        .map(|(index, _)| index + marker.len())
        .collect::<Vec<_>>()
        .into_iter()
        .map(move |start| &text[start..])
}

fn failed_builds(text: &str) -> Vec<String> {
    let mut items = rest_of_line(text, "packages failed to build:");
    items.extend(
        first_word(text, "error making:")
            .iter()
            .filter_map(|word| word.split("-exit").next().map(str::to_owned)),
    );
    dedup(items)
}

fn denied_images(text: &str) -> Vec<String> {
    let mut items = first_word(text, "pull access denied for ");
    items.extend(first_word(text, "manifest for "));
    dedup(
        items
            .into_iter()
            .map(|item| item.trim_end_matches(',').to_owned())
            .collect(),
    )
}

fn dedup(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| !item.is_empty() && seen.insert(item.clone()))
        .take(12)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_failed_aur_builds() {
        let error = Error::Failed {
            command: "sh -c 'echo packages failed to build: decoy'".into(),
            reason: "exit code 1: error: packages failed to build: ida-free-9.5.0-1  jdk21-graalvm-ee-bin-21.0.12+7.1-1".into(),
        };
        let diagnosis = explain(&error, &[]);
        assert!(diagnosis.recognised);
        assert_eq!(diagnosis.summary, "Some packages couldn't be built");
        assert_eq!(
            diagnosis.items,
            ["ida-free-9.5.0-1", "jdk21-graalvm-ee-bin-21.0.12+7.1-1"]
        );
    }

    #[test]
    fn names_denied_docker_images() {
        let output = [
            "Error response from daemon: pull access denied for local-app, repository does not exist",
            "Status: Image is up to date for nginx:latest",
            "Error response from daemon: pull access denied for private/thing, repository does not exist",
        ];
        let error = "exit code 123: Error response from daemon: pull access denied for private/thing, repository does not exist";
        let diagnosis = diagnose(error, &output);
        assert_eq!(diagnosis.summary, "Some images couldn't be downloaded");
        assert!(diagnosis.items.contains(&"private/thing".to_owned()));
    }

    #[test]
    fn the_error_line_outranks_noise_in_the_output() {
        let output = ["error: failed retrieving file 'core.db' from mirror.example"];
        let error =
            "`pacman -Syu` failed: exit code 1: error: could not lock database: File exists";
        assert_eq!(
            diagnose(error, &output).summary,
            "Another program is already changing packages"
        );
    }

    #[test]
    fn falls_back_to_the_output() {
        let output = ["sudo: a password is required"];
        let diagnosis = diagnose("exit code 1", &output);
        assert_eq!(diagnosis.summary, "Administrator access was not granted");
    }

    #[test]
    fn explains_git_problems() {
        let unreachable = diagnose(
            "exit code 1: tool: fatal: Authentication failed for 'https://x/'",
            &[],
        );
        assert_eq!(unreachable.summary, "A git repository couldn't be reached");
        let diverged = diagnose(
            "exit code 128",
            &["==> tool", "fatal: Not possible to fast-forward, aborting."],
        );
        assert_eq!(diverged.summary, "A checkout has changes of its own");
    }

    #[test]
    fn explains_windows_and_macos_refusals() {
        let uac = diagnose("exit code 1: Operation cancelled by user.", &[]);
        assert_eq!(uac.summary, "Administrator access was not granted");
        let askpass = diagnose(
            "exit code 1: sudo: no password was provided",
            &["0:0: execution error: User canceled. (-128)"],
        );
        assert_eq!(askpass.summary, "Administrator access was not granted");
        let missing = diagnose(
            "exit code 1: 'gsudo' is not recognized as an internal or external command",
            &[],
        );
        assert_eq!(missing.summary, "A program this source needs is missing");
    }

    #[test]
    fn unknown_failures_quote_the_last_message() {
        let diagnosis = diagnose("exit code 3: database exploded", &[]);
        assert!(!diagnosis.recognised);
        assert!(diagnosis.advice.contains("\"database exploded\""));
        assert_eq!(diagnosis.headline(), "database exploded");
        let silent = diagnose("exit code 3", &[]);
        assert!(silent.advice.contains("didn't say why"));
        assert_eq!(silent.headline(), "Something went wrong");
    }
}
