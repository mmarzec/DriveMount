// SPDX-License-Identifier: GPL-3.0-or-later

//! The RAM disk (spec §5.11): [`RamFs`], a [`RemoteFs`](drivemount_vfs::RemoteFs) kept in this
//! process's memory, with a size limit, copy-on-write pages and [`Snapshot`]s for saving, and
//! [`RamConnector`], which gives a drive the same one for the whole mount.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! use drivemount_ram::RamFs;
//! use drivemount_vfs::{Bytes, Disposition, OpenMode, RemoteFs, RemotePath};
//!
//! let fs = RamFs::new(16 << 20);
//! let path = RemotePath::new("/Notes.txt").unwrap();
//! let handle = fs.open(&path, OpenMode::write(Disposition::CreateNew)).await.unwrap();
//! fs.write(&handle, 0, Bytes::from_static(b"hello")).await.unwrap();
//! fs.close(handle).await.unwrap();
//!
//! let root = RemotePath::root();
//! assert!(fs.status().borrow().holds_data);
//! assert_eq!(fs.find_name(&root, "NOTES.TXT").await.unwrap(), Ok(Some("Notes.txt".to_owned())));
//!
//! let snapshot = fs.snapshot();
//! assert_eq!(snapshot.changes(), fs.changes());
//! assert_eq!(snapshot.data_bytes(), 5);
//! # }
//! ```
//!
//! Portable: it has no Windows dependencies, so it builds and tests on Linux.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod connector;
mod files;
mod fs;
mod image;
mod pages;
mod saver;
mod snapshot;

pub use connector::RamConnector;
pub use files::{ImageFiles, Replace};
pub use fs::{ENTRY_COST, RamFs};
pub use image::{
    IMAGE_VERSION, ImageError, ImageHeader, ImageInfo, ImageMeta, Loaded, Progress, read_image,
    read_image_info, write_image,
};
pub use pages::PAGE_SIZE;
pub use saver::{Flush, Saver, Saving, Timer, save_reason};
pub use snapshot::{Snapshot, SnapshotEntry};
