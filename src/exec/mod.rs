//! Running [`CommandSpec`]s: privilege escalation, capture, streaming and cancellation.

mod escalation;
mod process;
#[cfg(unix)]
mod session;

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub(crate) use escalation::{Escalation, Escalator};
use process::Signal;
#[cfg(test)]
pub(crate) use process::is_root;
pub(crate) use process::{hide_console, which};
#[cfg(unix)]
use session::Session;
#[cfg(unix)]
pub(crate) use session::{serve, stand_in};

use crate::manager::{CommandSpec, quote};
use crate::{Error, Result};

/// How often a streaming command is checked for exit and cancellation.
const POLL: Duration = Duration::from_millis(100);

/// How long to keep reading output after a command exits, in case a
/// background process it started still holds the output pipe open.
const DRAIN: Duration = Duration::from_millis(500);

/// How long a stopped command gets to clean up (release a database lock,
/// say) before it is killed.
const GRACE: Duration = Duration::from_secs(5);

/// Where a streaming command is in being stopped.
#[derive(Clone, Copy)]
enum Stop {
    NotAsked,
    Terminated(Instant),
    Killed,
    /// We aren't allowed to signal it.
    Refused,
}

/// A shareable flag that asks a running command to stop.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Which output stream a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// One line of output from a running command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub stream: Stream,
    /// The text, without its line terminator.
    pub text: String,
}

/// Executes command descriptions.
#[derive(Debug, Clone, Default)]
pub struct Runner {
    escalator: Option<Escalator>,
    /// On a task's runner, how its commands reach root.
    #[cfg(unix)]
    session: Option<Arc<Session>>,
}

impl Runner {
    /// A runner that prefixes privileged commands with `escalator`.
    pub fn new(escalator: Option<Escalator>) -> Self {
        Self {
            escalator,
            #[cfg(unix)]
            session: None,
        }
    }

    /// A runner for one task. The first of its commands that needs root asks
    /// for it, and the rest have it without asking, until this runner and its
    /// clones are dropped. On Windows each command still asks.
    pub fn for_task(&self) -> Self {
        Self {
            escalator: self.escalator.clone(),
            #[cfg(unix)]
            session: self.escalator.as_ref().and_then(|escalator| {
                Session::open(escalator)
                    .map(Arc::new)
                    .inspect_err(|err| tracing::warn!("each command will ask for root: {err}"))
                    .ok()
            }),
        }
    }

    /// The escalation program in use, if any.
    pub fn escalator(&self) -> Option<&str> {
        self.escalator.as_ref().map(|e| e.program.as_str())
    }

    /// The full argument vector that will be executed, escalation included.
    ///
    /// On Unix, environment variables of escalated commands are passed
    /// through `env`, because escalation tools reset the environment.
    pub fn argv(&self, spec: &CommandSpec) -> Vec<String> {
        let mut argv = Vec::new();
        if let Some(escalator) = self.escalator.as_ref().filter(|_| spec.root) {
            argv.push(escalator.program.clone());
            argv.extend(escalator.args.iter().cloned());
            if cfg!(unix) && !spec.env.is_empty() {
                argv.push("env".to_owned());
                argv.extend(spec.env.iter().map(|(k, v)| format!("{k}={v}")));
            }
        }
        argv.push(spec.program.clone());
        argv.extend(spec.args.iter().cloned());
        argv
    }

    /// The command line as it should be shown to users.
    pub fn describe(&self, spec: &CommandSpec) -> String {
        let escalated = spec.root && self.escalator.is_some();
        let env = spec
            .env
            .iter()
            .filter(|_| !escalated)
            .map(|(k, v)| format!("{k}={}", quote(v)));
        let argv = self.argv(spec);
        env.chain(argv.iter().map(|word| quote(word).into_owned()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn command(&self, spec: &CommandSpec) -> Command {
        let argv = self.argv(spec);
        let escalator = self.escalator.as_ref().filter(|_| spec.root);
        #[cfg(unix)]
        let (argv, escalator) = match (&self.session, escalator) {
            // The session's `PATH` leads the escalation program's name to
            // its stand-in, which takes the command alone.
            (Some(_), Some(own)) => ([&argv[..1], &argv[1 + own.args.len()..]].concat(), None),
            _ => (argv, escalator),
        };
        let mut command = Command::new(process::program_path(&argv[0]));
        command
            .args(&argv[1..])
            .envs(spec.env.iter().map(|(k, v)| (k, v)));
        // What the escalation tool itself needs, such as sudo's askpass helper.
        if let Some(escalator) = escalator {
            command.envs(escalator.env.iter().map(|(k, v)| (k, v)));
        }
        #[cfg(unix)]
        if let Some(session) = &self.session {
            command.envs(session.env());
        }
        command
    }

    /// A command with no terminal: no input, and on Windows no console window.
    fn detached(&self, spec: &CommandSpec) -> Command {
        let mut command = self.command(spec);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console(&mut command);
        command
    }

    fn spawn(&self, spec: &CommandSpec, command: &mut Command) -> Result<Child> {
        tracing::debug!(command = %self.describe(spec), "running");
        command.spawn().map_err(|source| Error::Spawn {
            command: self.describe(spec),
            source,
        })
    }

    /// Runs a query and returns its standard output.
    ///
    /// A command that fails without printing anything is treated as an empty
    /// result, because many tools signal "nothing found" that way.
    pub fn capture(&self, spec: &CommandSpec) -> Result<String> {
        let child = self.spawn(spec, &mut self.detached(spec))?;
        let output = child.wait_with_output()?;
        let silent = output.stdout.is_empty() && output.stderr.trim_ascii().is_empty();
        if output
            .status
            .code()
            .is_some_and(|code| spec.is_ok(code) || silent)
        {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(self.failure(
            spec,
            output.status,
            &String::from_utf8_lossy(&output.stderr),
        ))
    }

    /// Runs a command attached to the current terminal, so it can prompt the user.
    pub fn run_interactive(&self, spec: &CommandSpec) -> Result<()> {
        let mut child = self.spawn(spec, &mut self.command(spec))?;
        let status = child.wait()?;
        self.check(spec, status, "")
    }

    /// Runs a command without a terminal, reporting each output line to `on_line`.
    ///
    /// The command runs in a process group of its own. When `cancel` is
    /// triggered the whole group gets SIGTERM, then SIGKILL after [`GRACE`];
    /// on Windows its process tree is ended. A command running as root
    /// through `pkexec` or `doas`, or as administrator, can't be stopped by us
    /// at all; it is then left to finish and its real result is returned.
    /// Outside Windows a task's root commands can be stopped, through its session.
    pub fn run_streaming(
        &self,
        spec: &CommandSpec,
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Line),
    ) -> Result<()> {
        let mut command = self.detached(spec);
        process::own_group(&mut command);
        let mut child = self.spawn(spec, &mut command)?;
        let (tx, rx) = mpsc::channel();
        if let Some(out) = child.stdout.take() {
            forward(out, Stream::Stdout, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, Stream::Stderr, tx);
        }
        let mut last_error = String::new();
        let mut forward_line = |line: Line| {
            if line.stream == Stream::Stderr {
                last_error.clone_from(&line.text);
            }
            on_line(line);
        };
        let mut stop = Stop::NotAsked;
        let status = loop {
            match stop {
                Stop::NotAsked if cancel.is_cancelled() => {
                    stop = match process::stop(&child, Signal::Terminate) {
                        Ok(()) => Stop::Terminated(Instant::now()),
                        Err(err) => {
                            tracing::warn!("could not stop {}: {err}", spec.program);
                            forward_line(Line {
                                stream: Stream::Stderr,
                                text: "upgr: this command runs as administrator and can't be \
                                       stopped from here; waiting for it to finish"
                                    .to_owned(),
                            });
                            Stop::Refused
                        }
                    };
                }
                Stop::Terminated(at) if at.elapsed() >= GRACE => {
                    process::stop(&child, Signal::Kill).ok();
                    stop = Stop::Killed;
                }
                _ => {}
            }
            match rx.recv_timeout(POLL) {
                Ok(line) => forward_line(line),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(status) = child.try_wait()? {
                        break status;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait()?,
            }
        };
        let deadline = Instant::now() + DRAIN;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left.min(POLL)) {
                Ok(line) => forward_line(line),
                Err(_) => break,
            }
        }
        if matches!(stop, Stop::Terminated(_) | Stop::Killed) {
            return Err(Error::Cancelled);
        }
        self.check(spec, status, &last_error)
    }

    fn check(&self, spec: &CommandSpec, status: ExitStatus, stderr: &str) -> Result<()> {
        match status.code() {
            Some(code) if spec.is_ok(code) => Ok(()),
            _ => Err(self.failure(spec, status, stderr)),
        }
    }

    fn failure(&self, spec: &CommandSpec, status: ExitStatus, stderr: &str) -> Error {
        let status = status.code().map_or_else(
            || "killed by a signal".to_owned(),
            |code| format!("exit code {code}"),
        );
        let detail = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty());
        Error::Failed {
            command: self.describe(spec),
            reason: match detail {
                Some(detail) => format!("{status}: {detail}"),
                None => status,
            },
        }
    }
}

/// Sends each line of `reader` to `tx` from a background thread.
///
/// Carriage returns are treated as line breaks so progress bars show their latest state.
fn forward(reader: impl Read + Send + 'static, stream: Stream, tx: mpsc::Sender<Line>) {
    thread::spawn(move || {
        for chunk in BufReader::new(reader)
            .split(b'\n')
            .map_while(std::result::Result::ok)
        {
            let text = String::from_utf8_lossy(&chunk);
            let Some(text) = text.split('\r').rev().find(|part| !part.trim().is_empty()) else {
                continue;
            };
            let line = Line {
                stream,
                text: text.to_owned(),
            };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn sh(script: &str) -> CommandSpec {
        CommandSpec::shell(script)
    }

    #[test]
    fn escalates_only_root_commands() {
        let runner = Runner::new(Some(Escalator::new("sudo")));
        let spec = CommandSpec::new("apt-get")
            .arg("update")
            .env("A", "1")
            .root();
        if cfg!(unix) {
            assert_eq!(
                runner.argv(&spec),
                ["sudo", "env", "A=1", "apt-get", "update"]
            );
            assert_eq!(runner.describe(&spec), "sudo env A=1 apt-get update");
        } else {
            // Windows' escalation tools keep the environment.
            assert_eq!(runner.argv(&spec), ["sudo", "apt-get", "update"]);
        }
        let plain = CommandSpec::new("flatpak").arg("list").env("A", "x y");
        assert_eq!(runner.argv(&plain), ["flatpak", "list"]);
        assert_eq!(runner.describe(&plain), "A='x y' flatpak list");
        assert_eq!(Runner::new(None).argv(&spec), ["apt-get", "update"]);
    }

    #[test]
    fn escalators_bring_arguments_and_environment() {
        let askpass = Escalator {
            program: "sudo".into(),
            args: vec!["-A".into()],
            env: vec![("SUDO_ASKPASS".into(), "/x/upgr".into())],
        };
        let runner = Runner::new(Some(askpass));
        let spec = CommandSpec::new("port").arg("selfupdate").root();
        assert_eq!(runner.argv(&spec), ["sudo", "-A", "port", "selfupdate"]);
        assert_eq!(runner.escalator(), Some("sudo"));
        let command = runner.command(&spec);
        assert!(
            command
                .get_envs()
                .any(|(k, v)| k == "SUDO_ASKPASS" && v == Some("/x/upgr".as_ref()))
        );
        let plain = runner.command(&CommandSpec::new("port").arg("installed"));
        assert_eq!(
            plain.get_envs().count(),
            0,
            "only escalated commands get it"
        );
    }

    #[cfg(unix)]
    #[test]
    fn captures_stdout() {
        let out = Runner::default()
            .capture(&sh("echo one; echo two"))
            .unwrap();
        assert_eq!(out, "one\ntwo\n");
    }

    #[cfg(unix)]
    #[test]
    fn silent_failure_is_empty_result() {
        let out = Runner::default().capture(&sh("exit 1")).unwrap();
        assert_eq!(out, "");
    }

    #[cfg(unix)]
    #[test]
    fn noisy_failure_is_error() {
        let err = Runner::default()
            .capture(&sh("echo partial; echo 'boom' >&2; exit 3"))
            .unwrap_err();
        assert!(err.to_string().contains("exit code 3: boom"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn honours_ok_codes() {
        let spec = sh("echo updates; exit 100").ok_codes(&[0, 100]);
        assert_eq!(Runner::default().capture(&spec).unwrap(), "updates\n");
    }

    #[test]
    fn missing_program_is_spawn_error() {
        let err = Runner::default()
            .capture(&CommandSpec::new("definitely-not-a-real-program-42"))
            .unwrap_err();
        assert!(matches!(err, Error::Spawn { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn streams_both_outputs() {
        let mut lines = Vec::new();
        Runner::default()
            .run_streaming(
                &sh("echo out; echo err >&2; printf 'a\\rb\\n'"),
                &CancelToken::default(),
                &mut |line| lines.push(line),
            )
            .unwrap();
        assert!(lines.contains(&Line {
            stream: Stream::Stdout,
            text: "out".into()
        }));
        assert!(lines.contains(&Line {
            stream: Stream::Stderr,
            text: "err".into()
        }));
        assert!(lines.iter().any(|line| line.text == "b"));
    }

    #[cfg(unix)]
    #[test]
    fn streaming_failure_reports_stderr() {
        let err = Runner::default()
            .run_streaming(
                &sh("echo nope >&2; exit 2"),
                &CancelToken::default(),
                &mut |_| {},
            )
            .unwrap_err();
        assert!(err.to_string().contains("exit code 2: nope"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn background_children_do_not_block_completion() {
        let started = std::time::Instant::now();
        let mut lines = Vec::new();
        Runner::default()
            .run_streaming(
                &sh("sleep 20 & echo done"),
                &CancelToken::default(),
                &mut |line| lines.push(line.text),
            )
            .unwrap();
        assert_eq!(lines, ["done"]);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn cancels_running_command() {
        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        let started = std::time::Instant::now();
        let result =
            Runner::default().run_streaming(&sh("echo go; sleep 30"), &cancel, &mut |_| {
                trigger.cancel();
            });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn stops_a_command_that_keeps_printing() {
        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        let started = std::time::Instant::now();
        let result = Runner::default().run_streaming(
            &sh("while :; do echo x; sleep 0.01; done"),
            &cancel,
            &mut |_| trigger.cancel(),
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn stopping_also_stops_what_the_command_started() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let script = format!(
            "(sleep 1; touch {}) & echo go; wait",
            quote(&marker.to_string_lossy())
        );
        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        let result =
            Runner::default().run_streaming(&sh(&script), &cancel, &mut |_| trigger.cancel());
        assert!(matches!(result, Err(Error::Cancelled)));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists(), "the background job outlived the stop");
    }
}

/// The same behaviour on Windows, with PowerShell scripts.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    fn ps(script: &str) -> CommandSpec {
        CommandSpec::native_shell(script)
    }

    #[test]
    fn captures_stdout() {
        let out = Runner::default().capture(&ps("'one'; 'two'")).unwrap();
        assert_eq!(out.replace("\r\n", "\n"), "one\ntwo\n");
    }

    #[test]
    fn failures_report_stderr_and_exit_codes() {
        let err = Runner::default()
            .capture(&ps("[Console]::Error.WriteLine('boom'); exit 3"))
            .unwrap_err();
        assert!(err.to_string().contains("exit code 3: boom"), "{err}");
        let spec = ps("'updates'; exit 100").ok_codes(&[0, 100]);
        assert!(Runner::default().capture(&spec).is_ok());
    }

    #[test]
    fn streams_and_cancels() {
        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        let started = Instant::now();
        let mut lines = Vec::new();
        let result = Runner::default().run_streaming(
            &ps("'go'; Start-Sleep -Seconds 30"),
            &cancel,
            &mut |line| {
                lines.push(line.text);
                trigger.cancel();
            },
        );
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert_eq!(lines, ["go"]);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn runs_batch_files_by_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("hello.cmd"), "@echo hello %1\r\n").unwrap();
        // No extension given, as with `npm` for npm.cmd: PATHEXT finds it.
        let spec = CommandSpec::new(dir.path().join("hello").to_string_lossy()).arg("there");
        let out = Runner::default().capture(&spec).unwrap();
        assert_eq!(out.trim(), "hello there");
    }
}
