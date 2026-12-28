// SPDX-License-Identifier: GPL-3.0-or-later

//! When a mode 2 disk saves (spec §5.11, FR-RAM-05, FR-RAM-06): one save at a time, from a
//! snapshot, on a blocking thread, and only when asked to or when something changed. Each save
//! says how far it has got, when the image on the disk was saved and why the last one failed in
//! the drive's [`RamStatus`].

use std::io;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

use drivemount_vfs::RamStatus;
use tokio::sync::{Mutex, watch};
use tokio::time::{self, MissedTickBehavior};

use crate::files::ImageFiles;
use crate::fs::RamFs;
use crate::image::{ImageHeader, ImageMeta};

/// Whether a save writes when nothing changed since the image on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saving {
    /// *Save now*: it writes whatever the disk holds.
    Always,
    /// Unmounting and the timer: nothing is written when nothing changed.
    IfChanged,
}

/// What the image on the disk holds, as far as saving goes.
#[derive(Debug, Clone, Copy)]
struct OnDisk {
    /// The file system's change counter when its snapshot was taken.
    changes: u64,
    /// Its generation, 0 for none: the next save is one more.
    generation: u64,
}

/// Saves one disk's image. It is shared by the drive's unmount, its timer and *Save now*; a save
/// asked for while another writes waits for it, then writes only what it has to (spec §5.11).
///
/// While the drive is up, Windows' cache holds what programs last wrote to files they still have
/// open, for up to a minute. So each save first has that written to the file system
/// ([`flush_first`](Self::flush_first)): the image would otherwise have such a file at its new size,
/// with old contents or zeros in it.
pub struct Saver {
    files: ImageFiles,
    fs: Arc<RamFs>,
    status: watch::Sender<RamStatus>,
    /// Held for the whole of a save, writing included, even when the caller stops waiting.
    on_disk: Arc<Mutex<OnDisk>>,
    flush: std::sync::Mutex<Option<Flush>>,
}

/// Has Windows write its cache of the drive to the file system. Blocks.
pub type Flush = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

impl Saver {
    /// Saves `fs` as `files`, saying how it goes in `status`. `loaded` is the header of the image
    /// `fs` was loaded from, `None` when it started empty. `fs` must have changed nothing since.
    #[must_use]
    pub fn new(
        files: ImageFiles,
        fs: Arc<RamFs>,
        status: watch::Sender<RamStatus>,
        loaded: Option<&ImageHeader>,
    ) -> Self {
        let on_disk = OnDisk {
            changes: fs.changes(),
            generation: loaded.map_or(0, |header| header.generation),
        };
        let last_saved = loaded.map(|header| header.saved_at);
        status.send_modify(|status| status.last_saved = last_saved);
        Self {
            files,
            fs,
            status,
            on_disk: Arc::new(Mutex::new(on_disk)),
            flush: std::sync::Mutex::new(None),
        }
    }

    /// What each save does before it looks at the file system, while the drive is up; `None` once it
    /// is about to go, as its letter may then be another drive's.
    pub fn flush_first(&self, flush: Option<Flush>) {
        *self.flush.lock().unwrap_or_else(PoisonError::into_inner) = flush;
    }

    /// The files it saves to.
    #[must_use]
    pub const fn files(&self) -> &ImageFiles {
        &self.files
    }

    /// Saves the disk as it is now, once any save under way has finished, and gives the time the
    /// image was taken at; `None` when [`Saving::IfChanged`] found nothing to save. File
    /// operations wait only while the snapshot is taken. If the caller stops waiting, the save
    /// still runs to its end, and the next waits for it.
    ///
    /// # Errors
    ///
    /// What the disk said. The previous image stays, and the status has the reason until a save
    /// works (FR-RAM-06).
    pub async fn save(&self, saving: Saving) -> io::Result<Option<SystemTime>> {
        let on_disk = Arc::clone(&self.on_disk).lock_owned().await;
        let flush = self
            .flush
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let (files, status) = (self.files.clone(), self.status.clone());
        let fs = Arc::clone(&self.fs);
        // Everything from here is on the blocking thread, lock and all, so that dropping this
        // future leaves no half-done save for the next to run into.
        let saved = tokio::task::spawn_blocking(move || {
            let mut on_disk = on_disk;
            if let Some(Err(error)) = flush.map(|flush| flush()) {
                // What did reach the file system is still worth saving.
                tracing::warn!(%error, "the image may miss the last writes to files still open");
            }
            let snapshot = fs.snapshot();
            let changes = snapshot.changes();
            if saving == Saving::IfChanged && changes == on_disk.changes {
                return Ok(None);
            }
            let saved_at = SystemTime::now();
            let meta = ImageMeta {
                capacity: fs.capacity(),
                generation: on_disk.generation + 1,
                saved_at,
            };
            let mut shown = 0;
            status.send_modify(|status| status.saving = Some(0));
            let written = files.save(&snapshot, meta, |progress| {
                let percent = progress.percent();
                if percent != shown {
                    shown = percent;
                    status.send_modify(|status| status.saving = Some(percent));
                }
            });
            let written = match written {
                Ok(length) => {
                    *on_disk = OnDisk {
                        changes,
                        generation: meta.generation,
                    };
                    tracing::info!(
                        generation = meta.generation,
                        bytes = length,
                        held_lock_for = ?snapshot.held_lock_for(),
                        "saved the RAM disk's image"
                    );
                    status.send_modify(|status| {
                        status.saving = None;
                        status.last_saved = Some(saved_at);
                        status.save_failed = None;
                    });
                    Ok(Some(saved_at))
                }
                Err(error) => {
                    tracing::warn!(%error, image = %files.image().display(), "the RAM disk's image could not be saved");
                    let reason = save_reason(&error);
                    status.send_modify(|status| {
                        status.saving = None;
                        status.save_failed = Some(reason);
                    });
                    Err(error)
                }
            };
            drop(on_disk);
            written
        })
        .await;
        saved.map_err(|error| io::Error::other(format!("saving the image: {error}")))?
    }

    /// Saves every `period` while something changed, from `period` after now, until the result is
    /// dropped. A save under way when it is dropped runs to its end. Failures are in the status and
    /// the log; the next tick tries again.
    #[must_use]
    pub fn every(saver: Arc<Self>, period: Duration) -> Timer {
        let (stop, mut stopped) = watch::channel(());
        tokio::spawn(async move {
            let mut ticks = time::interval_at(time::Instant::now() + period, period);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    // Dropped as a tick was due: no more saves, as nobody may want one now.
                    biased;
                    _ = stopped.changed() => return,
                    _ = ticks.tick() => {
                        // A failure is in the status, for the row.
                        let _ = saver.save(Saving::IfChanged).await;
                    }
                }
            }
        });
        Timer { _stop: stop }
    }
}

/// A disk's save timer (FR-RAM-03): it stops when dropped.
#[derive(Debug)]
pub struct Timer {
    _stop: watch::Sender<()>,
}

/// Windows' words for why a save failed, for "R: could not be saved: {reason}." (spec §7.8): its
/// message without the error number or the final full stop, starting in lower case.
#[must_use]
pub fn save_reason(error: &io::Error) -> String {
    let text = error.to_string();
    let text = match text.rfind(" (os error ") {
        Some(at) if text.ends_with(')') => &text[..at],
        _ => &text,
    };
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_windows_words_in_a_sentence() {
        let full = io::Error::other("There is not enough space on the disk. (os error 112)");
        assert_eq!(save_reason(&full), "there is not enough space on the disk");
        let plain = io::Error::other("Access is denied.");
        assert_eq!(save_reason(&plain), "access is denied");
        assert_eq!(save_reason(&io::Error::other("")), "");
    }
}
