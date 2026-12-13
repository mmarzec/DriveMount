// SPDX-License-Identifier: GPL-3.0-or-later

//! `RamFs` against `MemFs`, the test file system whose behaviour the contract suite and the drive
//! tests have long held to: random sequences of calls give the same results on both, the trees stay
//! the same, and what `RamFs` counts against its limit is exactly its entries and data.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use drivemount_ram::{ENTRY_COST, RamFs};
use drivemount_vfs::{
    Attr, AttrChanges, AttrTarget, Bytes, Disposition, FileKind, FsResult, MemFs, OpenMode,
    RemoteFs, RemoteHandle, RemotePath,
};
use proptest::prelude::*;

const PATHS: &[&str] = &["/a", "/b", "/d", "/d/a", "/d/b", "/d/e", "/d/e/a", "/x/a"];

fn path(index: usize) -> RemotePath {
    RemotePath::new(PATHS[index % PATHS.len()]).unwrap()
}

#[derive(Debug, Clone)]
enum Step {
    Open(usize, u8, u8),
    Write(usize, u64, usize, u8),
    Read(usize, u64, u32),
    Close(usize),
    Resize(usize, bool, u64),
    ReadOnly(usize, bool),
    Mkdir(usize),
    RemoveFile(usize),
    RemoveDir(usize),
    Rename(usize, usize, bool),
}

fn offset() -> impl Strategy<Value = u64> {
    // Page starts too, where big writes swap in pages built before the lock.
    prop_oneof![
        0..200u64,
        65_000..66_000u64,
        0..300_000u64,
        (0..5u64).prop_map(|page| page * 65_536)
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let index = 0..PATHS.len();
    prop_oneof![
        3 => (index.clone(), 0..5u8, 0..3u8).prop_map(|(p, d, a)| Step::Open(p, d, a)),
        4 => (0..4usize, offset(), 0..70_000usize, any::<u8>())
            .prop_map(|(h, o, l, b)| Step::Write(h, o, l, b)),
        2 => (0..4usize, offset(), 0..70_000u32).prop_map(|(h, o, l)| Step::Read(h, o, l)),
        2 => (0..4usize).prop_map(Step::Close),
        2 => (0..8usize, any::<bool>(), offset()).prop_map(|(t, h, s)| Step::Resize(t, h, s)),
        1 => (index.clone(), any::<bool>()).prop_map(|(p, r)| Step::ReadOnly(p, r)),
        2 => index.clone().prop_map(Step::Mkdir),
        2 => index.clone().prop_map(Step::RemoveFile),
        1 => index.clone().prop_map(Step::RemoveDir),
        2 => (index.clone(), index, any::<bool>()).prop_map(|(f, t, r)| Step::Rename(f, t, r)),
    ]
}

fn mode(disposition: u8, access: u8) -> OpenMode {
    let disposition = [
        Disposition::OpenExisting,
        Disposition::CreateNew,
        Disposition::OpenOrCreate,
        Disposition::TruncateExisting,
        Disposition::CreateOrTruncate,
    ][disposition as usize];
    match (access, disposition) {
        (0, Disposition::OpenExisting) => OpenMode::read(),
        (1, _) => OpenMode::write(disposition),
        _ => OpenMode::read_write(disposition),
    }
}

/// What both must agree on: times are the clock's.
fn shape(attr: FsResult<Attr>) -> FsResult<(FileKind, u64, Option<u32>)> {
    attr.map(|attr| (attr.kind, attr.size, attr.perm))
}

/// Every path under `dir` with its shape and, for files, contents, in name order.
async fn tree<F: RemoteFs>(fs: &F, dir: RemotePath, out: &mut Vec<(String, String)>) {
    let mut entries = fs.read_dir(&dir).await.unwrap();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for entry in entries {
        let child = dir.join(&entry.name).unwrap();
        let attr = fs.stat(&child).await;
        let mut line = format!("{:?}", shape(attr));
        if entry.attr.kind == FileKind::File {
            let handle = fs.open(&child, OpenMode::read()).await.unwrap();
            // MemFs cuts reads to its max_read.
            let mut data = Vec::new();
            loop {
                let got = fs.read(&handle, data.len() as u64, 1 << 20).await.unwrap();
                if got.is_empty() {
                    break;
                }
                data.extend_from_slice(&got);
            }
            fs.close(handle).await.unwrap();
            line.push_str(&format!(
                " {:x?}",
                data.iter().fold(0u64, |h, &b| h
                    .wrapping_mul(1_000_003)
                    .wrapping_add(u64::from(b)))
            ));
        }
        out.push((child.to_string(), line));
        if entry.attr.kind == FileKind::Dir {
            Box::pin(tree(fs, child, out)).await;
        }
    }
}

fn entry_costs(fs_tree: &[(String, String)]) -> u64 {
    fs_tree
        .iter()
        .map(|(path, _)| ENTRY_COST + path.rsplit('/').next().unwrap().len() as u64)
        .sum()
}

async fn run(steps: Vec<Step>) -> Result<(), TestCaseError> {
    let memfs = MemFs::new();
    let ramfs = RamFs::new(1 << 40);
    let mut handles: Vec<(RemoteHandle, RemoteHandle)> = Vec::new();
    for step in steps {
        match step.clone() {
            Step::Open(p, d, a) => {
                let mode = mode(d, a);
                let (m, r) = (
                    memfs.open(&path(p), mode).await,
                    ramfs.open(&path(p), mode).await,
                );
                prop_assert_eq!(m.is_ok(), r.is_ok(), "{:?}: {:?} {:?}", step, m, r);
                match (m, r) {
                    (Ok(m), Ok(r)) => handles.push((m, r)),
                    (m, r) => prop_assert_eq!(m.err(), r.err(), "{:?}", step),
                }
            }
            Step::Write(h, offset, len, byte) => {
                if let Some((m, r)) = handles.get(h % handles.len().max(1)) {
                    // MemFs refuses writes over its max_write, which RamFs does not have.
                    let data = Bytes::from(vec![byte; len.min(256 * 1024)]);
                    prop_assert_eq!(
                        memfs.write(m, offset, data.clone()).await,
                        ramfs.write(r, offset, data).await,
                        "{:?}",
                        step
                    );
                }
            }
            Step::Read(h, offset, len) => {
                if let Some((m, r)) = handles.get(h % handles.len().max(1)) {
                    prop_assert_eq!(
                        memfs.read(m, offset, len).await,
                        ramfs.read(r, offset, len).await,
                        "{:?}",
                        step
                    );
                    prop_assert_eq!(shape(memfs.fstat(m).await), shape(ramfs.fstat(r).await));
                }
            }
            Step::Close(h) => {
                if !handles.is_empty() {
                    let (m, r) = handles.remove(h % handles.len());
                    prop_assert_eq!(memfs.close(m).await, ramfs.close(r).await);
                }
            }
            Step::Resize(target, by_handle, size) => {
                let changes = AttrChanges {
                    size: Some(size),
                    ..AttrChanges::default()
                };
                let (m, r) = if by_handle && !handles.is_empty() {
                    let (m, r) = &handles[target % handles.len()];
                    (
                        memfs.set_attr(AttrTarget::Handle(m), changes).await,
                        ramfs.set_attr(AttrTarget::Handle(r), changes).await,
                    )
                } else {
                    let at = path(target);
                    (
                        memfs.set_attr(AttrTarget::Path(&at), changes).await,
                        ramfs.set_attr(AttrTarget::Path(&at), changes).await,
                    )
                };
                prop_assert_eq!(shape(m), shape(r), "{:?}", step);
            }
            Step::ReadOnly(p, read_only) => {
                let changes = AttrChanges {
                    read_only: Some(read_only),
                    ..AttrChanges::default()
                };
                prop_assert_eq!(
                    shape(memfs.set_attr(AttrTarget::Path(&path(p)), changes).await),
                    shape(ramfs.set_attr(AttrTarget::Path(&path(p)), changes).await),
                    "{:?}",
                    step
                );
            }
            Step::Mkdir(p) => prop_assert_eq!(
                shape(memfs.mkdir(&path(p)).await),
                shape(ramfs.mkdir(&path(p)).await),
                "{:?}",
                step
            ),
            Step::RemoveFile(p) => prop_assert_eq!(
                memfs.remove_file(&path(p)).await,
                ramfs.remove_file(&path(p)).await,
                "{:?}",
                step
            ),
            Step::RemoveDir(p) => prop_assert_eq!(
                memfs.remove_dir(&path(p)).await,
                ramfs.remove_dir(&path(p)).await,
                "{:?}",
                step
            ),
            Step::Rename(from, to, replace) => prop_assert_eq!(
                memfs.rename(&path(from), &path(to), replace).await,
                ramfs.rename(&path(from), &path(to), replace).await,
                "{:?}",
                step
            ),
        }

        let (mut m, mut r) = (Vec::new(), Vec::new());
        tree(&memfs, RemotePath::root(), &mut m).await;
        tree(&ramfs, RemotePath::root(), &mut r).await;
        prop_assert_eq!(&m, &r, "after {:?}", step);

        // Entries and the data of every file, counting removed ones that are still open.
        let counted = entry_costs(&r);
        let data = ramfs.used() - counted;
        prop_assert!(ramfs.used() >= counted);
        if handles.is_empty() {
            prop_assert_eq!(data, ramfs.snapshot().data_bytes(), "after {:?}", step);
        }
    }
    for (m, r) in handles {
        memfs.close(m).await.unwrap();
        ramfs.close(r).await.unwrap();
    }
    let mut r = Vec::new();
    tree(&ramfs, RemotePath::root(), &mut r).await;
    prop_assert_eq!(
        ramfs.used(),
        entry_costs(&r) + ramfs.snapshot().data_bytes()
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn ramfs_behaves_as_memfs_does(steps in prop::collection::vec(step(), 1..60)) {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(run(steps))?;
    }
}
