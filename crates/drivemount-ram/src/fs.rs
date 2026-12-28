// SPDX-License-Identifier: GPL-3.0-or-later

//! [`RamFs`]: the tree, the handles and the space they use, under one lock.

use std::collections::{HashMap, TryReserveError};
use std::hash::{BuildHasher, Hasher};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use bytes::Bytes;
use drivemount_vfs::{
    Access, Attr, AttrChanges, AttrTarget, Capabilities, DirEntry, Disposition, FileKind, FsError,
    FsResult, FsStats, NameError, NameIndex, OpenMode, RamStatus, RemoteFs, RemoteHandle,
    RemotePath, Resolved, apply_read_only,
};
use tokio::sync::watch;

use crate::pages::{Pages, Staged};
use crate::snapshot::{Snapshot, SnapshotEntry};

/// What one directory entry costs against the size limit, on top of its name's bytes: the node, its
/// slots in the directory's map and name index, the name's second copy there, and the bookkeeping
/// of a file's pages. `tests/memory.rs` measured about 340 B with 100,000 files, and fails if this
/// no longer covers the heap; the rest is room for hash maps just after they grow, and the heap's
/// own overhead per allocation.
pub const ENTRY_COST: u64 = 512;

/// What [`Capabilities::max_read`] and [`Capabilities::max_write`] report. Larger requests work
/// too: callers split by these only to keep each call's memory bounded.
const MAX_IO: u32 = 16 * 1024 * 1024;

const FILE_PERM: u32 = 0o644;
const DIR_PERM: u32 = 0o755;

type Ino = u64;
const ROOT: Ino = 0;

/// Hashes the numbers this file system hands out itself (nodes and handles, counted up from 0 and
/// 1), which need none of SipHash's protection against chosen keys: a multiply spreads them into
/// the high bits the hash table looks at, for a fraction of the cost.
#[derive(Clone, Copy, Default)]
struct Ids;

impl BuildHasher for Ids {
    type Hasher = IdHasher;

    fn build_hasher(&self) -> IdHasher {
        IdHasher(0)
    }
}

#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, id: u64) {
        self.0 = (self.0 ^ id).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// The RAM disk's file system (spec §5.11).
///
/// - **A size limit:** file data and every directory entry count against it ([`ENTRY_COST`] plus the
///   name's bytes). A write, create, `mkdir` or rename that would pass it fails with
///   [`FsError::NoSpace`] and changes nothing; [`statfs`](RemoteFs::statfs) reports the limit and
///   what is used. Overwriting bytes a file already holds never fails, so a full disk can still be
///   rewritten in place.
/// - **Pages cut to fit:** a file takes the bytes written to it, in pages of up to 64 KiB; holes take
///   nothing. While a file is open, the page it was last appended to may have room for more.
/// - **No memory left** for file data is [`FsError::NoSpace`] too, and changes nothing.
/// - **Snapshots:** [`snapshot`](Self::snapshot) copies pointers to the nodes under the lock, one
///   per 256, and reads the tree from them after it: writes wait microseconds, not the time the tree
///   takes to read. Nodes and pages shared with a snapshot are copied before they change.
/// - **A change counter:** [`changes`](Self::changes) goes up with every change, so a save can tell
///   whether there is anything new.
/// - **Windows names:** [`find_name`](RemoteFs::find_name) finds a name ignoring case from an index
///   kept per directory, without listing it.
/// - **What it holds:** [`status`](Self::status) says whether anything is on it, and changes only
///   when that does, so following it costs nothing while files are written.
/// - **One lock** over everything, a reader-writer lock held for one call at most: calls that change
///   nothing (reads, `stat`, listings, lookups, snapshots) share it, and the others take it alone.
///   A write copies the whole pages it covers before taking the lock, so writers copy in parallel.
///
/// Otherwise it behaves as [`MemFs`](drivemount_vfs::MemFs) does, as a POSIX server seen by a
/// non-root user: names are case-sensitive and any name is allowed, and a handle keeps its file
/// (and the file's space) after the file is removed, until it is closed. Writes and reads of any
/// size work.
pub struct RamFs {
    state: RwLock<State>,
    status: watch::Sender<RamStatus>,
    /// What `status` last said about holding data, read without its lock by every change.
    holds_data: AtomicBool,
}

impl RamFs {
    /// An empty file system that can hold `capacity` bytes.
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        Self::with_state(State::new(capacity))
    }

    /// A file system holding what `snapshot` holds, as it was when taken, with no open files.
    ///
    /// # Errors
    ///
    /// [`FsError::NoSpace`] if the snapshot uses more than `capacity`.
    pub fn from_snapshot(snapshot: &Snapshot, capacity: u64) -> FsResult<Self> {
        let mut state = State::new(capacity);
        let mut inos = vec![ROOT];
        for entry in snapshot.entries().iter().skip(1) {
            let parent = *inos.get(entry.parent()).ok_or_else(corrupt)?;
            if state.dir_mut(parent)?.entries.contains_key(entry.name()) {
                return Err(FsError::Exists);
            }
            let body = match entry.pages() {
                Some(pages) => Body::File(File {
                    size: entry.attr().size,
                    pages: pages.clone(),
                }),
                None => Body::Dir,
            };
            let ino = state.link(parent, entry.name(), body)?;
            state.node_mut(ino)?.meta = Meta::of(&entry.attr());
            inos.push(ino);
        }
        if let Some(root) = snapshot.entries().first() {
            state.node_mut(ROOT)?.meta = Meta::of(&root.attr());
        }
        state.changes = snapshot.changes();
        Ok(Self::with_state(state))
    }

    fn with_state(state: State) -> Self {
        let holds_data = state.used > 0;
        Self {
            state: RwLock::new(state),
            status: watch::Sender::new(RamStatus {
                holds_data,
                loading: None,
                ..RamStatus::default()
            }),
            holds_data: AtomicBool::new(holds_data),
        }
    }

    /// Follows what the disk holds. It changes only when the disk goes from empty to holding
    /// something or back, not with every write.
    #[must_use]
    pub fn status(&self) -> watch::Receiver<RamStatus> {
        self.status.subscribe()
    }

    /// The size limit in bytes.
    #[must_use]
    pub fn capacity(&self) -> u64 {
        self.state().capacity
    }

    /// The bytes counted against the limit: file data, including that of removed files still open,
    /// and [`ENTRY_COST`] plus the name for every entry.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.state().used
    }

    /// How many changes have been made. It only goes up, and does so with every call that changes
    /// data, names or attributes, whether through a path or a handle; reads, listings and opens
    /// that create or truncate nothing leave it alone.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.state().changes
    }

    /// The whole tree as it is now. Open files are in it as they are; removed files that are still
    /// open are not. Under the lock it copies a pointer per 256 nodes, and it reads the tree from
    /// them once the lock has gone (M5-07: microseconds for 100,000 entries, against 25 ms for
    /// reading the tree under it). It shares the file data with the file system, so it costs a
    /// pointer per file rather than a copy of the data, and changes made afterwards do not reach it.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        let started = Instant::now();
        let state = self.state();
        let (chunks, changes) = (state.nodes.chunks.clone(), state.changes);
        drop(state);
        snapshot_of(&chunks, changes, started.elapsed())
    }

    /// The lock shared, for calls that change nothing: they run side by side.
    fn state(&self) -> RwLockReadGuard<'_, State> {
        // A panic while the lock was held is a bug that the crash hook records; the tree is still
        // as consistent as that call left it.
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock alone, for calls that change something. [`status`](Self::status) follows the change
    /// when the guard goes.
    fn state_mut(&self) -> Changing<'_> {
        Changing {
            state: self.state.write().unwrap_or_else(PoisonError::into_inner),
            fs: self,
        }
    }
}

/// The lock held for a change, which tells [`RamFs::status`] when the disk has gone from empty to
/// holding something, or back.
struct Changing<'a> {
    state: RwLockWriteGuard<'a, State>,
    fs: &'a RamFs,
}

impl Deref for Changing<'_> {
    type Target = State;

    fn deref(&self) -> &State {
        &self.state
    }
}

impl DerefMut for Changing<'_> {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.state
    }
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        let holds_data = self.state.used > 0;
        // Only this guard writes it, and only while it holds the lock.
        if self.fs.holds_data.swap(holds_data, Ordering::Relaxed) != holds_data {
            self.fs.status.send_replace(RamStatus {
                holds_data,
                loading: None,
                ..RamStatus::default()
            });
        }
    }
}

fn not_a_directory() -> FsError {
    FsError::Other("not a directory".to_owned())
}

fn is_a_directory() -> FsError {
    FsError::Other("is a directory".to_owned())
}

fn invalid_handle() -> FsError {
    FsError::Other("invalid handle".to_owned())
}

/// Windows has no memory for the data, though the disk's size allows it. To programs it is a full
/// disk, which they can deal with.
fn out_of_memory(error: TryReserveError) -> FsError {
    tracing::warn!(%error, "there is no memory for the RAM disk's data");
    FsError::NoSpace
}

/// A node the tree points at is missing: a bug, reported rather than panicking.
fn corrupt() -> FsError {
    FsError::Other("RamFs: dangling node".to_owned())
}

/// What an entry named `name` counts against the size limit: [`ENTRY_COST`] and the name's bytes.
pub(crate) fn entry_cost(name: &str) -> u64 {
    ENTRY_COST + name.len() as u64
}

/// Permissions and times, which files and directories share.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Meta {
    perm: u32,
    mtime: SystemTime,
    atime: SystemTime,
}

impl Meta {
    fn new(perm: u32) -> Self {
        let now = SystemTime::now();
        Self {
            perm,
            mtime: now,
            atime: now,
        }
    }

    fn of(attr: &Attr) -> Self {
        let now = SystemTime::now();
        Self {
            perm: attr.perm.unwrap_or(FILE_PERM),
            mtime: attr.mtime.unwrap_or(now),
            atime: attr.atime.unwrap_or(now),
        }
    }

    fn apply(&mut self, changes: AttrChanges) {
        if let Some(read_only) = changes.read_only {
            self.perm = apply_read_only(self.perm, read_only);
        }
        self.mtime = changes.mtime.unwrap_or(self.mtime);
        self.atime = changes.atime.unwrap_or(self.atime);
    }
}

#[derive(Clone)]
struct File {
    size: u64,
    pages: Pages,
}

/// A directory's entries. Kept apart from its node, in [`State::dirs`], so that copying nodes for a
/// snapshot never copies a directory's maps.
#[derive(Default)]
struct Dir {
    entries: HashMap<Arc<str>, Ino>,
    /// The same names, for [`RamFs::find_name`].
    names: NameIndex,
}

#[derive(Clone)]
enum Body {
    File(File),
    /// Its entries are in [`State::dirs`].
    Dir,
}

#[derive(Clone)]
struct Node {
    meta: Meta,
    body: Body,
    /// The directory holding it, and its name there, which is the same string as the directory's
    /// key: a snapshot rebuilds the tree from these, without the directories' maps. The root's
    /// parent is itself and its name is empty. A removed file still open keeps where it was.
    parent: Ino,
    name: Arc<str>,
    /// Whether a directory holds it. A removed file lives on while handles are open on it.
    linked: bool,
    /// Handles open on it.
    open: u32,
}

impl Node {
    fn attr(&self) -> Attr {
        let (kind, size) = match &self.body {
            Body::File(file) => (FileKind::File, file.size),
            Body::Dir => (FileKind::Dir, 0),
        };
        Attr {
            kind,
            size,
            perm: Some(self.meta.perm),
            mtime: Some(self.meta.mtime),
            atime: Some(self.meta.atime),
        }
    }

    fn data_bytes(&self) -> u64 {
        match &self.body {
            Body::File(file) => file.pages.bytes(),
            Body::Dir => 0,
        }
    }
}

/// Nodes per chunk of [`Nodes`].
const CHUNK: usize = 256;

type Chunk = Vec<Option<Node>>;

/// Every node, by its number, in chunks of [`CHUNK`] shared by copy-on-write: a snapshot takes
/// the list of chunks under the lock, a pointer per 256 nodes, and reads them after it has let the
/// lock go. A change to a node copies its chunk only while a snapshot still holds it.
#[derive(Default)]
struct Nodes {
    chunks: Vec<Arc<Chunk>>,
    /// Numbers given back, used again first, so the chunks stay full.
    free: Vec<Ino>,
    /// The numbers handed out so far.
    next: Ino,
}

fn split(ino: Ino) -> (usize, usize) {
    // A node number is below `chunks.len() * CHUNK`, which fits in memory.
    ((ino / CHUNK as u64) as usize, (ino % CHUNK as u64) as usize)
}

impl Nodes {
    fn get(&self, ino: Ino) -> Option<&Node> {
        let (chunk, slot) = split(ino);
        self.chunks.get(chunk)?.get(slot)?.as_ref()
    }

    fn get_mut(&mut self, ino: Ino) -> Option<&mut Node> {
        let (chunk, slot) = split(ino);
        Arc::make_mut(self.chunks.get_mut(chunk)?)
            .get_mut(slot)?
            .as_mut()
    }

    /// Adds `node` under a free number, and returns it.
    fn insert(&mut self, node: Node) -> Ino {
        let ino = self.free.pop().unwrap_or_else(|| {
            let ino = self.next;
            self.next += 1;
            ino
        });
        let (chunk, slot) = split(ino);
        if chunk == self.chunks.len() {
            self.chunks.push(Arc::new(vec![None; CHUNK]));
        }
        if let Some(chunk) = self.chunks.get_mut(chunk) {
            Arc::make_mut(chunk)[slot] = Some(node);
        }
        ino
    }

    fn remove(&mut self, ino: Ino) -> Option<Node> {
        let (chunk, slot) = split(ino);
        let node = Arc::make_mut(self.chunks.get_mut(chunk)?)
            .get_mut(slot)?
            .take()?;
        self.free.push(ino);
        Some(node)
    }
}

#[derive(Clone, Copy)]
struct OpenFile {
    ino: Ino,
    access: Access,
}

struct State {
    nodes: Nodes,
    /// Every directory's entries, by its node's number.
    dirs: HashMap<Ino, Dir, Ids>,
    handles: HashMap<u64, OpenFile, Ids>,
    next_handle: u64,
    capacity: u64,
    used: u64,
    changes: u64,
}

impl State {
    fn new(capacity: u64) -> Self {
        let root = Node {
            meta: Meta::new(DIR_PERM),
            body: Body::Dir,
            parent: ROOT,
            name: Arc::from(""),
            linked: true,
            open: 0,
        };
        let mut nodes = Nodes::default();
        let root = nodes.insert(root);
        debug_assert_eq!(root, ROOT);
        Self {
            nodes,
            dirs: HashMap::from_iter([(ROOT, Dir::default())]),
            handles: HashMap::default(),
            next_handle: 1,
            capacity,
            used: 0,
            changes: 0,
        }
    }

    fn node(&self, ino: Ino) -> FsResult<&Node> {
        self.nodes.get(ino).ok_or_else(corrupt)
    }

    fn node_mut(&mut self, ino: Ino) -> FsResult<&mut Node> {
        self.nodes.get_mut(ino).ok_or_else(corrupt)
    }

    fn dir(&self, ino: Ino) -> FsResult<&Dir> {
        self.dirs.get(&ino).ok_or_else(not_a_directory)
    }

    fn dir_mut(&mut self, ino: Ino) -> FsResult<&mut Dir> {
        self.dirs.get_mut(&ino).ok_or_else(not_a_directory)
    }

    fn file_mut(&mut self, ino: Ino) -> FsResult<&mut File> {
        match &mut self.node_mut(ino)?.body {
            Body::File(file) => Ok(file),
            Body::Dir => Err(is_a_directory()),
        }
    }

    fn changed(&mut self) {
        self.changes += 1;
    }

    /// An entry came into the directory `ino` or left it.
    fn entries_changed(&mut self, ino: Ino) -> FsResult<()> {
        self.node_mut(ino)?.meta.mtime = SystemTime::now();
        self.changed();
        Ok(())
    }

    /// Whether `bytes` more fit under the limit.
    fn fits(&self, bytes: u64) -> bool {
        self.used
            .checked_add(bytes)
            .is_some_and(|used| used <= self.capacity)
    }

    /// Counts `bytes` more against the limit, or fails with `NoSpace` and counts nothing.
    fn reserve(&mut self, bytes: u64) -> FsResult<()> {
        if !self.fits(bytes) {
            return Err(FsError::NoSpace);
        }
        self.used += bytes;
        Ok(())
    }

    fn release(&mut self, bytes: u64) {
        self.used = self.used.saturating_sub(bytes);
    }

    fn lookup(&self, path: &RemotePath) -> FsResult<Ino> {
        let mut ino = ROOT;
        let mut names = path
            .as_str()
            .split('/')
            .filter(|name| !name.is_empty())
            .peekable();
        while let Some(name) = names.next() {
            let Some(dir) = self.dirs.get(&ino) else {
                return Err(FsError::PathNotFound);
            };
            ino = *dir.entries.get(name).ok_or(if names.peek().is_some() {
                FsError::PathNotFound
            } else {
                FsError::NotFound
            })?;
        }
        Ok(ino)
    }

    /// The directory that holds `path`, and the name in it. The root has no parent, and cannot be
    /// created, removed or renamed.
    fn parent<'p>(&self, path: &'p RemotePath) -> FsResult<(Ino, &'p str)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FsError::PermissionDenied);
        };
        match self.lookup(&parent) {
            Ok(ino) if matches!(self.node(ino)?.body, Body::Dir) => Ok((ino, name)),
            Ok(_) | Err(FsError::NotFound) => Err(FsError::PathNotFound),
            Err(error) => Err(error),
        }
    }

    /// Adds a new node under `name` in the directory `parent`, which must not hold that name.
    fn link(&mut self, parent: Ino, name: &str, body: Body) -> FsResult<Ino> {
        let data = match &body {
            Body::File(file) => file.pages.bytes(),
            Body::Dir => 0,
        };
        if !self.dirs.contains_key(&parent) {
            return Err(not_a_directory());
        }
        self.reserve(entry_cost(name) + data)?;
        let is_dir = matches!(body, Body::Dir);
        let name: Arc<str> = Arc::from(name);
        let ino = self.nodes.insert(Node {
            meta: Meta::new(if is_dir { DIR_PERM } else { FILE_PERM }),
            body,
            parent,
            name: Arc::clone(&name),
            linked: true,
            open: 0,
        });
        if is_dir {
            self.dirs.insert(ino, Dir::default());
        }
        let dir = self.dir_mut(parent)?;
        dir.names.insert(&name);
        dir.entries.insert(name, ino);
        Ok(ino)
    }

    /// Takes `name` out of the directory `parent`. The node goes with it unless a handle is open on
    /// it, in which case it goes at the last close.
    fn unlink(&mut self, parent: Ino, name: &str) -> FsResult<()> {
        let dir = self.dir_mut(parent)?;
        let ino = dir.entries.remove(name).ok_or(FsError::NotFound)?;
        dir.names.remove(name);
        self.release(entry_cost(name));
        let node = self.node_mut(ino)?;
        node.linked = false;
        if node.open == 0 {
            self.drop_node(ino);
        }
        Ok(())
    }

    fn drop_node(&mut self, ino: Ino) {
        if let Some(node) = self.nodes.remove(ino) {
            self.release(node.data_bytes());
        }
        self.dirs.remove(&ino);
    }

    /// The bytes that removing the entry `ino`, named `name`, would give back now.
    fn freed_by_unlink(&self, ino: Ino, name: &str) -> FsResult<u64> {
        let node = self.node(ino)?;
        let data = if node.open == 0 { node.data_bytes() } else { 0 };
        Ok(entry_cost(name) + data)
    }

    fn handle(&self, handle: &RemoteHandle) -> FsResult<OpenFile> {
        self.handles
            .get(&handle.id())
            .copied()
            .ok_or_else(invalid_handle)
    }

    fn open(&mut self, path: &RemotePath, mode: OpenMode) -> FsResult<Ino> {
        let disposition = mode.disposition();
        match self.lookup(path) {
            Ok(_) if disposition == Disposition::CreateNew => Err(FsError::Exists),
            Ok(ino) => {
                let node = self.node(ino)?;
                if matches!(node.body, Body::Dir) {
                    return Err(is_a_directory());
                }
                if mode.access() != Access::Read && node.attr().is_read_only() {
                    return Err(FsError::PermissionDenied);
                }
                if matches!(
                    disposition,
                    Disposition::TruncateExisting | Disposition::CreateOrTruncate
                ) {
                    self.set_size(ino, 0)?;
                }
                Ok(ino)
            }
            Err(FsError::NotFound)
                if !matches!(
                    disposition,
                    Disposition::OpenExisting | Disposition::TruncateExisting
                ) =>
            {
                let (parent, name) = self.parent(path)?;
                let file = File {
                    size: 0,
                    pages: Pages::default(),
                };
                let ino = self.link(parent, name, Body::File(file))?;
                self.entries_changed(parent)?;
                Ok(ino)
            }
            Err(error) => Err(error),
        }
    }

    fn set_size(&mut self, ino: Ino, size: u64) -> FsResult<()> {
        let file = self.file_mut(ino)?;
        if file.size == size {
            return Ok(());
        }
        let before = file.pages.bytes();
        file.pages.truncate(size).map_err(out_of_memory)?;
        file.size = size;
        let freed = before - file.pages.bytes();
        self.node_mut(ino)?.meta.mtime = SystemTime::now();
        self.release(freed);
        self.changed();
        Ok(())
    }

    /// Writes through a handle. The time is read before the lock is taken, and the node looked up
    /// once: this is the call that keeps the lock to itself most often.
    fn write(
        &mut self,
        ino: Ino,
        offset: u64,
        data: &[u8],
        staged: &mut Staged,
        now: SystemTime,
    ) -> FsResult<()> {
        if data.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| FsError::Other("offset too large".to_owned()))?;
        let node = self.nodes.get_mut(ino).ok_or_else(corrupt)?;
        let Body::File(file) = &mut node.body else {
            return Err(is_a_directory());
        };
        let used = self
            .used
            .checked_add(file.pages.growth(offset, data.len() as u64))
            .filter(|&used| used <= self.capacity)
            .ok_or(FsError::NoSpace)?;
        file.pages
            .write(offset, data, staged)
            .map_err(out_of_memory)?;
        file.size = file.size.max(end);
        node.meta.mtime = now;
        self.used = used;
        self.changes += 1;
        Ok(())
    }

    fn set_attr(&mut self, target: AttrTarget<'_>, changes: AttrChanges) -> FsResult<Attr> {
        let (ino, may_resize) = match target {
            AttrTarget::Handle(handle) => {
                let open = self.handle(handle)?;
                (open.ino, open.access != Access::Read)
            }
            AttrTarget::Path(path) => {
                let ino = self.lookup(path)?;
                (ino, !self.node(ino)?.attr().is_read_only())
            }
        };
        if let Some(size) = changes.size {
            if matches!(self.node(ino)?.body, Body::Dir) {
                return Err(is_a_directory());
            }
            if !may_resize {
                return Err(FsError::PermissionDenied);
            }
            self.set_size(ino, size)?;
        }
        let node = self.node_mut(ino)?;
        let before = node.meta;
        node.meta.apply(changes);
        let changed = node.meta != before;
        let attr = node.attr();
        if changed {
            self.changed();
        }
        Ok(attr)
    }

    fn rename(&mut self, from: &RemotePath, to: &RemotePath, replace: bool) -> FsResult<()> {
        if from.is_root() || to.is_root() {
            return Err(FsError::PermissionDenied);
        }
        let ino = self.lookup(from)?;
        let from_is_dir = matches!(self.node(ino)?.body, Body::Dir);
        let (to_parent, to_name) = self.parent(to)?;
        if from == to {
            return if replace {
                Ok(())
            } else {
                Err(FsError::Exists)
            };
        }
        if to.as_str().starts_with(&format!("{from}/")) {
            return Err(FsError::Other(
                "cannot move a directory into itself".to_owned(),
            ));
        }
        let target = match self.lookup(to) {
            Ok(target) => {
                if !replace {
                    return Err(FsError::Exists);
                }
                match &self.node(target)?.body {
                    Body::Dir if !self.dir(target)?.entries.is_empty() => {
                        return Err(FsError::NotEmpty);
                    }
                    Body::Dir if !from_is_dir => return Err(is_a_directory()),
                    Body::File(_) if from_is_dir => return Err(not_a_directory()),
                    _ => Some(target),
                }
            }
            Err(FsError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let (from_parent, from_name) = self.parent(from)?;

        // The new name may be longer than the old one; whatever it replaces gives its space back.
        let freed = match target {
            Some(target) => self.freed_by_unlink(target, to_name)?,
            None => 0,
        } + entry_cost(from_name);
        let needed = entry_cost(to_name);
        if needed > freed && !self.fits(needed - freed) {
            return Err(FsError::NoSpace);
        }

        if target.is_some() {
            self.unlink(to_parent, to_name)?;
        }
        let dir = self.dir_mut(from_parent)?;
        dir.entries.remove(from_name);
        dir.names.remove(from_name);
        self.release(entry_cost(from_name));
        let to_name: Arc<str> = Arc::from(to_name);
        let dir = self.dir_mut(to_parent)?;
        dir.names.insert(&to_name);
        dir.entries.insert(Arc::clone(&to_name), ino);
        let node = self.node_mut(ino)?;
        node.parent = to_parent;
        node.name = to_name;
        self.used += needed;
        self.entries_changed(from_parent)?;
        self.entries_changed(to_parent)
    }
}

/// Builds a [`Snapshot`] from the chunks a snapshot took, after the lock has gone: the linked
/// nodes in tree order, a parent before its children, from each node's parent and name.
fn snapshot_of(chunks: &[Arc<Chunk>], changes: u64, held: Duration) -> Snapshot {
    let nodes = || {
        chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .enumerate()
            .filter_map(|(ino, node)| Some((ino as Ino, node.as_ref().filter(|node| node.linked)?)))
    };
    // Each directory's children: by parent, then by number, so the order does not depend on how
    // hash maps lay names out.
    let mut children: Vec<(Ino, Ino)> = nodes()
        .filter(|&(ino, _)| ino != ROOT)
        .map(|(ino, node)| (node.parent, ino))
        .collect();
    children.sort_unstable();
    let node = |ino: Ino| {
        let (chunk, slot) = split(ino);
        chunks.get(chunk)?.get(slot)?.as_ref()
    };

    let mut entries = Vec::with_capacity(children.len() + 1);
    // Depth first: (ino, the index of its parent's entry).
    let mut pending: Vec<(Ino, usize)> = vec![(ROOT, 0)];
    while let Some((ino, parent)) = pending.pop() {
        let Some(found) = node(ino) else {
            continue;
        };
        let index = entries.len();
        let pages = match &found.body {
            Body::File(file) => Some(file.pages.clone()),
            Body::Dir => {
                let from = children.partition_point(|&(of, _)| of < ino);
                let to = children.partition_point(|&(of, _)| of <= ino);
                // In reverse, so they come off the stack in order.
                pending.extend(
                    children[from..to]
                        .iter()
                        .rev()
                        .map(|&(_, child)| (child, index)),
                );
                None
            }
        };
        entries.push(SnapshotEntry::new(
            parent,
            Arc::clone(&found.name),
            found.attr(),
            pages,
        ));
    }
    Snapshot::new(changes, entries, held)
}

#[async_trait]
impl RemoteFs for RamFs {
    async fn stat(&self, path: &RemotePath) -> FsResult<Attr> {
        let state = self.state();
        Ok(state.node(state.lookup(path)?)?.attr())
    }

    async fn lstat(&self, path: &RemotePath) -> FsResult<Attr> {
        self.stat(path).await
    }

    async fn fstat(&self, handle: &RemoteHandle) -> FsResult<Attr> {
        let state = self.state();
        Ok(state.node(state.handle(handle)?.ino)?.attr())
    }

    async fn read_dir(&self, path: &RemotePath) -> FsResult<Vec<DirEntry>> {
        let state = self.state();
        let dir = state.dir(state.lookup(path)?)?;
        let mut entries = dir
            .entries
            .iter()
            .map(|(name, &ino)| {
                Ok(DirEntry {
                    name: name.to_string(),
                    attr: state.node(ino)?.attr(),
                })
            })
            .collect::<FsResult<Vec<_>>>()?;
        drop(state);
        // In name order, as `MemFs` gives them: WinFsp's directory buffer sorts them again, and
        // listing through a drive with the kernel cache on was 20% slower when they came in hash order.
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    async fn open(&self, path: &RemotePath, mode: OpenMode) -> FsResult<RemoteHandle> {
        let mut state = self.state_mut();
        let ino = state.open(path, mode)?;
        state.node_mut(ino)?.open += 1;
        let id = state.next_handle;
        state.next_handle += 1;
        let access = mode.access();
        state.handles.insert(id, OpenFile { ino, access });
        Ok(RemoteHandle::new(id))
    }

    async fn read(&self, handle: &RemoteHandle, offset: u64, len: u32) -> FsResult<Bytes> {
        let state = self.state();
        let open = state.handle(handle)?;
        if open.access == Access::Write {
            return Err(FsError::PermissionDenied);
        }
        let Body::File(file) = &state.node(open.ino)?.body else {
            return Err(is_a_directory());
        };
        let len = u64::from(len).min(file.size.saturating_sub(offset));
        let data = file.pages.read(offset, len as usize);
        Ok(data.map_err(out_of_memory)?.into())
    }

    async fn write(&self, handle: &RemoteHandle, offset: u64, data: Bytes) -> FsResult<()> {
        let now = SystemTime::now();
        // Big writes are copied into pages before the lock, so that writers copy in parallel.
        let mut staged = Staged::new(offset, &data).map_err(out_of_memory)?;
        let mut state = self.state_mut();
        let open = state.handle(handle)?;
        if open.access == Access::Read {
            return Err(FsError::PermissionDenied);
        }
        let result = state.write(open.ino, offset, &data, &mut staged, now);
        // The pages the write replaced are freed after the lock, with `staged`.
        drop(state);
        result
    }

    async fn flush(&self, handle: &RemoteHandle) -> FsResult<()> {
        self.state().handle(handle).map(|_| ())
    }

    async fn close(&self, handle: RemoteHandle) -> FsResult<()> {
        let mut state = self.state_mut();
        let open = state
            .handles
            .remove(&handle.id())
            .ok_or_else(invalid_handle)?;
        let node = state.node_mut(open.ino)?;
        node.open -= 1;
        if node.open == 0 {
            if !node.linked {
                state.drop_node(open.ino);
            } else if let Body::File(file) = &mut node.body {
                file.pages.tidy();
            }
        }
        Ok(())
    }

    async fn set_attr(&self, target: AttrTarget<'_>, changes: AttrChanges) -> FsResult<Attr> {
        self.state_mut().set_attr(target, changes)
    }

    async fn mkdir(&self, path: &RemotePath) -> FsResult<Attr> {
        let mut state = self.state_mut();
        match state.lookup(path) {
            Ok(_) => return Err(FsError::Exists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let (parent, name) = state.parent(path)?;
        let ino = state.link(parent, name, Body::Dir)?;
        state.entries_changed(parent)?;
        Ok(state.node(ino)?.attr())
    }

    async fn remove_file(&self, path: &RemotePath) -> FsResult<()> {
        let mut state = self.state_mut();
        if matches!(state.node(state.lookup(path)?)?.body, Body::Dir) {
            return Err(is_a_directory());
        }
        let (parent, name) = state.parent(path)?;
        state.unlink(parent, name)?;
        state.entries_changed(parent)
    }

    async fn remove_dir(&self, path: &RemotePath) -> FsResult<()> {
        let mut state = self.state_mut();
        let ino = state.lookup(path)?;
        match &state.node(ino)?.body {
            Body::File(_) => return Err(not_a_directory()),
            Body::Dir if !state.dir(ino)?.entries.is_empty() => return Err(FsError::NotEmpty),
            Body::Dir => {}
        }
        let (parent, name) = state.parent(path)?;
        state.unlink(parent, name)?;
        state.entries_changed(parent)
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath, replace: bool) -> FsResult<()> {
        self.state_mut().rename(from, to, replace)
    }

    async fn statfs(&self) -> FsResult<FsStats> {
        let state = self.state();
        Ok(FsStats {
            total_bytes: state.capacity,
            free_bytes: state.capacity.saturating_sub(state.used),
        })
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            posix_rename: true,
            // Nothing is ever on stable storage: a flush has nothing to do.
            fsync: false,
            statvfs: true,
            max_read: MAX_IO,
            max_write: MAX_IO,
        }
    }

    async fn find_name(
        &self,
        dir: &RemotePath,
        windows_name: &str,
    ) -> FsResult<Result<Option<String>, NameError>> {
        let state = self.state();
        let dir = state.dir(state.lookup(dir)?)?;
        Ok(dir
            .names
            .resolve(windows_name)
            .map(|resolved| match resolved {
                Resolved::Exact(name) | Resolved::CaseInsensitive(name) => Some(name.to_owned()),
                Resolved::Ambiguous | Resolved::NotFound => None,
            }))
    }
}
