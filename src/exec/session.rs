//! Asking for root once per task instead of once per command.
//!
//! A task's commands don't start the escalation program themselves. Its
//! runner puts a link named after it (`pkexec`, `sudo`...) first in their
//! `PATH`, leading back to upgr, and starts root commands by that name.
//! Whatever escalates on its own goes the same way: an AUR helper that
//! installs each package it builds, or a source's script. Started under that
//! name, upgr is a [`stand_in`]: it sends its command and its standard input,
//! output and error to the task, and exits as the command did.
//!
//! The first command to arrive makes the task start `upgr elevate` through
//! the real escalation program, which asks for the password. That helper
//! ([`serve`]) runs the task's root commands until the task ends.
//!
//! Like sudo remembering a password for a few minutes, this lets anything
//! running as the user reach root without asking while the task lasts:
//! the session's directory is the user's alone, and goes with the task.

use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, BufRead, BufReader, IoSlice, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use rustix::process::{Pid, Signal, kill_process_group};

use super::{Escalator, POLL};

/// Tells a task's commands where its stand-ins connect.
const SOCKET_VAR: &str = "UPGR_ROOT_SESSION";

// Apple's systems can't mark descriptors close-on-exec as they arrive, so
// `receive_fds` does it right after.
#[cfg(not(target_vendor = "apple"))]
const RECV_FLAGS: RecvFlags = RecvFlags::CMSG_CLOEXEC;
#[cfg(target_vendor = "apple")]
const RECV_FLAGS: RecvFlags = RecvFlags::empty();

/// One task's way to root. Nothing is asked for until a command needs it.
#[derive(Debug)]
pub(crate) struct Session {
    dir: PathBuf,
    /// `PATH` for the task's commands, with the stand-in first.
    path: OsString,
    stop: Arc<AtomicBool>,
    relay: Option<JoinHandle<()>>,
}

impl Session {
    /// Sets up a session that reaches root through `escalator`.
    pub(crate) fn open(escalator: &Escalator) -> io::Result<Self> {
        static OPENED: AtomicU32 = AtomicU32::new(0);
        let name = Path::new(&escalator.program)
            .file_name()
            .ok_or_else(|| io::Error::other("the escalation program has no name"))?;
        let dir = dirs::runtime_dir()
            .unwrap_or_else(env::temp_dir)
            .join(format!(
                "upgr-root-{}-{}",
                std::process::id(),
                OPENED.fetch_add(1, Ordering::Relaxed)
            ));
        // The user's alone, and never one that is already there.
        DirBuilder::new().mode(0o700).create(&dir)?;
        let bin = dir.join("bin");
        let mut session = Self {
            dir,
            path: OsString::new(),
            stop: Arc::default(),
            relay: None,
        };
        let path = env::var_os("PATH").unwrap_or_default();
        session.path = env::join_paths([bin.clone()].into_iter().chain(env::split_paths(&path)))
            .map_err(io::Error::other)?;
        let exe = env::current_exe()?;
        fs::create_dir(&bin)?;
        symlink(&exe, bin.join(name))?;
        let listener = UnixListener::bind(session.socket())?;
        let relay = Relay {
            escalator: escalator.clone(),
            exe,
            dir: session.dir.clone(),
            stop: Arc::clone(&session.stop),
        };
        session.relay = Some(
            thread::Builder::new()
                .name("root relay".into())
                .spawn(move || relay.serve(listener))?,
        );
        Ok(session)
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("socket")
    }

    /// The environment that leads a command's escalation through the session.
    pub(crate) fn env(&self) -> [(&'static str, OsString); 2] {
        [
            ("PATH", self.path.clone()),
            (SOCKET_VAR, self.socket().into_os_string()),
        ]
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(relay) = self.relay.take() {
            self.stop.store(true, Ordering::Relaxed);
            // Wakes the relay if it is waiting for a stand-in.
            UnixStream::connect(self.socket()).ok();
            relay.join().ok();
        }
        fs::remove_dir_all(&self.dir).ok();
    }
}

/// The task's end: hands each stand-in to the root helper, starting it the
/// first time one arrives.
struct Relay {
    escalator: Escalator,
    exe: PathBuf,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
}

/// The root helper, and the connection the task hands stand-ins over.
struct Helper {
    control: UnixStream,
    process: Child,
}

impl Relay {
    fn serve(self, listener: UnixListener) {
        // Kept for the whole task, refusal included: a cancelled password
        // window isn't followed by another for each remaining command.
        let mut helper: Option<Result<Helper, String>> = None;
        for client in listener.incoming() {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let Ok(client) = client else { continue };
            let handed = match helper.get_or_insert_with(|| self.start()) {
                Ok(helper) => send_fds(&helper.control, &[client.as_fd()])
                    .map_err(|err| format!("lost the root helper: {err}")),
                Err(reason) => Err(reason.clone()),
            };
            if let Err(reason) = handed {
                reply(&client, 1, Some(&reason)).ok();
            }
        }
        if let Some(Ok(Helper {
            control,
            mut process,
        })) = helper
        {
            // The helper exits when the task lets go of it.
            drop(control);
            process.wait().ok();
        }
    }

    /// Starts the root helper through the escalation program, which asks
    /// for the password, and waits for the helper to connect.
    fn start(&self) -> Result<Helper, String> {
        let address = self.dir.join("elevate");
        let listener = UnixListener::bind(&address)
            .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
            .map_err(|err| format!("couldn't get ready to ask for root: {err}"))?;
        let program = &self.escalator.program;
        let mut command = Command::new(program);
        command
            .args(&self.escalator.args)
            .envs(self.escalator.env.iter().map(|(k, v)| (k, v)));
        if program == "sudo" {
            // Otherwise sudo remembers the password past the end of the task.
            command.arg("-k");
        }
        let mut process = command
            .arg(&self.exe)
            .arg("elevate")
            .arg(&address)
            .spawn()
            .map_err(|err| format!("couldn't start {program}: {err}"))?;
        let connected = loop {
            match listener.accept() {
                Ok((control, _)) => break control.set_nonblocking(false).map(|()| control),
                Err(err) if err.kind() != io::ErrorKind::WouldBlock => break Err(err),
                Err(_) => {}
            }
            if let Ok(Some(status)) = process.try_wait() {
                fs::remove_file(&address).ok();
                return Err(format!(
                    "administrator access was not granted ({program} {status})"
                ));
            }
            if self.stop.load(Ordering::Relaxed) {
                break Err(io::ErrorKind::Interrupted.into());
            }
            thread::sleep(POLL);
        };
        fs::remove_file(&address).ok();
        match connected {
            Ok(control) => Ok(Helper { control, process }),
            Err(err) => {
                // Also closes a password window nobody is waiting on.
                process.kill().ok();
                process.wait().ok();
                Err(format!("couldn't reach the root helper: {err}"))
            }
        }
    }
}

/// Runs as root for one task, as `upgr elevate`: connects to the task at
/// `address`, then runs the command of each stand-in it hands over, until
/// the task closes the connection.
pub(crate) fn serve(address: &Path) -> io::Result<()> {
    let control = UnixStream::connect(address)?;
    thread::scope(|scope| {
        while let Some([client]) = receive_fds(&control)? {
            scope.spawn(move || run_for(&UnixStream::from(client)));
        }
        Ok(())
    })
}

/// Runs one stand-in's command and tells it how that went.
fn run_for(client: &UnixStream) {
    let (code, message) = match run_request(client) {
        Ok(code) => (code, None),
        Err(err) => (1, Some(err.to_string())),
    };
    reply(client, code, message.as_deref()).ok();
}

fn run_request(client: &UnixStream) -> io::Result<i32> {
    let Some([stdin, stdout, stderr]) = receive_fds(client)? else {
        return Err(io::ErrorKind::UnexpectedEof.into());
    };
    let mut request = BufReader::new(client);
    let cwd = PathBuf::from(field(&mut request)?);
    let count: usize = field(&mut request)?
        .to_str()
        .and_then(|count| count.parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed request"))?;
    let words = (0..count)
        .map(|_| field(&mut request))
        .collect::<io::Result<Vec<_>>>()?;
    let Some((program, args)) = words.split_first() else {
        // `sudo -v`: the stand-in only wanted root to be there.
        return Ok(0);
    };
    client.set_nonblocking(true)?;
    // Stopped while the password was being asked for: then don't run it.
    if left(client) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut child = Command::new(program)
        .args(args)
        .current_dir(if cwd.is_dir() { &cwd } else { Path::new("/") })
        .stdin(stdin)
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("couldn't run {}: {err}", program.to_string_lossy()),
            )
        })?;
    let mut stopping = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if !stopping && left(client) {
            // The stand-in was stopped, so stop what it asked for too.
            kill_process_group(Pid::from_child(&child), Signal::TERM).ok();
            stopping = true;
        }
        thread::sleep(POLL);
    };
    client.set_nonblocking(false)?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

/// Whether the stand-in at the other end of non-blocking `client` has gone.
fn left(mut client: &UnixStream) -> bool {
    !matches!(client.read(&mut [0]), Err(err) if err.kind() == io::ErrorKind::WouldBlock)
}

/// When a task started this process under the name of its escalation
/// program, runs the command it was given as root through the task, and
/// returns how that went. `None` when upgr was started as itself.
pub(crate) fn stand_in() -> Option<ExitCode> {
    let socket = env::var_os(SOCKET_VAR)?;
    let mut args = env::args_os();
    let name = PathBuf::from(args.next()?);
    // macOS gives the path upgr was started by, so the link is resolved here.
    let exe = fs::canonicalize(env::current_exe().ok()?).ok()?;
    if name.file_name() == exe.file_name() {
        return None;
    }
    let args: Vec<OsString> = args.collect();
    // AUR helpers' sudo loops call `sudo -v`, which runs nothing.
    let command = if args == ["-v"] { &[] } else { &args[..] };
    let stdio = (io::stdin(), io::stdout(), io::stderr());
    let stdio = [stdio.0.as_fd(), stdio.1.as_fd(), stdio.2.as_fd()];
    let (code, message) = request(Path::new(&socket), stdio, command).unwrap_or_else(|err| {
        (
            1,
            Some(format!("lost the task that needs root for this: {err}")),
        )
    });
    if let Some(message) = message {
        eprintln!("upgr: {message}");
    }
    Some(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// Asks the task at `socket` to run `command` as root with `stdio`, and
/// returns its exit code with anything the task had to say.
fn request(
    socket: &Path,
    stdio: [BorrowedFd<'_>; 3],
    command: &[OsString],
) -> io::Result<(i32, Option<String>)> {
    let mut stream = UnixStream::connect(socket)?;
    send_fds(&stream, &stdio)?;
    let cwd = env::current_dir().unwrap_or_else(|_| "/".into());
    stream.write_all(&encode(&cwd, command))?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    let (code, message) = match reply.trim_end().split_once(' ') {
        Some((code, message)) => (code, Some(message.to_owned())),
        None => (reply.trim_end(), None),
    };
    let code = code
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::UnexpectedEof, "the root helper quit"))?;
    Ok((code, message))
}

/// A request's fields, each ending in a NUL: the directory to run in, the
/// number of words, then the words.
fn encode(cwd: &Path, command: &[OsString]) -> Vec<u8> {
    let count = OsString::from(command.len().to_string());
    let mut bytes = Vec::new();
    for field in [cwd.as_os_str(), &count]
        .into_iter()
        .chain(command.iter().map(OsString::as_os_str))
    {
        bytes.extend_from_slice(field.as_bytes());
        bytes.push(0);
    }
    bytes
}

fn field(request: &mut impl BufRead) -> io::Result<OsString> {
    let mut bytes = Vec::new();
    request.read_until(0, &mut bytes)?;
    if bytes.pop() != Some(0) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(OsString::from_vec(bytes))
}

/// An exit code, and a message for the stand-in to print.
fn reply(mut client: &UnixStream, code: i32, message: Option<&str>) -> io::Result<()> {
    match message {
        Some(message) => writeln!(client, "{code} {}", message.replace('\n', " ")),
        None => writeln!(client, "{code}"),
    }
}

/// Sends a byte carrying `fds`, at most three.
fn send_fds(socket: &UnixStream, fds: &[BorrowedFd<'_>]) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(3))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    ancillary.push(SendAncillaryMessage::ScmRights(fds));
    sendmsg(
        socket,
        &[IoSlice::new(&[0])],
        &mut ancillary,
        SendFlags::empty(),
    )?;
    Ok(())
}

/// Receives what [`send_fds`] sent, or `None` once the other end has closed.
fn receive_fds<const N: usize>(socket: &UnixStream) -> io::Result<Option<[OwnedFd; N]>> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(3))];
    let mut ancillary = RecvAncillaryBuffer::new(&mut space);
    let mut byte = [0];
    let received = recvmsg(
        socket,
        &mut [IoSliceMut::new(&mut byte)],
        &mut ancillary,
        RECV_FLAGS,
    )?;
    if received.bytes == 0 {
        return Ok(None);
    }
    let fds: Vec<OwnedFd> = ancillary
        .drain()
        .flat_map(|message| match message {
            RecvAncillaryMessage::ScmRights(fds) => fds.collect(),
            _ => Vec::new(),
        })
        .collect();
    #[cfg(target_vendor = "apple")]
    for fd in &fds {
        rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC)?;
    }
    fds.try_into()
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unexpected descriptors"))
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, Instant};

    use super::*;

    /// A helper's side for one stand-in, in a thread instead of as root.
    fn helper(dir: &Path) -> (PathBuf, JoinHandle<()>) {
        let socket = dir.join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let thread = thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            run_for(&client);
        });
        (socket, thread)
    }

    fn words(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn runs_the_command_with_the_stand_ins_output() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, helper) = helper(dir.path());
        let (mut out, out_writer) = io::pipe().unwrap();
        let (mut err, err_writer) = io::pipe().unwrap();
        let null = File::open("/dev/null").unwrap();
        let reply = request(
            &socket,
            [null.as_fd(), out_writer.as_fd(), err_writer.as_fd()],
            &words(&["sh", "-c", "echo \"$0\"; pwd >&2; exit 3", "two words"]),
        )
        .unwrap();
        helper.join().unwrap();
        drop((out_writer, err_writer));
        assert_eq!(reply, (3, None));
        let mut text = String::new();
        out.read_to_string(&mut text).unwrap();
        assert_eq!(text, "two words\n");
        text.clear();
        err.read_to_string(&mut text).unwrap();
        assert_eq!(Path::new(text.trim()), env::current_dir().unwrap());
    }

    #[test]
    fn explains_what_it_couldnt_run() {
        let dir = tempfile::tempdir().unwrap();
        let null = File::open("/dev/null").unwrap();
        let stdio = [null.as_fd(), null.as_fd(), null.as_fd()];
        let (socket, helper) = self::helper(dir.path());
        let (code, message) = request(
            &socket,
            stdio,
            &words(&["definitely-not-a-real-program-42"]),
        )
        .unwrap();
        helper.join().unwrap();
        assert_eq!(code, 1);
        assert!(message.unwrap().contains("couldn't run definitely-not"));
        fs::remove_file(&socket).unwrap();
        let (socket, helper) = self::helper(dir.path());
        assert_eq!(request(&socket, stdio, &[]).unwrap(), (0, None), "sudo -v");
        helper.join().unwrap();
    }

    #[test]
    fn a_stopped_stand_in_stops_its_command() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let started = Instant::now();
        let helper = thread::spawn(move || run_for(&theirs));
        let null = File::open("/dev/null").unwrap();
        send_fds(&ours, &[null.as_fd(), null.as_fd(), null.as_fd()]).unwrap();
        (&ours)
            .write_all(&encode(Path::new("/"), &words(&["sleep", "30"])))
            .unwrap();
        thread::sleep(Duration::from_millis(300));
        drop(ours);
        helper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn requests_keep_every_byte() {
        let command = vec![
            OsString::from(""),
            OsString::from_vec(b"\xff not utf-8".to_vec()),
        ];
        let bytes = encode(Path::new("/tmp"), &command);
        let mut reader = &bytes[..];
        assert_eq!(field(&mut reader).unwrap(), "/tmp");
        assert_eq!(field(&mut reader).unwrap(), "2");
        assert_eq!(field(&mut reader).unwrap(), command[0]);
        assert_eq!(field(&mut reader).unwrap(), command[1]);
        assert!(field(&mut reader).is_err());
    }
}
