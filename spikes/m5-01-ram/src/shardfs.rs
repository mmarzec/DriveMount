// SPDX-License-Identifier: GPL-3.0-or-later

//! Spike M5-01: `MemFs` (crates/drivemount-vfs/src/memfs.rs, commit d0ebc05) with per-file locks.
//!
//! What changed from `MemFs`: the tree is under a `RwLock` (stat, listing and plain opens share it;
//! creating, removing and renaming take it alone), the handle table has its own `RwLock` and an
//! atomic counter, and a handle's reads and writes take only their file's `Mutex`. Pages, sizes and
//! behaviour are the same.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::SystemTime;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};

use drivemount_vfs::{
    Access, Attr, AttrChanges, AttrTarget, Capabilities, DirEntry, Disposition, FileKind, FsError,
    FsResult, FsStats, OpenMode, RemoteFs, RemoteHandle, RemotePath, apply_read_only,
};

/// Files are stored in pages of this size, and pages that were never written take no memory.
const PAGE_SIZE: u64 = 64 * 1024;

/// What [`statfs`](RemoteFs::statfs) reports as the size of the file system. Nothing enforces it.
const TOTAL_BYTES: u64 = 1 << 40;

const DEFAULT_MAX_IO: u32 = 256 * 1024;
const FILE_PERM: u32 = 0o644;
const DIR_PERM: u32 = 0o755;

/// An in-memory [`RemoteFs`], which behaves like a POSIX server seen by a non-root user.
///
/// - File data is sparse, so tests can use huge offsets and sizes without the memory to match.
/// - A handle keeps its file alive after the file is removed or replaced.
/// - Names are case-sensitive and any name is allowed.
/// - Reads are cut to [`Capabilities::max_read`], giving the short reads callers must handle. Writes
///   above [`Capabilities::max_write`] fail, to catch callers that forget to split them.
///
/// It has no symbolic links, because [`RemoteFs`] has no way to make one. [`Capabilities`] change
/// only what is reported and those limits; [`statfs`](RemoteFs::statfs) counts written pages against
/// a nominal 1 TiB that writes cannot run out of.
pub struct ShardFs {
    tree: RwLock<State>,
    handles: RwLock<HashMap<u64, OpenFile>>,
    next_handle: AtomicU64,
    capabilities: Capabilities,
}

impl ShardFs {
    /// An empty file system with every capability and limits of 256 KiB.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capabilities(Capabilities {
            posix_rename: true,
            fsync: true,
            statvfs: true,
            max_read: DEFAULT_MAX_IO,
            max_write: DEFAULT_MAX_IO,
        })
    }

    /// An empty file system reporting these capabilities. The limits must not be zero.
    #[must_use]
    pub fn with_capabilities(capabilities: Capabilities) -> Self {
        Self {
            tree: RwLock::new(State {
                root: Node::Dir(Dir::new()),
            }),
            handles: RwLock::new(HashMap::new()),
            next_handle: AtomicU64::new(1),
            capabilities,
        }
    }

    fn read_tree(&self) -> RwLockReadGuard<'_, State> {
        self.tree.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_tree(&self) -> RwLockWriteGuard<'_, State> {
        self.tree.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn handle(&self, handle: &RemoteHandle) -> FsResult<OpenFile> {
        self.handles
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&handle.id())
            .cloned()
            .ok_or_else(invalid_handle)
    }
}

impl Default for ShardFs {
    fn default() -> Self {
        Self::new()
    }
}

/// A panic in another test thread leaves the data as consistent as the panicking test left it, so a
/// poisoned lock is not worth a second panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

/// Permissions and times, which files and directories share.
#[derive(Clone, Copy)]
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

    fn apply(&mut self, changes: AttrChanges) {
        if let Some(read_only) = changes.read_only {
            self.perm = apply_read_only(self.perm, read_only);
        }
        self.mtime = changes.mtime.unwrap_or(self.mtime);
        self.atime = changes.atime.unwrap_or(self.atime);
    }

    fn attr(&self, kind: FileKind, size: u64) -> Attr {
        Attr {
            kind,
            size,
            perm: Some(self.perm),
            mtime: Some(self.mtime),
            atime: Some(self.atime),
        }
    }
}

/// A file's contents and attributes. Bytes of a page beyond `size` are always zero, so extending a
/// file needs no work and shrinking must clear them.
struct File {
    meta: Meta,
    size: u64,
    pages: BTreeMap<u64, Box<[u8]>>,
}

impl File {
    fn new() -> Self {
        Self {
            meta: Meta::new(FILE_PERM),
            size: 0,
            pages: BTreeMap::new(),
        }
    }

    fn attr(&self) -> Attr {
        self.meta.attr(FileKind::File, self.size)
    }

    fn read(&self, offset: u64, len: u32) -> Bytes {
        let len = u64::from(len).min(self.size.saturating_sub(offset));
        let mut out = BytesMut::zeroed(len as usize);
        if len > 0 {
            let first = offset / PAGE_SIZE;
            let last = (offset + len - 1) / PAGE_SIZE;
            for (&index, page) in self.pages.range(first..=last) {
                let page_start = index * PAGE_SIZE;
                let start = offset.max(page_start);
                let end = (offset + len).min(page_start + PAGE_SIZE);
                let from = (start - page_start) as usize..(end - page_start) as usize;
                let to = (start - offset) as usize..(end - offset) as usize;
                out[to].copy_from_slice(&page[from]);
            }
        }
        out.freeze()
    }

    fn write(&mut self, offset: u64, data: &[u8]) -> FsResult<()> {
        if data.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| FsError::Other("offset too large".to_owned()))?;
        let mut position = offset;
        let mut rest = data;
        while !rest.is_empty() {
            let index = position / PAGE_SIZE;
            let in_page = (position % PAGE_SIZE) as usize;
            let count = rest.len().min(PAGE_SIZE as usize - in_page);
            let page = self
                .pages
                .entry(index)
                .or_insert_with(|| vec![0; PAGE_SIZE as usize].into_boxed_slice());
            page[in_page..in_page + count].copy_from_slice(&rest[..count]);
            position += count as u64;
            rest = &rest[count..];
        }
        self.size = self.size.max(end);
        self.meta.mtime = SystemTime::now();
        Ok(())
    }

    fn set_size(&mut self, size: u64) {
        if size < self.size {
            let first_gone = size.div_ceil(PAGE_SIZE);
            drop(self.pages.split_off(&first_gone));
            if let Some(page) = self.pages.get_mut(&(size / PAGE_SIZE)) {
                page[(size % PAGE_SIZE) as usize..].fill(0);
            }
        }
        self.size = size;
        self.meta.mtime = SystemTime::now();
    }
}

struct Dir {
    meta: Meta,
    entries: BTreeMap<String, Node>,
}

impl Dir {
    fn new() -> Self {
        Self {
            meta: Meta::new(DIR_PERM),
            entries: BTreeMap::new(),
        }
    }

    fn attr(&self) -> Attr {
        self.meta.attr(FileKind::Dir, 0)
    }
}

enum Node {
    /// Shared with the handles open on it.
    File(Arc<Mutex<File>>),
    Dir(Dir),
}

impl Node {
    fn attr(&self) -> Attr {
        match self {
            Self::File(file) => lock(file).attr(),
            Self::Dir(dir) => dir.attr(),
        }
    }

    fn written_bytes(&self) -> u64 {
        match self {
            Self::File(file) => lock(file).pages.len() as u64 * PAGE_SIZE,
            Self::Dir(dir) => dir.entries.values().map(Self::written_bytes).sum(),
        }
    }
}

#[derive(Clone)]
struct OpenFile {
    file: Arc<Mutex<File>>,
    access: Access,
}

/// The tree. Locks are taken in the order tree, handles, file.
struct State {
    root: Node,
}

impl State {
    fn find_ref(&self, path: &RemotePath) -> FsResult<&Node> {
        let mut node = &self.root;
        let mut names = path.as_str().split('/').filter(|name| !name.is_empty());
        let mut name = names.next();
        while let Some(current) = name {
            let next = names.next();
            let Node::Dir(dir) = node else {
                return Err(FsError::PathNotFound);
            };
            node = dir.entries.get(current).ok_or(if next.is_some() {
                FsError::PathNotFound
            } else {
                FsError::NotFound
            })?;
            name = next;
        }
        Ok(node)
    }

    fn find(&mut self, path: &RemotePath) -> FsResult<&mut Node> {
        let mut node = &mut self.root;
        let mut names = path.as_str().split('/').filter(|name| !name.is_empty());
        let mut name = names.next();
        while let Some(current) = name {
            let next = names.next();
            let Node::Dir(dir) = node else {
                return Err(FsError::PathNotFound);
            };
            node = dir.entries.get_mut(current).ok_or(if next.is_some() {
                FsError::PathNotFound
            } else {
                FsError::NotFound
            })?;
            name = next;
        }
        Ok(node)
    }

    /// The directory that holds `path`, and the name in it. The root has no parent, and cannot be
    /// created, removed or renamed.
    fn parent(&mut self, path: &RemotePath) -> FsResult<(&mut Dir, String)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FsError::PermissionDenied);
        };
        match self.find(&parent) {
            Ok(Node::Dir(dir)) => Ok((dir, name.to_owned())),
            Ok(Node::File(_)) | Err(FsError::NotFound) => Err(FsError::PathNotFound),
            Err(error) => Err(error),
        }
    }

    fn open(&mut self, path: &RemotePath, mode: OpenMode) -> FsResult<Arc<Mutex<File>>> {
        let disposition = mode.disposition();
        match self.find(path) {
            Ok(_) if disposition == Disposition::CreateNew => Err(FsError::Exists),
            Ok(Node::Dir(_)) => Err(is_a_directory()),
            Ok(Node::File(file)) => {
                let file = Arc::clone(file);
                let mut data = lock(&file);
                if mode.access() != Access::Read && data.attr().is_read_only() {
                    return Err(FsError::PermissionDenied);
                }
                if matches!(
                    disposition,
                    Disposition::TruncateExisting | Disposition::CreateOrTruncate
                ) {
                    data.set_size(0);
                }
                drop(data);
                Ok(file)
            }
            Err(FsError::NotFound)
                if !matches!(
                    disposition,
                    Disposition::OpenExisting | Disposition::TruncateExisting
                ) =>
            {
                let file = Arc::new(Mutex::new(File::new()));
                let (dir, name) = self.parent(path)?;
                dir.entries.insert(name, Node::File(Arc::clone(&file)));
                Ok(file)
            }
            Err(error) => Err(error),
        }
    }

    fn rename(&mut self, from: &RemotePath, to: &RemotePath, replace: bool) -> FsResult<()> {
        if from.is_root() || to.is_root() {
            return Err(FsError::PermissionDenied);
        }
        let from_is_dir = matches!(self.find(from)?, Node::Dir(_));
        self.parent(to)?;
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
        match self.find(to) {
            Ok(_) if !replace => return Err(FsError::Exists),
            Ok(Node::Dir(dir)) if !dir.entries.is_empty() => return Err(FsError::NotEmpty),
            Ok(Node::Dir(_)) if !from_is_dir => return Err(is_a_directory()),
            Ok(Node::File(_)) if from_is_dir => return Err(not_a_directory()),
            Ok(_) | Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }

        let (dir, name) = self.parent(from)?;
        let node = dir.entries.remove(&name).ok_or(FsError::NotFound)?;
        let (dir, name) = self.parent(to)?;
        dir.entries.insert(name, node);
        Ok(())
    }
}

#[async_trait]
impl RemoteFs for ShardFs {
    async fn stat(&self, path: &RemotePath) -> FsResult<Attr> {
        Ok(self.read_tree().find_ref(path)?.attr())
    }

    async fn lstat(&self, path: &RemotePath) -> FsResult<Attr> {
        self.stat(path).await
    }

    async fn fstat(&self, handle: &RemoteHandle) -> FsResult<Attr> {
        let open = self.handle(handle)?;
        Ok(lock(&open.file).attr())
    }

    async fn read_dir(&self, path: &RemotePath) -> FsResult<Vec<DirEntry>> {
        let tree = self.read_tree();
        let Node::Dir(dir) = tree.find_ref(path)? else {
            return Err(not_a_directory());
        };
        Ok(dir
            .entries
            .iter()
            .map(|(name, node)| DirEntry {
                name: name.clone(),
                attr: node.attr(),
            })
            .collect())
    }

    async fn open(&self, path: &RemotePath, mode: OpenMode) -> FsResult<RemoteHandle> {
        // Opening what exists shares the tree; only creating needs it alone.
        let file = if matches!(
            mode.disposition(),
            Disposition::OpenExisting | Disposition::TruncateExisting
        ) {
            let tree = self.read_tree();
            match tree.find_ref(path)? {
                Node::Dir(_) => return Err(is_a_directory()),
                Node::File(file) => {
                    let file = Arc::clone(file);
                    drop(tree);
                    let mut data = lock(&file);
                    if mode.access() != Access::Read && data.attr().is_read_only() {
                        return Err(FsError::PermissionDenied);
                    }
                    if mode.disposition() == Disposition::TruncateExisting {
                        data.set_size(0);
                    }
                    drop(data);
                    file
                }
            }
        } else {
            self.write_tree().open(path, mode)?
        };
        let id = self.next_handle.fetch_add(1, Ordering::Relaxed);
        let access = mode.access();
        self.handles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, OpenFile { file, access });
        Ok(RemoteHandle::new(id))
    }

    async fn read(&self, handle: &RemoteHandle, offset: u64, len: u32) -> FsResult<Bytes> {
        let open = self.handle(handle)?;
        if open.access == Access::Write {
            return Err(FsError::PermissionDenied);
        }
        let len = len.min(self.capabilities.max_read);
        Ok(lock(&open.file).read(offset, len))
    }

    async fn write(&self, handle: &RemoteHandle, offset: u64, data: Bytes) -> FsResult<()> {
        let open = self.handle(handle)?;
        if open.access == Access::Read {
            return Err(FsError::PermissionDenied);
        }
        if data.len() as u64 > u64::from(self.capabilities.max_write) {
            return Err(FsError::Other(format!(
                "write of {} bytes exceeds max_write",
                data.len()
            )));
        }
        lock(&open.file).write(offset, &data)
    }

    async fn flush(&self, handle: &RemoteHandle) -> FsResult<()> {
        self.handle(handle).map(|_| ())
    }

    async fn close(&self, handle: RemoteHandle) -> FsResult<()> {
        let removed = self
            .handles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&handle.id());
        removed.map(drop).ok_or_else(invalid_handle)
    }

    async fn set_attr(&self, target: AttrTarget<'_>, changes: AttrChanges) -> FsResult<Attr> {
        let (file, may_resize) = match target {
            AttrTarget::Handle(handle) => {
                let open = self.handle(handle)?;
                let may_resize = open.access != Access::Read;
                (open.file, may_resize)
            }
            AttrTarget::Path(path) => {
                let mut tree = self.write_tree();
                match tree.find(path)? {
                    Node::Dir(dir) => {
                        if changes.size.is_some() {
                            return Err(is_a_directory());
                        }
                        dir.meta.apply(changes);
                        return Ok(dir.attr());
                    }
                    Node::File(file) => {
                        let file = Arc::clone(file);
                        let may_resize = !lock(&file).attr().is_read_only();
                        (file, may_resize)
                    }
                }
            }
        };
        let mut file = lock(&file);
        if let Some(size) = changes.size {
            if !may_resize {
                return Err(FsError::PermissionDenied);
            }
            file.set_size(size);
        }
        file.meta.apply(changes);
        Ok(file.attr())
    }

    async fn mkdir(&self, path: &RemotePath) -> FsResult<Attr> {
        let mut state = self.write_tree();
        match state.find(path) {
            Ok(_) => return Err(FsError::Exists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let dir = Dir::new();
        let attr = dir.attr();
        let (parent, name) = state.parent(path)?;
        parent.entries.insert(name, Node::Dir(dir));
        Ok(attr)
    }

    async fn remove_file(&self, path: &RemotePath) -> FsResult<()> {
        let mut state = self.write_tree();
        if matches!(state.find(path)?, Node::Dir(_)) {
            return Err(is_a_directory());
        }
        let (parent, name) = state.parent(path)?;
        parent.entries.remove(&name);
        Ok(())
    }

    async fn remove_dir(&self, path: &RemotePath) -> FsResult<()> {
        let mut state = self.write_tree();
        match state.find(path)? {
            Node::File(_) => return Err(not_a_directory()),
            Node::Dir(dir) if !dir.entries.is_empty() => return Err(FsError::NotEmpty),
            Node::Dir(_) => {}
        }
        let (parent, name) = state.parent(path)?;
        parent.entries.remove(&name);
        Ok(())
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath, replace: bool) -> FsResult<()> {
        self.write_tree().rename(from, to, replace)
    }

    async fn statfs(&self) -> FsResult<FsStats> {
        if !self.capabilities.statvfs {
            return Ok(FsStats::PLACEHOLDER);
        }
        let written = self.read_tree().root.written_bytes();
        Ok(FsStats {
            total_bytes: TOTAL_BYTES,
            free_bytes: TOTAL_BYTES.saturating_sub(written),
        })
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passes_the_contract() {
        drivemount_vfs::contract::run_all(&ShardFs::new(), &RemotePath::root()).await;
    }
}
