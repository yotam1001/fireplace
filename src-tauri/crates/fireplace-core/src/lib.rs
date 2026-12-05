//! Core logic for Fireplace: the game library, folder scanning, save-folder suggestions,
//! the backup archive format, backup destinations (local folder and Google Drive) and
//! Google OAuth. Nothing in this crate depends on Tauri or on any UI.

pub mod achievements;
pub mod archive;
pub mod artwork;
pub mod backup;
pub mod cleanup;
pub mod drive;
pub mod emulators;
pub mod error;
pub mod fsutil;
pub mod gamefiles;
pub mod hashcache;
pub mod http;
pub mod launching;
pub mod library;
pub mod model;
pub mod oauth;
pub mod paths;
pub mod provider;
pub mod scan;
pub mod snapshot;
pub mod spotted;
pub mod suggest;

/// An in-memory Google for tests. Compiled for this crate's own tests, and for other
/// crates' tests through the `test-support` feature; never part of the app.
#[cfg(any(test, feature = "test-support"))]
pub mod fake_drive;

/// Byte counting for the "bytes moved" measurements. Test-only, like `fake_drive`.
#[cfg(any(test, feature = "test-support"))]
pub mod metered;

pub use error::{Error, Result};
