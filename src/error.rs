//! The crate-wide error type.

use std::io;
use std::path::PathBuf;

use crate::manager::OpKind;

/// Everything that can go wrong while managing packages.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No manager with this id is registered.
    #[error("unknown source `{0}` (see `upgr sources`)")]
    UnknownManager(String),

    /// The manager is registered but its program is not installed.
    #[error("{0} is not installed on this system")]
    Unavailable(String),

    /// The manager cannot perform this kind of operation.
    #[error("{manager} does not support `{op}`")]
    Unsupported {
        /// Manager id.
        manager: String,
        /// The rejected operation.
        op: OpKind,
    },

    /// A package name that could be mistaken for a flag or is otherwise unsafe.
    #[error("invalid package name `{0}`")]
    InvalidPackage(String),

    /// Malformed user input.
    #[error("{0}")]
    InvalidInput(String),

    /// A custom source, git repository or release in the config can't be set up.
    #[error("{0}")]
    InvalidSource(String),

    /// The program could not be started at all.
    #[error("failed to start `{command}`: {source}")]
    Spawn {
        /// The command line as shown to users.
        command: String,
        /// The underlying OS error.
        #[source]
        source: io::Error,
    },

    /// The program ran but reported failure.
    #[error("`{command}` failed: {reason}")]
    Failed {
        /// The command line as shown to users.
        command: String,
        /// Exit status and the most relevant line of error output.
        reason: String,
    },

    /// The user cancelled a running command.
    #[error("cancelled")]
    Cancelled,

    /// The configuration file is unreadable or invalid.
    #[error("{}: {message}", path.display())]
    Config {
        /// Path of the offending file.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },

    /// Any other I/O failure.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Result alias using [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
