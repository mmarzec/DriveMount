// SPDX-License-Identifier: GPL-3.0-or-later

//! A disk's image on a real disk (spec §5.11, §6.5): `<id>.dmram`, written as `<id>.dmram.tmp` and
//! moved over it once whole, and `<id>.dmram.bad` for one set aside by *Mount empty*.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::image::{
    ImageError, ImageInfo, ImageMeta, Loaded, Progress, read_image, read_image_info, write_image,
};
use crate::snapshot::Snapshot;

/// Moves a file over another in one step, replacing it, and returns once that is on the disk.
pub type Replace = fn(&Path, &Path) -> io::Result<()>;

/// `rename`, which replaces in one step on every platform: `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING` on Windows. The app gives `drivemount_win::files::replace`, which
/// also waits for the move to reach the disk.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Reads are gathered into blocks this size.
const READ_BUFFER: usize = 4 << 20;

/// Where one disk's image files are, and how they are written.
#[derive(Clone)]
pub struct ImageFiles {
    folder: PathBuf,
    /// Whether the folder is the default one, which is made when first needed (FR-RAM-08). A
    /// chosen folder must be there: one that is not, as on a removed USB disk, is an error.
    default_folder: bool,
    id: String,
    replace: Replace,
}

impl fmt::Debug for ImageFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageFiles")
            .field("folder", &self.folder)
            .field("default_folder", &self.default_folder)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl ImageFiles {
    /// The images of the disk `id` (its profile's id) in `folder`, moved into place with `rename`.
    #[must_use]
    pub fn new(folder: PathBuf, default_folder: bool, id: impl fmt::Display) -> Self {
        Self {
            folder,
            default_folder,
            id: id.to_string(),
            replace: rename,
        }
    }

    /// The same, moved into place with `replace`.
    #[must_use]
    pub fn with_replace(self, replace: Replace) -> Self {
        Self { replace, ..self }
    }

    /// The folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// `<id>.dmram`, the image.
    #[must_use]
    pub fn image(&self) -> PathBuf {
        self.folder.join(format!("{}.dmram", self.id))
    }

    /// `<id>.dmram.tmp`, a save on its way.
    #[must_use]
    pub fn temporary(&self) -> PathBuf {
        self.folder.join(format!("{}.dmram.tmp", self.id))
    }

    /// `<id>.dmram.bad`, an image set aside.
    #[must_use]
    pub fn bad(&self) -> PathBuf {
        self.folder.join(format!("{}.dmram.bad", self.id))
    }

    /// Checks that a chosen folder is there.
    fn folder_there(&self) -> Result<(), ImageError> {
        match fs::metadata(&self.folder) {
            Ok(metadata) if metadata.is_dir() => Ok(()),
            Ok(_) => Err(ImageError::FolderMissing(self.folder.clone())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Err(ImageError::FolderMissing(self.folder.clone()))
            }
            Err(error) => Err(ImageError::Io(error)),
        }
    }

    /// Opens the image, `None` when there is none: a new disk, or a default folder not made yet.
    fn open(&self) -> Result<Option<File>, ImageError> {
        if !self.default_folder {
            self.folder_there()?;
        }
        match File::open(self.image()) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ImageError::Io(error)),
        }
    }

    /// Reads the image into a file system of `capacity` bytes, checking all of it (FR-RAM-07).
    /// `None` when there is no image: the disk starts empty. `progress` is as for [`read_image`].
    /// The files are left as they are, whatever happens.
    ///
    /// # Errors
    ///
    /// [`ImageError::FolderMissing`] for a chosen folder that is not there, and what
    /// [`read_image`] gives.
    pub fn load(
        &self,
        capacity: u64,
        progress: impl FnMut(Progress) -> ControlFlow<()>,
    ) -> Result<Option<Loaded>, ImageError> {
        let Some(file) = self.open()? else {
            return Ok(None);
        };
        read_image(
            BufReader::with_capacity(READ_BUFFER, file),
            capacity,
            progress,
        )
        .map(Some)
    }

    /// What the image holds, from its header and tree. `None` when there is none.
    ///
    /// # Errors
    ///
    /// As [`load`](Self::load), less the data's checks.
    pub fn info(&self) -> Result<Option<ImageInfo>, ImageError> {
        let Some(file) = self.open()? else {
            return Ok(None);
        };
        read_image_info(BufReader::new(file)).map(Some)
    }

    /// Writes `snapshot` as the image: to `<id>.dmram.tmp` first, replacing any left by a crash,
    /// flushed to the disk, then moved over `<id>.dmram`. Until the move, the previous image is the
    /// one on the disk, whole; if anything fails, it stays and the `.tmp` is removed (FR-RAM-05,
    /// FR-RAM-06). The default folder is made if it is not there. Returns the image's length.
    ///
    /// It blocks for as long as the writing takes: run it on a blocking thread.
    ///
    /// # Errors
    ///
    /// What the disk says: full, access denied, the folder gone.
    pub fn save(
        &self,
        snapshot: &Snapshot,
        meta: ImageMeta,
        progress: impl FnMut(Progress),
    ) -> io::Result<u64> {
        self.save_through(snapshot, meta, progress, |file| file)
    }

    /// [`save`](Self::save), writing through what `wrap` makes of the file.
    fn save_through<W: Write>(
        &self,
        snapshot: &Snapshot,
        meta: ImageMeta,
        progress: impl FnMut(Progress),
        wrap: impl FnOnce(File) -> W,
    ) -> io::Result<u64> {
        if self.default_folder {
            fs::create_dir_all(&self.folder)?;
        }
        let temporary = self.temporary();
        let written = (|| {
            let file = File::create(&temporary)?;
            let mut out = wrap(file.try_clone()?);
            let length = write_image(snapshot, meta, &mut out, progress)?;
            out.flush()?;
            drop(out);
            file.sync_all()?;
            drop(file);
            (self.replace)(&temporary, &self.image())?;
            Ok(length)
        })();
        if written.is_err() {
            // The image is as it was; only the half-written copy goes. If even that fails, the next
            // save replaces it.
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    /// Sets the image aside as `<id>.dmram.bad`, replacing an older one, for *Mount empty*
    /// (FR-RAM-07, OD-12). Nothing happens when there is no image.
    ///
    /// # Errors
    ///
    /// What the disk says.
    pub fn set_aside(&self) -> io::Result<()> {
        match (self.replace)(&self.image(), &self.bad()) {
            Err(error) if error.kind() == ErrorKind::NotFound && !self.image().exists() => Ok(()),
            other => other,
        }
    }

    /// Moves the image to `to`'s folder, for a disk whose folder Save changes (FR-RAM-11), with
    /// `mover`, which may have to copy it to another volume. `to`'s folder is made if it is the
    /// default one. An image already there is replaced: the one being moved is newer. Nothing
    /// happens when there is no image or the folder is the same. A `.bad` stays where it is.
    ///
    /// # Errors
    ///
    /// What the disk says. The image is still in this folder.
    pub fn move_to(&self, to: &Self, mover: Replace) -> io::Result<()> {
        if same_folder(&self.folder, &to.folder) || !self.image().try_exists()? {
            return Ok(());
        }
        if to.default_folder {
            fs::create_dir_all(&to.folder)?;
        }
        mover(&self.image(), &to.image())
    }

    /// Deletes the image, a `.tmp` and a `.bad`, for a profile that is deleted (FR-PROF-07, spec
    /// §6.5), and then the folder if it is the default one and nothing else is in it. A chosen
    /// folder always stays. A file, or a folder, that is not there is not an error.
    ///
    /// # Errors
    ///
    /// The first file that could not be deleted. The others were still tried.
    pub fn delete_all(&self) -> io::Result<()> {
        let mut first = None;
        for file in [self.image(), self.temporary(), self.bad()] {
            match fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    first.get_or_insert(error);
                }
            }
        }
        if let Some(error) = first {
            return Err(error);
        }
        // Only an empty folder goes; one that holds anything else keeps it.
        if self.default_folder
            && let Err(error) = fs::remove_dir(&self.folder)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::info!(folder = %self.folder.display(), %error, "the image folder stays");
        }
        Ok(())
    }
}

/// Whether two paths name one folder as Windows sees them: case and a final separator aside.
fn same_folder(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use drivemount_vfs::{Bytes, Disposition, OpenMode, RemoteFs, RemotePath};

    use super::*;
    use crate::RamFs;

    fn meta(generation: u64) -> ImageMeta {
        ImageMeta {
            capacity: 64 << 20,
            generation,
            saved_at: UNIX_EPOCH,
        }
    }

    async fn disk(data: &[u8]) -> RamFs {
        let fs = RamFs::new(64 << 20);
        let path = RemotePath::new("/file").unwrap();
        let handle = fs
            .open(&path, OpenMode::write(Disposition::CreateNew))
            .await
            .unwrap();
        fs.write(&handle, 0, Bytes::copy_from_slice(data))
            .await
            .unwrap();
        fs.close(handle).await.unwrap();
        fs
    }

    /// Fails with a full disk once `room` bytes have gone through.
    struct FillsUp<W> {
        inner: W,
        room: usize,
    }

    impl<W: Write> Write for FillsUp<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.len() > self.room {
                return Err(io::Error::from(ErrorKind::StorageFull));
            }
            self.room -= buf.len();
            self.inner.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    #[tokio::test]
    async fn a_save_on_a_full_disk_fails_and_leaves_the_old_image_byte_for_byte() {
        let folder = tempfile::tempdir().unwrap();
        let files = ImageFiles::new(folder.path().to_owned(), false, "disk");
        files
            .save(&disk(b"old").await.snapshot(), meta(1), |_| {})
            .unwrap();
        let old = fs::read(files.image()).unwrap();

        let big = disk(&[7; 8 << 20]).await;
        let error = files
            .save_through(
                &big.snapshot(),
                meta(2),
                |_| {},
                |file| FillsUp {
                    inner: file,
                    room: 5 << 20,
                },
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::StorageFull);
        assert_eq!(fs::read(files.image()).unwrap(), old);
        assert!(!files.temporary().exists(), "the half-written copy is gone");
        let loaded = files
            .load(64 << 20, |_| ControlFlow::Continue(()))
            .unwrap()
            .unwrap();
        assert_eq!(loaded.header.generation, 1);
    }

    #[tokio::test]
    async fn a_failed_move_leaves_the_old_image() {
        fn refuse(_: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::from(ErrorKind::PermissionDenied))
        }
        let folder = tempfile::tempdir().unwrap();
        let files = ImageFiles::new(folder.path().to_owned(), false, "disk");
        files
            .save(&disk(b"old").await.snapshot(), meta(1), |_| {})
            .unwrap();
        let old = fs::read(files.image()).unwrap();
        let refusing = files.clone().with_replace(refuse);
        let error = refusing
            .save(&disk(b"new").await.snapshot(), meta(2), |_| {})
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(fs::read(files.image()).unwrap(), old);
        assert!(!files.temporary().exists());
    }
}
