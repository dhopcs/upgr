//! Messages between the app window and the background service, over unix
//! sockets, or on Windows named pipes.
//!
//! Each message is one JSON line on a fresh connection, answered by `ok`.
//! A socket that accepts connections also proves its owner is alive, which
//! keeps both processes single-instance.

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(crate) use interprocess::local_socket::Listener;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::automation::TaskEvent;

/// How long to wait for the other side.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Requests to the background service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub(crate) enum ToDaemon {
    /// Are you there?
    Ping,
    /// The config file changed.
    Reload,
    /// Look for updates now.
    Check,
    /// Run one automation now, regardless of its trigger and conditions.
    Run { rule: String },
    /// Pause or resume automations.
    Pause { paused: bool },
    /// A task started in the app finished.
    Finished { event: TaskEvent },
    /// Stop running.
    Quit,
}

/// Requests to the app window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub(crate) enum ToGui {
    /// Come to the front on a page.
    Show { page: Page },
    /// Come to the front and ask to confirm upgrading these sources.
    Review {
        /// Source ids; empty means everything.
        sources: Vec<String>,
    },
    /// These sources changed in the background; reload their lists.
    Reload { sources: Vec<String> },
    /// Close the window, as if its close button was pressed.
    Quit,
}

/// Pages the service can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Page {
    /// Whatever was showing.
    Current,
    /// Pending updates.
    Updates,
    /// Tasks and their output.
    Activity,
    /// Rules and recent automatic runs.
    Automations,
}

/// The socket's name. Named pipes live in a namespace of their own rather
/// than in a directory, so on Windows the path becomes a name, the same in every
/// build of upgr.
fn name(socket: &Path) -> io::Result<Name<'static>> {
    #[cfg(windows)]
    {
        use interprocess::local_socket::GenericNamespaced;
        // FNV-1a, which unlike std's hasher never changes between releases.
        let hash = socket
            .to_string_lossy()
            .to_lowercase()
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
        format!("upgr-{hash:016x}").to_ns_name::<GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        use interprocess::local_socket::GenericFilePath;
        socket.to_path_buf().to_fs_name::<GenericFilePath>()
    }
}

/// Sends `message` to whoever listens on `socket` and waits for the acknowledgement.
pub(crate) fn send<T: Serialize>(socket: &Path, message: &T) -> io::Result<()> {
    let name = name(socket)?;
    let mut line = serde_json::to_string(message).map_err(io::Error::other)?;
    line.push('\n');
    // Named pipes take no timeouts, so the exchange runs on a thread of its
    // own that is left behind if the other side hangs.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let exchange = || -> io::Result<String> {
            let mut stream = Stream::connect(name)?;
            stream.write_all(line.as_bytes())?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply)?;
            Ok(reply)
        };
        tx.send(exchange()).ok();
    });
    let reply = rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no answer"))??;
    if reply.trim() == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(format!("unexpected reply {reply:?}")))
    }
}

/// Listens on `socket`, unless a live process already does: then `None`.
///
/// A socket file left behind by a process that died is replaced.
pub(crate) fn bind(socket: &Path) -> io::Result<Option<Listener>> {
    if Stream::connect(name(socket)?).is_ok() {
        return Ok(None);
    }
    if let Some(dir) = socket.parent() {
        super::private_dir(dir)?;
    }
    match ListenerOptions::new()
        .name(name(socket)?)
        .try_overwrite(true)
        .create_sync()
    {
        Ok(listener) => Ok(Some(listener)),
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => Ok(None),
        Err(err) => Err(err),
    }
}

/// Accepts messages on background threads, handing each to `handle` in turn.
pub(crate) fn serve<T, F>(listener: Listener, mut handle: F)
where
    T: DeserializeOwned + Send + 'static,
    F: FnMut(T) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<T>();
    thread::spawn(move || {
        for message in rx {
            handle(message);
        }
    });
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let tx = tx.clone();
            // A thread each, so a client that never writes holds up no one.
            thread::spawn(move || match receive::<T>(stream) {
                Ok(message) => {
                    tx.send(message).ok();
                }
                Err(err) => tracing::debug!("ignored a message: {err}"),
            });
        }
    });
}

fn receive<T: DeserializeOwned>(stream: Stream) -> io::Result<T> {
    // Unsupported for named pipes, where a silent client keeps its thread.
    stream.set_recv_timeout(Some(TIMEOUT)).ok();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let message = serde_json::from_str(&line).map_err(io::Error::other)?;
    reader.into_inner().write_all(b"ok\n")?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn delivers_messages_and_stays_single_instance() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("nested/test.sock");
        assert!(
            send(&socket, &ToDaemon::Ping).is_err(),
            "nobody listens yet"
        );

        let listener = bind(&socket).unwrap().unwrap();
        assert!(bind(&socket).unwrap().is_none(), "already owned");
        let (tx, rx) = mpsc::channel();
        serve(listener, move |message: ToDaemon| {
            tx.send(message).ok();
        });
        let message = ToDaemon::Run {
            rule: "check".into(),
        };
        send(&socket, &message).unwrap();
        assert_eq!(rx.recv_timeout(TIMEOUT).ok(), Some(message));
    }

    #[cfg(unix)]
    #[test]
    fn replaces_stale_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stale.sock");
        // Not a UnixListener: another test forking at the wrong moment keeps
        // a copy of it listening until the child execs, and then the socket
        // looks live. A datagram socket never accepts a stream connection.
        drop(std::os::unix::net::UnixDatagram::bind(&socket).unwrap());
        assert!(socket.exists());
        assert!(bind(&socket).unwrap().is_some());
    }

    #[test]
    fn messages_are_readable_json() {
        let text = serde_json::to_string(&ToGui::Show {
            page: Page::Updates,
        })
        .unwrap();
        assert_eq!(text, r#"{"do":"show","page":"updates"}"#);
    }
}
