// SPDX-License-Identifier: GPL-3.0-or-later

//! [`RamConnector`]: how a RAM disk's drive gets its file system (spec §5.11).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use drivemount_vfs::{ConnectError, Connector, Prompter, RemoteFs};

use crate::RamFs;

/// Hands out one [`RamFs`] for the whole mount: every [`connect`](Connector::connect) gives back the
/// same one, so nothing that looks like a reconnect could ever empty the drive. There is no
/// connection to lose: [`probe`](Connector::probe) always answers, and nothing ends the session by
/// itself (FR-RAM-12).
///
/// The file system is a loaded image when one was [installed](Self::install) before the first
/// connect, and otherwise an empty disk of the connector's size, made at that connect. Clones share
/// it, so the drive's backend can install what it loaded into the connector it gave the drive.
///
/// The file system's memory goes back when the last of the connector and the drive's own references
/// goes, which the mount manager sees to at unmount by dropping the backend (FR-RAM-10).
#[derive(Clone)]
pub struct RamConnector {
    capacity: u64,
    fs: Arc<OnceLock<Arc<RamFs>>>,
}

impl RamConnector {
    /// A disk of `capacity` bytes, empty unless an image is installed.
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        Self {
            capacity,
            fs: Arc::default(),
        }
    }

    /// The size the disk is to have.
    #[must_use]
    pub const fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Makes `fs` the drive's file system, if it has none yet.
    ///
    /// # Errors
    ///
    /// `fs` itself, once a file system has been handed out or installed.
    pub fn install(&self, fs: Arc<RamFs>) -> Result<(), Arc<RamFs>> {
        self.fs.set(fs)
    }

    /// Whether the drive has its file system: installed, or handed out.
    #[must_use]
    pub fn has_fs(&self) -> bool {
        self.fs.get().is_some()
    }

    /// The file system the drive is given; an empty disk if there is none yet.
    #[must_use]
    pub fn fs(&self) -> &Arc<RamFs> {
        self.fs.get_or_init(|| Arc::new(RamFs::new(self.capacity)))
    }
}

#[async_trait]
impl Connector for RamConnector {
    async fn connect(&self, _prompter: &dyn Prompter) -> Result<Arc<dyn RemoteFs>, ConnectError> {
        Ok(Arc::clone(self.fs()) as Arc<dyn RemoteFs>)
    }

    async fn probe(&self) -> Result<Duration, ConnectError> {
        Ok(Duration::ZERO)
    }
}
