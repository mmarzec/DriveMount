// SPDX-License-Identifier: GPL-3.0-or-later

//! [`RamConnector`]: how a RAM disk's drive gets its file system (spec §5.11).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use drivemount_vfs::{ConnectError, Connector, Prompter, RemoteFs};

use crate::RamFs;

/// Hands out one [`RamFs`] for the whole mount: every [`connect`](Connector::connect) gives back the
/// same one, so nothing that looks like a reconnect could ever empty the drive. There is no
/// connection to lose: [`probe`](Connector::probe) always answers, and nothing ends the session by
/// itself (FR-RAM-12).
///
/// The file system's memory goes back when the last of the connector and the drive's own references
/// goes, which the mount manager sees to at unmount by dropping the backend (FR-RAM-10).
pub struct RamConnector {
    fs: Arc<RamFs>,
}

impl RamConnector {
    /// An empty disk of `capacity` bytes.
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        Self {
            fs: Arc::new(RamFs::new(capacity)),
        }
    }

    /// The file system the drive is given.
    #[must_use]
    pub const fn fs(&self) -> &Arc<RamFs> {
        &self.fs
    }
}

#[async_trait]
impl Connector for RamConnector {
    async fn connect(&self, _prompter: &dyn Prompter) -> Result<Arc<dyn RemoteFs>, ConnectError> {
        Ok(Arc::clone(&self.fs) as Arc<dyn RemoteFs>)
    }

    async fn probe(&self) -> Result<Duration, ConnectError> {
        Ok(Duration::ZERO)
    }
}
