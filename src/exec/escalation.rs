//! Choosing how to gain root, or administrator rights, for privileged commands.

use serde::{Deserialize, Serialize};

use super::process::is_root;
use super::which;

/// How privileged commands gain root.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Escalation {
    /// Pick the best tool available for the current frontend.
    #[default]
    Auto,
    /// `sudo`; on Windows 11, Microsoft's `sudo`.
    Sudo,
    Doas,
    /// systemd's `run0`
    Run0,
    /// polkit's `pkexec`, which asks for a password graphically
    Pkexec,
    /// `gsudo` for Windows, which asks through a UAC prompt
    Gsudo,
    /// Run privileged commands as-is
    None,
}

/// A program that runs privileged commands, and how to call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Escalator {
    pub program: String,
    /// Arguments before the command.
    pub args: Vec<String>,
    /// Environment the escalation program itself needs.
    pub env: Vec<(String, String)>,
}

impl Escalator {
    /// `program` with no arguments of its own.
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    /// `sudo` asking for the password with `upgr askpass`, a password dialog,
    /// because the app has no terminal for it to ask in.
    fn sudo_with_dialog() -> Self {
        let Ok(exe) = std::env::current_exe() else {
            return Self::new("sudo");
        };
        Self {
            program: "sudo".into(),
            // sudo runs `$SUDO_ASKPASS <prompt>`, so this prompt makes that
            // `upgr askpass`.
            args: vec!["-A".into(), "-p".into(), "askpass".into()],
            env: vec![("SUDO_ASKPASS".into(), exe.to_string_lossy().into_owned())],
        }
    }
}

impl Escalation {
    /// Every variant, whatever the system.
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::Sudo,
        Self::Doas,
        Self::Run0,
        Self::Pkexec,
        Self::Gsudo,
        Self::None,
    ];

    /// The choices that make sense on this system, in display order.
    pub fn choices() -> &'static [Self] {
        if cfg!(windows) {
            &[Self::Auto, Self::Gsudo, Self::Sudo, Self::None]
        } else if cfg!(target_os = "macos") {
            &[Self::Auto, Self::Sudo, Self::None]
        } else {
            &[
                Self::Auto,
                Self::Sudo,
                Self::Doas,
                Self::Run0,
                Self::Pkexec,
                Self::None,
            ]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Sudo => "sudo",
            Self::Doas => "doas",
            Self::Run0 => "run0",
            Self::Pkexec => "pkexec",
            Self::Gsudo => "gsudo",
            Self::None => "None",
        }
    }

    /// The program to prefix privileged commands with, if any.
    ///
    /// Automatic mode prefers tools that can prompt without a terminal when
    /// `graphical` is set, and does nothing when already running as root.
    pub fn resolve(self, graphical: bool) -> Option<String> {
        self.escalator(graphical).map(|escalator| escalator.program)
    }

    /// How to run privileged commands, if they need anything.
    pub fn escalator(self, graphical: bool) -> Option<Escalator> {
        let program = match self {
            Self::None => return None,
            Self::Auto if is_root() => return None,
            Self::Auto => Self::candidates(graphical)
                .iter()
                .find(|program| which(program).is_some())?,
            Self::Sudo => "sudo",
            Self::Doas => "doas",
            Self::Run0 => "run0",
            Self::Pkexec => "pkexec",
            Self::Gsudo => "gsudo",
        };
        Some(
            if program == "sudo" && graphical && cfg!(target_os = "macos") {
                Escalator::sudo_with_dialog()
            } else {
                Escalator::new(program)
            },
        )
    }

    /// What automatic mode tries, best first.
    fn candidates(graphical: bool) -> &'static [&'static str] {
        if cfg!(windows) {
            // Windows' own sudo needs a console to show its prompt in.
            if graphical {
                &["gsudo"]
            } else {
                &["gsudo", "sudo"]
            }
        } else if cfg!(target_os = "macos") {
            &["sudo"]
        } else if graphical {
            &["pkexec", "run0", "sudo", "doas"]
        } else {
            &["sudo", "doas", "run0", "pkexec"]
        }
    }

    /// A sentence or two on what choosing this means here.
    pub fn help(self) -> String {
        match self {
            Self::Auto => {
                let name = |graphical| {
                    Self::Auto
                        .resolve(graphical)
                        .unwrap_or_else(|| "nothing".into())
                };
                if cfg!(windows) {
                    format!(
                        "Picks the best tool installed: {} here and {} in a terminal. Without \
                         one, sources that need administrator rights only work when upgr runs \
                         as administrator.",
                        name(true),
                        name(false)
                    )
                } else {
                    format!(
                        "Picks the best tool installed: a password window in the app ({} here) \
                         and {} in a terminal.",
                        name(true),
                        name(false)
                    )
                }
            }
            Self::Sudo if cfg!(windows) => "Windows 11's own sudo. Asks with a UAC prompt in a \
                                             terminal; it can't from the app."
                .into(),
            Self::Sudo if cfg!(target_os = "macos") => {
                "Asks for your password in a terminal, and with a password window in the app."
                    .into()
            }
            Self::Sudo | Self::Doas => {
                "Asks for your password in a terminal. The app has no terminal, so there it only \
                 works when no password is needed."
                    .into()
            }
            Self::Run0 => {
                "systemd's tool. Asks through polkit, which shows a password window in the app."
                    .into()
            }
            Self::Pkexec => "polkit's tool. Shows a password window.".into(),
            Self::Gsudo => "Asks with a UAC prompt, in the app and in a terminal. Install it \
                            with winget install gerardog.gsudo."
                .into(),
            Self::None if cfg!(windows) => {
                "Runs commands as they are. Only useful if you start upgr as administrator.".into()
            }
            Self::None => {
                "Runs commands as they are. Only useful if you start upgr as root.".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_choices_are_respected() {
        assert_eq!(Escalation::None.resolve(false), None);
        assert_eq!(Escalation::Doas.resolve(true).as_deref(), Some("doas"));
        assert_eq!(Escalation::Pkexec.resolve(false).as_deref(), Some("pkexec"));
        assert_eq!(Escalation::Gsudo.resolve(false).as_deref(), Some("gsudo"));
    }

    #[test]
    fn the_app_gets_a_password_dialog_on_macos() {
        let sudo = Escalation::Sudo.escalator(true).unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(sudo.args, ["-A", "-p", "askpass"]);
            assert!(sudo.env.iter().any(|(key, _)| key == "SUDO_ASKPASS"));
        } else {
            assert_eq!(sudo, Escalator::new("sudo"));
        }
        assert_eq!(
            Escalation::Sudo.escalator(false),
            Some(Escalator::new("sudo"))
        );
    }

    #[test]
    fn choices_fit_the_system() {
        let choices = Escalation::choices();
        assert_eq!(choices.first(), Some(&Escalation::Auto));
        assert_eq!(choices.last(), Some(&Escalation::None));
        assert_eq!(choices.contains(&Escalation::Gsudo), cfg!(windows));
        assert_eq!(
            choices.contains(&Escalation::Pkexec),
            !cfg!(any(windows, target_os = "macos"))
        );
        for choice in Escalation::ALL {
            assert_ne!(choice.help(), "");
        }
    }

    #[test]
    fn serializes_lowercase() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            e: Escalation,
        }
        let text = toml::to_string(&Wrap {
            e: Escalation::Run0,
        })
        .unwrap();
        assert_eq!(text.trim(), r#"e = "run0""#);
        let parsed: Wrap = toml::from_str(r#"e = "gsudo""#).unwrap();
        assert_eq!(parsed.e, Escalation::Gsudo);
    }
}
