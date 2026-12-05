//! One error type for the whole core crate.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The caller passed something invalid. The message is safe to show as-is.
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Io(#[from] io::Error),
    /// The remote could not be reached at all (offline, DNS, timeout).
    #[error("{0}")]
    Network(String),
    /// The stored sign-in no longer works; the user has to reconnect.
    #[error("{0}")]
    Auth(String),
    #[error("Google Drive is not connected. Connect it in Settings.")]
    NotConnected,
    /// No backup destination has been chosen yet (e.g. no backup folder is set).
    #[error("{0}")]
    NotConfigured(String),
    /// The destination is set up but cannot be reached right now (e.g. the drive that
    /// holds the backup folder is unplugged, or it cannot be written to).
    #[error("{0}")]
    Unreachable(String),
    /// The remote answered with an error status.
    #[error("{message}")]
    Remote { status: u16, message: String },
    #[error("{0}")]
    Archive(String),
    /// A backup cannot be sent: content it counts on is neither on this PC nor at the
    /// destination any more (another PC's clean-up removed it). The backup has to be
    /// worked out again from the save files ([`crate::backup::repair_queued`]).
    #[error("{0}")]
    MissingBlobs(String),
    /// Clean-up of stored files was refused because a file that looks like a backup
    /// (its path relative to the destination, e.g. `Game/2026….snapshot.json`) could not
    /// be read: it might need any of them.
    #[error("The backup file \"{0}\" could not be read (it may still be syncing, be in use, or be damaged), so no stored files were cleaned up.")]
    UnreadableBackup(String),
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn validation(msg: impl Into<String>) -> Self {
        Error::Validation(msg.into())
    }

    /// True when the failure is about reaching or talking to the backup destination,
    /// so a finished backup zip is worth keeping locally for a later upload.
    pub fn is_destination_failure(&self) -> bool {
        matches!(
            self,
            Error::Network(_) | Error::Auth(_) | Error::Remote { .. } | Error::NotConnected | Error::NotConfigured(_) | Error::Unreachable(_)
        )
    }

    /// True when the file asked for is not there (deleted, or never stored): a missing
    /// local file, or Drive's "not found".
    pub fn is_not_found(&self) -> bool {
        match self {
            Error::Io(e) => e.kind() == io::ErrorKind::NotFound,
            Error::Remote { status, .. } => *status == 404,
            _ => false,
        }
    }

    /// True when no destination is set up at all, as opposed to one that is failing.
    pub fn is_not_set_up(&self) -> bool {
        matches!(self, Error::NotConnected | Error::NotConfigured(_))
    }

    /// True when the failure affects every game alike (offline, signed out, drive
    /// unplugged), so trying the next upload would only fail the same way.
    pub fn is_destination_wide(&self) -> bool {
        matches!(self, Error::Network(_) | Error::Auth(_) | Error::NotConnected | Error::NotConfigured(_) | Error::Unreachable(_))
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        match e {
            zip::result::ZipError::Io(io) => Error::Io(io),
            other => Error::Archive(format!("Backup archive problem: {other}")),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Other(format!("Invalid JSON: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
