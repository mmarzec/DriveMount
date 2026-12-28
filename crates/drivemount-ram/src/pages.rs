// SPDX-License-Identifier: GPL-3.0-or-later

//! A file's data: pages shared by copy-on-write, each holding only the bytes written to it.

use std::collections::{BTreeMap, TryReserveError};
use std::sync::Arc;

/// Files are split into pages of this size. A snapshot shares pages with the file system, and a
/// write copies only the pages it changes (spec §5.11).
pub const PAGE_SIZE: u64 = 64 * 1024;

/// One page's bytes, shared with snapshots. In a `Vec`, as its memory can be asked for and refused
/// ([`page_of`]), and as it can have room to grow in place.
pub(crate) type Page = Arc<Vec<u8>>;

/// Pages past the first, by index.
type PageMap = BTreeMap<u64, Page>;

/// An empty buffer with room for exactly `capacity` bytes, or an error if Windows has no memory for
/// it: `Vec::with_capacity` would end the program.
pub(crate) fn buffer(capacity: usize) -> Result<Vec<u8>, TryReserveError> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(capacity)?;
    Ok(buffer)
}

/// A page of its own holding `data` and no more.
pub(crate) fn page_of(data: &[u8]) -> Result<Page, TryReserveError> {
    let mut page = buffer(data.len())?;
    page.extend_from_slice(data);
    Ok(Arc::new(page))
}

/// The data of one file.
///
/// A page is never longer than [`PAGE_SIZE`] and ends where the last byte written to it ends, so a
/// 1 KiB file takes 1 KiB rather than a whole page. What a page does not hold reads as zeros: the
/// pages that were never written (holes), and the rest of a page past its end. No page holds bytes
/// at or past the file's size, which [`truncate`](Self::truncate) keeps true.
///
/// The first page is kept apart from the others: most files are small, and this spares them a map,
/// which would cost more than a 1 KiB file's data. The map is shared too, so a snapshot of a big
/// file is one pointer; the first change after it copies the map's pointers, not the data.
///
/// Memory for data is asked for before anything changes, and what fails for want of it leaves the
/// file as it was. The few bytes around the data (the map, each page's counts) are not worth that:
/// they come from memory the heap nearly always has.
#[derive(Clone, Default)]
pub(crate) struct Pages {
    first: Option<Page>,
    rest: Option<Arc<PageMap>>,
    /// The sum of the pages' lengths.
    bytes: u64,
    /// The one page that may have room past its end, because it grows by appends. That room is not
    /// in `bytes`, so [`tidy`](Self::tidy) gives it back.
    roomy: Option<u64>,
}

impl Pages {
    /// The memory the data takes: the sum of the pages' lengths.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    fn get(&self, index: u64) -> Option<&Page> {
        if index == 0 {
            self.first.as_ref()
        } else {
            self.rest.as_ref()?.get(&index)
        }
    }

    /// The page at `index`, an empty one if there was none. The map's pointers are copied here if a
    /// snapshot shares it.
    fn entry(&mut self, index: u64) -> &mut Page {
        if index == 0 {
            self.first.get_or_insert_default()
        } else {
            Arc::make_mut(self.rest.get_or_insert_default())
                .entry(index)
                .or_default()
        }
    }

    /// The bytes of the page `index`, to change in place, if no snapshot holds it too.
    fn unshared(&mut self, index: u64) -> Option<&mut Vec<u8>> {
        let page = if index == 0 {
            self.first.as_mut()
        } else {
            Arc::get_mut(self.rest.as_mut()?)?.get_mut(&index)
        };
        Arc::get_mut(page?)
    }

    /// Whether a snapshot, or the map it shares, holds the page `index` too.
    fn is_shared(&self, index: u64) -> bool {
        let map = self.rest.as_ref().filter(|_| index > 0);
        map.is_some_and(|map| Arc::strong_count(map) > 1)
            || self
                .get(index)
                .is_some_and(|page| Arc::strong_count(page) > 1)
    }

    /// The pages from index `from` to `to`, both included, in order.
    fn range(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, &Page)> {
        let first = self
            .first
            .as_ref()
            .filter(|_| from == 0)
            .map(|page| (0, page));
        let rest = self
            .rest
            .as_ref()
            .filter(|_| to >= 1)
            .map(|rest| rest.range(from.max(1)..=to));
        first.into_iter().chain(
            rest.into_iter()
                .flatten()
                .map(|(&index, page)| (index, page)),
        )
    }

    /// The `len` bytes at `offset`, which must not overflow.
    pub(crate) fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, TryReserveError> {
        let mut out = buffer(len)?;
        if len == 0 {
            return Ok(out);
        }
        let end = offset + len as u64;
        for (index, page) in self.range(offset / PAGE_SIZE, (end - 1) / PAGE_SIZE) {
            let page_start = index * PAGE_SIZE;
            let start = offset.max(page_start);
            let end = end.min(page_start + page.len() as u64);
            if start < end {
                // Zeros for the hole before it, if any.
                out.resize((start - offset) as usize, 0);
                out.extend_from_slice(
                    &page[(start - page_start) as usize..(end - page_start) as usize],
                );
            }
        }
        out.resize(len, 0);
        Ok(out)
    }

    /// How many bytes a write of `len` bytes at `offset` would add. `offset + len` must not
    /// overflow.
    pub(crate) fn growth(&self, offset: u64, len: u64) -> u64 {
        let mut growth = 0;
        let mut position = offset;
        let end = offset + len;
        while position < end {
            let index = position / PAGE_SIZE;
            let page_start = index * PAGE_SIZE;
            let end_in_page = end.min(page_start + PAGE_SIZE) - page_start;
            let held = self.get(index).map_or(0, |page| page.len() as u64);
            growth += end_in_page.saturating_sub(held);
            position = page_start + PAGE_SIZE;
        }
        growth
    }

    /// Writes `data` at `offset`, which must not overflow, with the pages `staged` built for this
    /// write beforehand. Pages shared with a snapshot are copied first; the snapshot keeps the old
    /// ones. The pages replaced go into `staged`, to be freed after the lock.
    ///
    /// # Errors
    ///
    /// There is no memory for a page it needs. Nothing has changed then.
    pub(crate) fn write(
        &mut self,
        offset: u64,
        data: &[u8],
        staged: &mut Staged,
    ) -> Result<(), TryReserveError> {
        // Most writes: into one page, in place.
        if staged.pages.is_empty()
            && let mut parts = parts(offset, data)
            && let (Some(part), None) = (parts.next(), parts.next())
            && let Some(page) = self.unshared(part.index)
            && page.capacity() >= part.end()
        {
            let before = page.len();
            part.put_in(page);
            let grown = page.len() - before;
            self.bytes += grown as u64;
            return Ok(());
        }
        for part in parts(offset, data) {
            self.prepare(&part, staged)?;
        }
        for part in parts(offset, data) {
            self.put(&part, staged);
        }
        Ok(())
    }

    /// Sees to it that [`put`](Self::put) needs no memory for `part`: either the page there can take
    /// it in place, or `staged` has the page as it will be.
    fn prepare(&self, part: &Part<'_>, staged: &mut Staged) -> Result<(), TryReserveError> {
        let old = self.get(part.index).map_or(&[][..], |page| &page[..]);
        let slot = staged.slot(part.index);
        if part.at == 0 && old.len() <= part.data.len() && slot.is_some() {
            return Ok(());
        }
        *slot = None;
        let end = part.end();
        let in_place = self
            .get(part.index)
            .is_some_and(|page| page.capacity() >= end)
            && !self.is_shared(part.index);
        if in_place {
            return Ok(());
        }
        let len = end.max(old.len());
        // A page that grows is likely to grow again: with twice the room each time, appends copy it
        // a few times in all, not once each.
        let room = if old.is_empty() || len == old.len() {
            len
        } else {
            len.max(old.len() * 2).min(PAGE_SIZE as usize)
        };
        let mut page = buffer(room)?;
        page.extend_from_slice(&old[..old.len().min(part.at)]);
        page.resize(part.at, 0);
        page.extend_from_slice(part.data);
        page.extend_from_slice(old.get(end..).unwrap_or_default());
        *slot = Some(Arc::new(page));
        Ok(())
    }

    fn put(&mut self, part: &Part<'_>, staged: &mut Staged) {
        let new = staged.slot(part.index).take();
        let page = self.entry(part.index);
        let before = page.len();
        if let Some(new) = new {
            staged.replaced.push(std::mem::replace(page, new));
        } else {
            // In place: `prepare` found it unshared and with room, so nothing is copied here.
            part.put_in(Arc::make_mut(page));
        }
        let has_room = page.capacity() > page.len();
        let grown = page.len() - before;
        self.bytes += grown as u64;
        if has_room && self.roomy != Some(part.index) {
            self.tidy();
            self.roomy = Some(part.index);
        }
    }

    /// Gives back the room kept for appends. For when the file is closed; if there is no memory for
    /// the page that fits, the room stays.
    pub(crate) fn tidy(&mut self) {
        let Some(index) = self.roomy.take() else {
            return;
        };
        if let Some(page) = self.get(index)
            && page.capacity() > page.len()
            && let Ok(fitted) = page_of(page)
        {
            *self.entry(index) = fitted;
        }
    }

    /// Drops the data at and past `size`.
    ///
    /// # Errors
    ///
    /// The page `size` is in is shared with a snapshot, and there is no memory for a copy. Nothing
    /// has changed then.
    pub(crate) fn truncate(&mut self, size: u64) -> Result<(), TryReserveError> {
        let keep = (size % PAGE_SIZE) as usize;
        let index = size / PAGE_SIZE;
        if keep > 0
            && let Some(page) = self.get(index).filter(|page| page.len() > keep)
        {
            let gone = page.len() - keep;
            match page_of(&page[..keep]) {
                Ok(cut) => *self.entry(index) = cut,
                Err(error) if self.is_shared(index) => return Err(error),
                Err(_) => {
                    Arc::make_mut(self.entry(index)).truncate(keep);
                    self.roomy = Some(index);
                }
            }
            self.bytes -= gone as u64;
        }

        let first_gone = size.div_ceil(PAGE_SIZE);
        if first_gone == 0
            && let Some(page) = self.first.take()
        {
            self.bytes -= page.len() as u64;
        }
        let first_gone = first_gone.max(1);
        if let Some(rest) = &mut self.rest
            && rest.range(first_gone..).next().is_some()
        {
            let gone = Arc::make_mut(rest).split_off(&first_gone);
            self.bytes -= gone.values().map(|page| page.len() as u64).sum::<u64>();
            if rest.is_empty() {
                self.rest = None;
            }
        }
        Ok(())
    }

    /// Adds page `index`, which must be past every page held and no longer than [`PAGE_SIZE`]: for
    /// building a file's data from an image, in order.
    pub(crate) fn push(&mut self, index: u64, page: Page) {
        self.bytes += page.len() as u64;
        *self.entry(index) = page;
    }

    /// The pages, in order, as (offset in the file, bytes).
    pub(crate) fn runs(&self) -> impl Iterator<Item = (u64, &[u8])> {
        self.range(0, u64::MAX)
            .map(|(index, page)| (index * PAGE_SIZE, &page[..]))
    }
}

/// What a write puts in one page.
struct Part<'a> {
    /// The page's index.
    index: u64,
    /// Where in the page.
    at: usize,
    data: &'a [u8],
}

impl Part<'_> {
    fn end(&self) -> usize {
        self.at + self.data.len()
    }

    /// Writes it over what `page` holds, and on past that. Needs no memory if there is room.
    fn put_in(&self, page: &mut Vec<u8>) {
        if page.len() < self.at {
            page.resize(self.at, 0);
        }
        let (over, past) = self
            .data
            .split_at(self.data.len().min(page.len() - self.at));
        page[self.at..self.at + over.len()].copy_from_slice(over);
        page.extend_from_slice(past);
    }
}

/// A write of `data` at `offset`, which must not overflow, page by page.
fn parts(offset: u64, data: &[u8]) -> impl Iterator<Item = Part<'_>> {
    let mut position = offset;
    let mut rest = data;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let at = (position % PAGE_SIZE) as usize;
        let (data, after) = rest.split_at(rest.len().min(PAGE_SIZE as usize - at));
        let index = position / PAGE_SIZE;
        position += data.len() as u64;
        rest = after;
        Some(Part { index, at, data })
    })
}

/// Writes shorter than this at the start of a page are copied under the lock; longer ones are
/// staged.
const STAGE_FROM: usize = 16 * 1024;

/// The pages of one write, copied before the file system's lock is taken, so that threads writing
/// big blocks copy (and fault in fresh memory) in parallel and the lock only swaps pointers.
///
/// It starts with a page for each part of the write that starts a page and is at least
/// [`STAGE_FROM`] long. [`Pages::write`] adds those it cannot do without, and leaves the pages they
/// replaced, which are freed when it is dropped, after the lock.
#[derive(Default)]
pub(crate) struct Staged {
    /// The index of the page `pages[0]` is for.
    first: u64,
    /// Empty for a write too short to stage any.
    pages: Vec<Option<Page>>,
    /// The pages replaced.
    replaced: Vec<Page>,
}

impl Staged {
    /// The pages of a write of `data` at `offset`.
    ///
    /// # Errors
    ///
    /// There is no memory for them.
    pub(crate) fn new(offset: u64, data: &[u8]) -> Result<Self, TryReserveError> {
        if offset.checked_add(data.len() as u64).is_none() {
            // The write fails; nothing to stage.
            return Ok(Self::default());
        }
        if data.len() < STAGE_FROM {
            // Nothing big enough.
            return Ok(Self {
                first: offset / PAGE_SIZE,
                ..Self::default()
            });
        }
        let pages = parts(offset, data)
            .map(|part| {
                let whole = part.at == 0 && part.data.len() >= STAGE_FROM;
                whole.then(|| page_of(part.data)).transpose()
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            first: offset / PAGE_SIZE,
            pages,
            replaced: Vec::new(),
        })
    }

    /// Where the page `index` of the write goes.
    fn slot(&mut self, index: u64) -> &mut Option<Page> {
        let at = index.saturating_sub(self.first) as usize;
        if self.pages.len() <= at {
            self.pages.resize(at + 1, None);
        }
        &mut self.pages[at]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: u64 = PAGE_SIZE;

    fn read(pages: &Pages, offset: u64, len: usize) -> Vec<u8> {
        pages.read(offset, len).unwrap()
    }

    fn write(pages: &mut Pages, offset: u64, data: &[u8]) {
        let mut staged = Staged::new(offset, data).unwrap();
        pages.write(offset, data, &mut staged).unwrap();
    }

    fn lengths(pages: &Pages) -> Vec<(u64, usize)> {
        pages
            .runs()
            .map(|(offset, data)| (offset, data.len()))
            .collect()
    }

    #[test]
    fn a_small_file_takes_only_its_bytes() {
        let mut pages = Pages::default();
        assert_eq!(pages.growth(0, 1000), 1000);
        write(&mut pages, 0, &[7; 1000]);
        assert_eq!(pages.bytes(), 1000);
        assert_eq!(lengths(&pages), [(0, 1000)]);
    }

    #[test]
    fn writing_inside_a_page_grows_it_only_to_the_write_s_end() {
        let mut pages = Pages::default();
        write(&mut pages, 10, b"ab");
        assert_eq!(lengths(&pages), [(0, 12)]);
        assert_eq!(read(&pages, 0, 14), b"\0\0\0\0\0\0\0\0\0\0ab\0\0");

        assert_eq!(pages.growth(4, 4), 0, "already held");
        write(&mut pages, 4, b"cd");
        assert_eq!(pages.bytes(), 12);
        assert_eq!(pages.growth(11, 3), 2);
        write(&mut pages, 11, b"xyz");
        assert_eq!(read(&pages, 0, 16), b"\0\0\0\0cd\0\0\0\0axyz\0\0");
        assert_eq!(pages.bytes(), 14);
    }

    #[test]
    fn a_write_across_pages_fills_the_ones_it_covers() {
        let mut pages = Pages::default();
        let data = vec![1; (2 * P) as usize];
        assert_eq!(pages.growth(P / 2, 2 * P), 2 * P + P / 2);
        write(&mut pages, P / 2, &data);
        assert_eq!(
            lengths(&pages),
            [(0, P as usize), (P, P as usize), (2 * P, (P / 2) as usize)]
        );
        assert_eq!(pages.bytes(), 2 * P + P / 2);
        assert_eq!(read(&pages, P / 2 - 1, 2), [0, 1]);
        assert_eq!(read(&pages, 2 * P + P / 2 - 1, 2), [1, 0]);
    }

    #[test]
    fn reading_nothing_at_a_page_boundary_reads_nothing() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &vec![1; (2 * P) as usize]);
        assert!(read(&pages, 2 * P, 0).is_empty());
    }

    #[test]
    fn holes_and_far_offsets_take_nothing() {
        let mut pages = Pages::default();
        write(&mut pages, 1 << 44, b"x");
        assert_eq!(pages.bytes(), 1);
        assert_eq!(read(&pages, (1 << 44) - 2, 4), b"\0\0x\0");
    }

    #[test]
    fn truncating_cuts_the_last_page_and_drops_the_rest() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &vec![3; (3 * P) as usize]);
        pages.truncate(P + 5).unwrap();
        assert_eq!(lengths(&pages), [(0, P as usize), (P, 5)]);
        assert_eq!(pages.bytes(), P + 5);

        pages.truncate(P).unwrap();
        assert_eq!(lengths(&pages), [(0, P as usize)]);
        pages.truncate(P + 100).unwrap();
        assert_eq!(pages.bytes(), P, "growing adds nothing");
        pages.truncate(0).unwrap();
        assert_eq!(pages.bytes(), 0);
        assert!(lengths(&pages).is_empty());
    }

    #[test]
    fn truncating_past_a_short_page_keeps_it() {
        let mut pages = Pages::default();
        write(&mut pages, 0, b"abc");
        pages.truncate(10).unwrap();
        assert_eq!(lengths(&pages), [(0, 3)]);
    }

    #[test]
    fn a_copy_keeps_its_data_when_the_original_changes() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &vec![1; (2 * P) as usize]);
        let copy = pages.clone();

        write(&mut pages, 5, b"changed");
        write(&mut pages, 2 * P, b"more");
        pages.truncate(P / 2).unwrap();

        assert_eq!(copy.bytes(), 2 * P);
        assert_eq!(read(&copy, 0, 12), [1; 12]);
        assert_eq!(read(&copy, P, 4), [1; 4]);
        assert_eq!(read(&pages, 5, 7), b"changed");
    }

    #[test]
    fn a_page_no_one_else_holds_is_changed_in_place() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &[0; 100]);
        write(&mut pages, P, &[0; 100]);
        let first = pages.get(0).unwrap().as_ptr();
        let second = pages.get(1).unwrap().as_ptr();
        write(&mut pages, 10, b"in place");
        write(&mut pages, P + 10, b"in place");
        assert_eq!(pages.get(0).unwrap().as_ptr(), first);
        assert_eq!(pages.get(1).unwrap().as_ptr(), second);
    }

    #[test]
    fn a_small_file_needs_no_map() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &[1; 1000]);
        assert!(pages.rest.is_none());
        write(&mut pages, P + 1, b"x");
        assert!(pages.rest.is_some());
        pages.truncate(P).unwrap();
        assert!(pages.rest.is_none(), "dropped with its last page");
        assert_eq!(pages.bytes(), 1000);
    }

    #[test]
    fn whole_pages_are_staged_and_swapped_in() {
        let mut pages = Pages::default();
        write(&mut pages, 0, &vec![1; (3 * P) as usize]);
        let copy = pages.clone();

        // Page 0's last bytes (not staged: they do not start a page), page 1 whole and the start
        // of page 2.
        let offset = P - 100;
        let data = vec![2; 100 + P as usize + 20_000];
        let mut staged = Staged::new(offset, &data).unwrap();
        let built: Vec<_> = staged.pages.iter().map(Option::is_some).collect();
        assert_eq!(built, [false, true, true]);
        let swapped = staged.pages[1].as_ref().unwrap().as_ptr();

        pages.write(offset, &data, &mut staged).unwrap();
        assert_eq!(pages.get(1).unwrap().as_ptr(), swapped);
        // Page 2 held more than the write covers, so what it held past that was kept.
        assert_eq!(pages.get(2).unwrap().len(), P as usize);
        assert_eq!(read(&pages, P - 100, 3), [2; 3]);
        assert_eq!(read(&pages, 2 * P + 19_999, 2), [2, 1]);
        assert_eq!(pages.bytes(), 3 * P);
        assert_eq!(
            staged.replaced.len(),
            3,
            "the old pages, page 1's and the two shared ones, freed with `staged`"
        );
        assert_eq!(read(&copy, P, 4), [1; 4], "a snapshot keeps the old page");

        // A new page that the staged page covers whole.
        let mut staged = Staged::new(3 * P, &vec![3; STAGE_FROM]).unwrap();
        pages
            .write(3 * P, &vec![3; STAGE_FROM], &mut staged)
            .unwrap();
        assert_eq!(pages.bytes(), 3 * P + STAGE_FROM as u64);
        assert_eq!(read(&pages, 3 * P, 2), [3; 2]);
    }

    #[test]
    fn short_writes_and_writes_past_the_end_stage_nothing() {
        assert!(
            Staged::new(0, &[1; STAGE_FROM - 1])
                .unwrap()
                .pages
                .iter()
                .all(Option::is_none)
        );
        assert!(
            Staged::new(u64::MAX - 10, &[1; 100])
                .unwrap()
                .pages
                .is_empty()
        );
    }

    #[test]
    fn small_appends_copy_a_page_only_a_few_times() {
        let mut pages = Pages::default();
        let (mut moves, mut at) = (0, std::ptr::null());
        let mut expected = Vec::new();
        for index in 0..2 * P / 100 {
            let line = [index as u8; 100];
            write(&mut pages, index * 100, &line);
            expected.extend_from_slice(&line);
            let page = pages.get(index * 100 / P).unwrap();
            if page.as_ptr() != at {
                (moves, at) = (moves + 1, page.as_ptr());
            }
        }
        assert!(moves < 40, "copied {moves} times for 1,310 appends");
        assert_eq!(read(&pages, 0, expected.len()), expected);
        assert_eq!(pages.bytes(), expected.len() as u64);
    }

    #[test]
    fn room_for_appends_is_in_one_page_at_most_and_goes_when_tidied() {
        let room = |pages: &Pages| -> usize {
            let held = pages.range(0, u64::MAX);
            held.map(|(_, page)| page.capacity() - page.len()).sum()
        };
        let mut pages = Pages::default();
        for index in 0..20 {
            write(&mut pages, index * P, &[1; 1000]);
            write(&mut pages, index * P + 1000, b"more");
            assert!((1..1000).contains(&room(&pages)), "{}", room(&pages));
        }
        // What was cut off does not come back with the room.
        pages.truncate(19 * P + 500).unwrap();
        write(&mut pages, 19 * P + 500, b"x");
        write(&mut pages, 19 * P + 600, b"y");
        assert_eq!(read(&pages, 19 * P + 501, 99), [0; 99]);

        let copy = pages.clone();
        pages.tidy();
        assert_eq!(room(&pages), 0);
        assert_eq!(pages.bytes(), 19 * 1004 + 601);
        assert_eq!(
            read(&pages, 0, 20 * P as usize),
            read(&copy, 0, 20 * P as usize)
        );
    }
}
