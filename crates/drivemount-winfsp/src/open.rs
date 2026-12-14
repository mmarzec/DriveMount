// SPDX-License-Identifier: GPL-3.0-or-later

//! Every open file of a drive, found by where it is (spec §5.6).

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};

use drivemount_vfs::RemotePath;

use crate::adapter::{OpenFile, moved_path};

/// Every open file, by its path, so that a change through one handle reaches the others.
///
/// Found by path rather than gone through one by one: Windows keeps a file open after its program
/// has closed it for as long as its contents stay in the kernel's cache, and a RAM disk's drive
/// caches everything (`FileInfoTimeout` = `INFINITE`, spec §5.11). Going through every one of them
/// at each write would make a drive that has had many files written slower and slower (M5-05).
///
/// The paths change only here ([`moved`](Self::moved)), so each file stays under its own key.
#[derive(Default)]
pub(crate) struct OpenFiles {
    by_path: BTreeMap<String, Vec<Arc<OpenFile>>>,
}

impl OpenFiles {
    pub(crate) fn insert(&mut self, file: Arc<OpenFile>) {
        let key = file.path().as_str().to_owned();
        self.by_path.entry(key).or_default().push(file);
    }

    pub(crate) fn remove(&mut self, file: &Arc<OpenFile>) {
        let path = file.path();
        if let Some(files) = self.by_path.get_mut(path.as_str()) {
            files.retain(|other| !Arc::ptr_eq(other, file));
            if files.is_empty() {
                self.by_path.remove(path.as_str());
            }
        }
    }

    /// The files open at `path` itself.
    pub(crate) fn at(&self, path: &RemotePath) -> &[Arc<OpenFile>] {
        self.by_path.get(path.as_str()).map_or(&[], Vec::as_slice)
    }

    /// Open files follow a rename, whether of the file itself or of a directory above it. Those that
    /// were at the destination no longer know what their name holds.
    pub(crate) fn moved(&mut self, from: &RemotePath, to: &RemotePath) {
        for file in self.within(to).flatten() {
            if moved_path(&file.path(), to, to).is_some() {
                file.behind.forget();
            }
        }
        let keys: Vec<String> = self
            .keys_within(from)
            .filter(|key| {
                RemotePath::new(key).is_ok_and(|path| moved_path(&path, from, to).is_some())
            })
            .cloned()
            .collect();
        let moving: Vec<Arc<OpenFile>> = keys
            .iter()
            .filter_map(|key| self.by_path.remove(key))
            .flatten()
            .collect();
        for file in moving {
            {
                let mut path = file.path.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(moved) = moved_path(&path, from, to) {
                    *path = moved;
                }
            }
            self.insert(file);
        }
    }

    /// Every file, leaving none: the drive has stopped.
    pub(crate) fn take_all(&mut self) -> Vec<Arc<OpenFile>> {
        std::mem::take(&mut self.by_path)
            .into_values()
            .flatten()
            .collect()
    }

    /// How many files are open.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.by_path.values().map(Vec::len).sum()
    }

    /// The files at `root` and below it.
    fn within(&self, root: &RemotePath) -> impl Iterator<Item = &Vec<Arc<OpenFile>>> {
        self.keys_within(root)
            .filter_map(|key| self.by_path.get(key))
    }

    /// The keys of `root` and of what is below it, which sort together: right after `root` come the
    /// keys starting with `root/`.
    fn keys_within(&self, root: &RemotePath) -> impl Iterator<Item = &String> {
        let root = root.as_str();
        let below = if root.ends_with('/') {
            root.to_owned()
        } else {
            format!("{root}/")
        };
        let itself = self.by_path.get_key_value(root).map(|(key, _)| key);
        let children = self
            .by_path
            .range(below.clone()..)
            .map(|(key, _)| key)
            .take_while(move |key| key.starts_with(&below));
        itself.into_iter().chain(children)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn path(text: &str) -> RemotePath {
        RemotePath::new(text).unwrap()
    }

    fn paths(files: &OpenFiles, at: &str) -> usize {
        files.at(&path(at)).len()
    }

    #[test]
    fn files_are_found_at_their_own_path_only() {
        let mut files = OpenFiles::default();
        let (one, two, other) = (
            OpenFile::at("/a/f"),
            OpenFile::at("/a/f"),
            OpenFile::at("/a/g"),
        );
        for file in [&one, &two, &other] {
            files.insert(Arc::clone(file));
        }
        assert_eq!(paths(&files, "/a/f"), 2);
        assert_eq!(paths(&files, "/a"), 0);
        files.remove(&one);
        assert!(Arc::ptr_eq(&files.at(&path("/a/f"))[0], &two));
        files.remove(&two);
        files.remove(&two);
        assert_eq!(paths(&files, "/a/f"), 0);
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn a_rename_moves_the_file_and_what_is_below_it_and_nothing_else() {
        let mut files = OpenFiles::default();
        for at in ["/a/b", "/a/b/c", "/a/b/c/d", "/a/bc", "/a/b-x", "/a", "/z"] {
            files.insert(OpenFile::at(at));
        }
        files.moved(&path("/a/b"), &path("/y"));
        for at in ["/y", "/y/c", "/y/c/d", "/a/bc", "/a/b-x", "/a", "/z"] {
            assert_eq!(paths(&files, at), 1, "{at}");
            assert_eq!(files.at(&path(at))[0].path(), path(at));
        }
        for gone in ["/a/b", "/a/b/c", "/a/b/c/d"] {
            assert_eq!(paths(&files, gone), 0, "{gone}");
        }
        assert_eq!(files.len(), 7);
    }

    #[test]
    fn a_rename_onto_an_open_file_keeps_both() {
        let mut files = OpenFiles::default();
        files.insert(OpenFile::at("/old"));
        files.insert(OpenFile::at("/new"));
        files.moved(&path("/old"), &path("/new"));
        assert_eq!(paths(&files, "/new"), 2);
        assert_eq!(paths(&files, "/old"), 0);
    }

    #[test]
    fn taking_all_leaves_none() {
        let mut files = OpenFiles::default();
        for at in ["/a", "/a", "/b/c"] {
            files.insert(OpenFile::at(at));
        }
        assert_eq!(files.take_all().len(), 3);
        assert_eq!(files.len(), 0);
    }
}
