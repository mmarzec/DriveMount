// SPDX-License-Identifier: GPL-3.0-or-later

//! A copy of a [`RamFs`](crate::RamFs) tree at one moment, sharing its file data.

use std::sync::Arc;
use std::time::Duration;

use drivemount_vfs::Attr;

use crate::pages::Pages;

/// The tree of a [`RamFs`](crate::RamFs) at one moment, from [`RamFs::snapshot`](crate::RamFs::snapshot).
///
/// The entries are in the order an image stores them (ADR-0006): the root first, each directory
/// before what it holds. An entry's id is its index. The file data is shared with the file system
/// and is not copied; the file system copies a page before changing it, so the snapshot keeps
/// what was there when it was taken, however long it is held.
pub struct Snapshot {
    changes: u64,
    entries: Vec<SnapshotEntry>,
    held: Duration,
}

impl Snapshot {
    pub(crate) fn new(changes: u64, entries: Vec<SnapshotEntry>, held: Duration) -> Self {
        Self {
            changes,
            entries,
            held,
        }
    }

    /// How long taking it held the file system's lock, which held writes up for as long: a pointer
    /// per 256 entries is copied under it, and the tree is read after (spec §5.11, FR-RAM-05).
    #[must_use]
    pub fn held_lock_for(&self) -> Duration {
        self.held
    }

    /// [`RamFs::changes`](crate::RamFs::changes) when the snapshot was taken. A save made from it
    /// holds every change up to this count.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Every directory and file, the root first, a parent before its children.
    #[must_use]
    pub fn entries(&self) -> &[SnapshotEntry] {
        &self.entries
    }

    /// The bytes of file data, which is what the pages hold, not the files' logical sizes.
    #[must_use]
    pub fn data_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter_map(|entry| entry.pages.as_ref())
            .map(Pages::bytes)
            .sum()
    }
}

/// One directory or file of a [`Snapshot`].
pub struct SnapshotEntry {
    parent: usize,
    name: Arc<str>,
    attr: Attr,
    /// `None` for a directory.
    pages: Option<Pages>,
}

impl SnapshotEntry {
    pub(crate) fn new(parent: usize, name: Arc<str>, attr: Attr, pages: Option<Pages>) -> Self {
        Self {
            parent,
            name,
            attr,
            pages,
        }
    }

    /// The index of the directory holding it. The root's is 0, its own.
    #[must_use]
    pub fn parent(&self) -> usize {
        self.parent
    }

    /// Its name, exactly as stored, case included. The root's is empty.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its kind, size, permissions and times; every field but the size of a directory is set.
    #[must_use]
    pub fn attr(&self) -> Attr {
        self.attr
    }

    /// A file's data as runs of (offset, bytes), in order: each run lies within one 64 KiB page
    /// and none reaches past the file's size. Anything between runs, and from the last run to the
    /// size, reads as zeros. A directory has none.
    pub fn runs(&self) -> impl Iterator<Item = (u64, &[u8])> {
        self.pages.iter().flat_map(Pages::runs)
    }

    pub(crate) fn pages(&self) -> Option<&Pages> {
        self.pages.as_ref()
    }
}
