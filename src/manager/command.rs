//! Descriptions of program invocations that managers produce and the runner executes.

use std::borrow::Cow;
use std::fmt;

use serde::Serialize;

/// A single program invocation, described without running it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandSpec {
    /// Program name (looked up in `PATH`) or path.
    pub program: String,
    /// Arguments, passed verbatim without a shell.
    pub args: Vec<String>,
    /// Extra environment variables.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    /// Whether the command needs root privileges.
    pub root: bool,
    /// Exit codes that count as success.
    #[serde(skip)]
    pub ok_codes: Vec<i32>,
}

impl CommandSpec {
    /// Starts describing an invocation of `program`.
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            root: false,
            ok_codes: vec![0],
        }
    }

    /// Runs `script` with `sh -c`. Scripts written by upgr itself use this,
    /// on every system; on Windows it needs a POSIX shell such as Git's.
    pub fn shell(script: impl Into<String>) -> Self {
        Self::new("sh").arg("-c").arg(script)
    }

    /// Runs `script` with the system's own shell: PowerShell on Windows, `sh`
    /// elsewhere. For commands people write themselves, such as custom sources.
    pub fn native_shell(script: impl Into<String>) -> Self {
        if cfg!(windows) {
            Self::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(script)
        } else {
            Self::shell(script)
        }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Appends `arg` only when `condition` holds.
    #[must_use]
    pub fn arg_if(self, condition: bool, arg: impl Into<String>) -> Self {
        if condition { self.arg(arg) } else { self }
    }

    /// Sets an environment variable for the command.
    #[must_use]
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Marks the command as needing root.
    #[must_use]
    pub fn root(mut self) -> Self {
        self.root = true;
        self
    }

    /// Replaces the set of successful exit codes.
    #[must_use]
    pub fn ok_codes(mut self, codes: &[i32]) -> Self {
        self.ok_codes = codes.to_vec();
        self
    }

    pub fn is_ok(&self, code: i32) -> bool {
        self.ok_codes.contains(&code)
    }
}

impl fmt::Display for CommandSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (key, value) in &self.env {
            write!(f, "{key}={} ", quote(value))?;
        }
        f.write_str(&quote(&self.program))?;
        for arg in &self.args {
            write!(f, " {}", quote(arg))?;
        }
        Ok(())
    }
}

/// Quotes `word` for POSIX shells, leaving plain words untouched.
pub(crate) fn quote(word: &str) -> Cow<'_, str> {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b));
    if plain {
        Cow::Borrowed(word)
    } else {
        Cow::Owned(format!("'{}'", word.replace('\'', r"'\''")))
    }
}

/// Quotes `word` for [`CommandSpec::native_shell`]: PowerShell on Windows,
/// POSIX shells elsewhere.
pub(crate) fn native_quote(word: &str) -> Cow<'_, str> {
    if cfg!(windows) {
        powershell_quote(word)
    } else {
        quote(word)
    }
}

/// Quotes `word` for PowerShell, leaving plain words untouched.
fn powershell_quote(word: &str) -> Cow<'_, str> {
    // PowerShell also takes typographic single quotes as quotes.
    const QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
    let plain = !word.is_empty()
        && !word.starts_with('-')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:\\".contains(c));
    if plain {
        return Cow::Borrowed(word);
    }
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('\'');
    for c in word.chars() {
        if QUOTES.contains(&c) {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted.push('\'');
    Cow::Owned(quoted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(quote("firefox"), "firefox");
        assert_eq!(quote("org.mozilla.firefox"), "org.mozilla.firefox");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("two words"), "'two words'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote("$(rm -rf /)"), "'$(rm -rf /)'");
    }

    #[test]
    fn builds_and_displays() {
        let spec = CommandSpec::new("apt-get")
            .env("DEBIAN_FRONTEND", "noninteractive")
            .arg("install")
            .arg_if(true, "-y")
            .arg_if(false, "--never")
            .args(["vim", "a b"])
            .root();
        assert!(spec.root);
        assert_eq!(
            spec.to_string(),
            "DEBIAN_FRONTEND=noninteractive apt-get install -y vim 'a b'"
        );
    }

    #[test]
    fn exit_codes() {
        let spec = CommandSpec::new("dnf").ok_codes(&[0, 100]);
        assert!(spec.is_ok(100));
        assert!(!spec.is_ok(1));
        assert!(CommandSpec::new("x").is_ok(0));
    }

    #[test]
    fn quotes_for_powershell() {
        assert_eq!(powershell_quote("Mozilla.Firefox"), "Mozilla.Firefox");
        assert_eq!(powershell_quote(r"C:\tools\x.exe"), r"C:\tools\x.exe");
        assert_eq!(powershell_quote("two words"), "'two words'");
        assert_eq!(powershell_quote("it's"), "'it''s'");
        assert_eq!(powershell_quote("it\u{2019}s"), "'it\u{2019}\u{2019}s'");
        assert_eq!(powershell_quote("$(Remove-Item x)"), "'$(Remove-Item x)'");
        assert_eq!(powershell_quote("-x"), "'-x'");
        assert_eq!(powershell_quote("a;b"), "'a;b'");
        assert_eq!(native_quote("a b"), "'a b'", "the same on every system");
    }

    #[test]
    fn native_shell_fits_the_system() {
        let spec = CommandSpec::native_shell("echo hi");
        if cfg!(windows) {
            assert_eq!(spec.program, "powershell");
            assert_eq!(spec.args.last().map(String::as_str), Some("echo hi"));
        } else {
            assert_eq!(spec, CommandSpec::shell("echo hi"));
        }
    }

    #[test]
    fn shell_wraps_script() {
        let spec = CommandSpec::shell("echo hi | wc -l");
        assert_eq!(spec.program, "sh");
        assert_eq!(spec.args, ["-c", "echo hi | wc -l"]);
    }
}
