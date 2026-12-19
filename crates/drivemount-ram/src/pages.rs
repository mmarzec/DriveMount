// SPDX-License-Identifier: GPL-3.0-or-later

//! A file's data: pages shared by copy-on-write, each holding only the bytes written to it.

use std::collections::BTreeMap;
use std::sync::Arc;

/// Files are split into pages of this size. A snapshot shares pages with the file system, and a
/// write copies only the pages it changes (spec §5.11).
pub const PAGE_SIZE: u64 = 64 * 1024;

/// Pages past the first, by index.
type PageMap = BTreeMap<u64, Arc<[u8]>>;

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
#[derive(Clone, Default)]
pub(crate) struct Pages {
    first: Option<Arc<[u8]>>,
    rest: Option<Arc<PageMap>>,
    /// The sum of the pages' lengths.
    bytes: u64,
}

impl Pages {
    /// The memory the data takes: the sum of the pages' lengths.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    fn get(&self, index: u64) -> Option<&Arc<[u8]>> {
        if index == 0 {
            self.first.as_ref()
        } else {
            self.rest.as_ref()?.get(&index)
        }
    }

    /// The pages from index `from` to `to`, both included, in order.
    fn range(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, &Arc<[u8]>)> {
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

    /// Copies the bytes at `offset` into `out`, which must hold zeros, as holes are left alone.
    pub(crate) fn read(&self, offset: u64, out: &mut [u8]) {
        if out.is_empty() {
            return;
        }
        let last = offset + out.len() as u64 - 1;
        for (index, page) in self.range(offset / PAGE_SIZE, last / PAGE_SIZE) {
            let page_start = index * PAGE_SIZE;
            let start = offset.max(page_start);
            let end = (offset + out.len() as u64).min(page_start + page.len() as u64);
            if start < end {
                let from = (start - page_start) as usize..(end - page_start) as usize;
                let to = (start - offset) as usize..(end - offset) as usize;
                out[to].copy_from_slice(&page[from]);
            }
        }
    }

    /// How many bytes [`write`](Self::write) of `len` bytes at `offset` would add. `offset + len`
    /// must not overflow.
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

    /// Writes `data` at `offset`, which must not overflow. Pages shared with a snapshot are copied
    /// first; the snapshot keeps the old ones.
    #[cfg(test)]
    pub(crate) fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_staged(offset, data, &mut Staged::default());
    }

    /// [`write`](Self::write) with the pages `staged` built for this write beforehand: a page it
    /// holds replaces the file's page if it covers all of that page's bytes, and the page it
    /// replaces goes into `staged`, to be freed after the lock.
    pub(crate) fn write_staged(&mut self, offset: u64, data: &[u8], staged: &mut Staged) {
        let mut position = offset;
        let mut rest = data;
        while !rest.is_empty() {
            let index = position / PAGE_SIZE;
            let in_page = (position % PAGE_SIZE) as usize;
            let count = rest.len().min(PAGE_SIZE as usize - in_page);
            let (chunk, after) = rest.split_at(count);
            let end = in_page + count;
            let page = if index == 0 {
                self.first.get_or_insert_with(|| Arc::from([]))
            } else {
                // The map's pointers are copied here if a snapshot shares it.
                Arc::make_mut(self.rest.get_or_insert_default())
                    .entry(index)
                    .or_insert_with(|| Arc::from([]))
            };
            if let Some(new) = staged
                .take(index)
                .filter(|_| in_page == 0 && page.len() <= count)
            {
                self.bytes += (count - page.len()) as u64;
                staged.keep(std::mem::replace(page, new));
            } else if page.len() >= end {
                // In place, unless a snapshot holds the page.
                Arc::make_mut(page)[in_page..end].copy_from_slice(chunk);
            } else {
                self.bytes += (end - page.len()) as u64;
                *page = grown(page, in_page, chunk);
            }
            position += count as u64;
            rest = after;
        }
    }

    /// Drops the data at and past `size`.
    pub(crate) fn truncate(&mut self, size: u64) {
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

        let keep = (size % PAGE_SIZE) as usize;
        let index = size / PAGE_SIZE;
        if keep > 0 && self.get(index).is_some_and(|page| page.len() > keep) {
            let page = if index == 0 {
                self.first.as_mut()
            } else {
                self.rest
                    .as_mut()
                    .and_then(|rest| Arc::make_mut(rest).get_mut(&index))
            };
            if let Some(page) = page {
                self.bytes -= (page.len() - keep) as u64;
                *page = Arc::from(&page[..keep]);
            }
        }
    }

    /// Adds page `index`, which must be past every page held and no longer than [`PAGE_SIZE`]: for
    /// building a file's data from an image, in order.
    pub(crate) fn push(&mut self, index: u64, page: Arc<[u8]>) {
        self.bytes += page.len() as u64;
        if index == 0 {
            self.first = Some(page);
        } else {
            Arc::make_mut(self.rest.get_or_insert_default()).insert(index, page);
        }
    }

    /// The pages, in order, as (offset in the file, bytes).
    pub(crate) fn runs(&self) -> impl Iterator<Item = (u64, &[u8])> {
        self.range(0, u64::MAX)
            .map(|(index, page)| (index * PAGE_SIZE, &page[..]))
    }
}

/// Writes shorter than this at the start of a page are copied under the lock; longer ones are
/// staged.
const STAGE_FROM: usize = 16 * 1024;

/// The pages of one write, copied before the file system's lock is taken, so that threads writing
/// big blocks copy (and fault in fresh memory) in parallel and the lock only swaps pointers.
///
/// It holds a page for each part of the write that starts a page and is at least [`STAGE_FROM`]
/// long. After [`Pages::write_staged`] it holds the pages they replaced, which are freed when it is
/// dropped, after the lock.
#[derive(Default)]
pub(crate) struct Staged {
    /// The index of the page `pages[0]` is for.
    first: u64,
    pages: Vec<Option<Arc<[u8]>>>,
    /// The pages replaced.
    replaced: Vec<Arc<[u8]>>,
}

impl Staged {
    /// The pages of a write of `data` at `offset`, which must not overflow.
    pub(crate) fn new(offset: u64, data: &[u8]) -> Self {
        if offset.checked_add(data.len() as u64).is_none() {
            // The write fails; nothing to stage.
            return Self::default();
        }
        let first = offset / PAGE_SIZE;
        let mut pages = Vec::new();
        let mut position = offset;
        let mut rest = data;
        while !rest.is_empty() {
            let in_page = (position % PAGE_SIZE) as usize;
            let count = rest.len().min(PAGE_SIZE as usize - in_page);
            let (chunk, after) = rest.split_at(count);
            pages.push((in_page == 0 && count >= STAGE_FROM).then(|| Arc::from(chunk)));
            position += count as u64;
            rest = after;
        }
        Self {
            first,
            pages,
            replaced: Vec::new(),
        }
    }

    fn take(&mut self, index: u64) -> Option<Arc<[u8]>> {
        let at = usize::try_from(index.checked_sub(self.first)?).ok()?;
        self.pages.get_mut(at)?.take()
    }

    fn keep(&mut self, page: Arc<[u8]>) {
        self.replaced.push(page);
    }
}

/// A new page, longer than `old`: `old`, zeros up to `at`, then `chunk`, which ends past `old`.
fn grown(old: &[u8], at: usize, chunk: &[u8]) -> Arc<[u8]> {
    if old.is_empty() && at == 0 {
        return Arc::from(chunk);
    }
    let mut page = Vec::with_capacity(at + chunk.len());
    page.extend_from_slice(&old[..old.len().min(at)]);
    page.resize(at, 0);
    page.extend_from_slice(chunk);
    Arc::from(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: u64 = PAGE_SIZE;

    fn read(pages: &Pages, offset: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        pages.read(offset, &mut out);
        out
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
        pages.write(0, &[7; 1000]);
        assert_eq!(pages.bytes(), 1000);
        assert_eq!(lengths(&pages), [(0, 1000)]);
    }

    #[test]
    fn writing_inside_a_page_grows_it_only_to_the_write_s_end() {
        let mut pages = Pages::default();
        pages.write(10, b"ab");
        assert_eq!(lengths(&pages), [(0, 12)]);
        assert_eq!(read(&pages, 0, 14), b"\0\0\0\0\0\0\0\0\0\0ab\0\0");

        assert_eq!(pages.growth(4, 4), 0, "already held");
        pages.write(4, b"cd");
        assert_eq!(pages.bytes(), 12);
        assert_eq!(pages.growth(11, 3), 2);
        pages.write(11, b"xyz");
        assert_eq!(read(&pages, 0, 16), b"\0\0\0\0cd\0\0\0\0axyz\0\0");
        assert_eq!(pages.bytes(), 14);
    }

    #[test]
    fn a_write_across_pages_fills_the_ones_it_covers() {
        let mut pages = Pages::default();
        let data = vec![1; (2 * P) as usize];
        assert_eq!(pages.growth(P / 2, 2 * P), 2 * P + P / 2);
        pages.write(P / 2, &data);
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
        pages.write(0, &vec![1; (2 * P) as usize]);
        assert!(read(&pages, 2 * P, 0).is_empty());
    }

    #[test]
    fn holes_and_far_offsets_take_nothing() {
        let mut pages = Pages::default();
        pages.write(1 << 44, b"x");
        assert_eq!(pages.bytes(), 1);
        assert_eq!(read(&pages, (1 << 44) - 2, 4), b"\0\0x\0");
    }

    #[test]
    fn truncating_cuts_the_last_page_and_drops_the_rest() {
        let mut pages = Pages::default();
        pages.write(0, &vec![3; (3 * P) as usize]);
        pages.truncate(P + 5);
        assert_eq!(lengths(&pages), [(0, P as usize), (P, 5)]);
        assert_eq!(pages.bytes(), P + 5);

        pages.truncate(P);
        assert_eq!(lengths(&pages), [(0, P as usize)]);
        pages.truncate(P + 100);
        assert_eq!(pages.bytes(), P, "growing adds nothing");
        pages.truncate(0);
        assert_eq!(pages.bytes(), 0);
        assert!(lengths(&pages).is_empty());
    }

    #[test]
    fn truncating_past_a_short_page_keeps_it() {
        let mut pages = Pages::default();
        pages.write(0, b"abc");
        pages.truncate(10);
        assert_eq!(lengths(&pages), [(0, 3)]);
    }

    #[test]
    fn a_copy_keeps_its_data_when_the_original_changes() {
        let mut pages = Pages::default();
        pages.write(0, &vec![1; (2 * P) as usize]);
        let copy = pages.clone();

        pages.write(5, b"changed");
        pages.write(2 * P, b"more");
        pages.truncate(P / 2);

        assert_eq!(copy.bytes(), 2 * P);
        assert_eq!(read(&copy, 0, 12), [1; 12]);
        assert_eq!(read(&copy, P, 4), [1; 4]);
        assert_eq!(read(&pages, 5, 7), b"changed");
    }

    #[test]
    fn a_page_no_one_else_holds_is_changed_in_place() {
        let mut pages = Pages::default();
        pages.write(0, &[0; 100]);
        pages.write(P, &[0; 100]);
        let first = pages.get(0).unwrap().as_ptr();
        let second = pages.get(1).unwrap().as_ptr();
        pages.write(10, b"in place");
        pages.write(P + 10, b"in place");
        assert_eq!(pages.get(0).unwrap().as_ptr(), first);
        assert_eq!(pages.get(1).unwrap().as_ptr(), second);
    }

    #[test]
    fn a_small_file_needs_no_map() {
        let mut pages = Pages::default();
        pages.write(0, &[1; 1000]);
        assert!(pages.rest.is_none());
        pages.write(P + 1, b"x");
        assert!(pages.rest.is_some());
        pages.truncate(P);
        assert!(pages.rest.is_none(), "dropped with its last page");
        assert_eq!(pages.bytes(), 1000);
    }

    #[test]
    fn whole_pages_are_staged_and_swapped_in() {
        let mut pages = Pages::default();
        pages.write(0, &vec![1; (3 * P) as usize]);
        let copy = pages.clone();

        // Page 0's last bytes (not staged: they do not start a page), page 1 whole and the start
        // of page 2.
        let offset = P - 100;
        let data = vec![2; 100 + P as usize + 20_000];
        let mut staged = Staged::new(offset, &data);
        let built: Vec<_> = staged.pages.iter().map(Option::is_some).collect();
        assert_eq!(built, [false, true, true]);
        let swapped = staged.pages[1].as_ref().unwrap().as_ptr();

        pages.write_staged(offset, &data, &mut staged);
        assert_eq!(pages.get(1).unwrap().as_ptr(), swapped);
        // Page 2 held more than the write covers, so it was changed in place instead.
        assert_eq!(pages.get(2).unwrap().len(), P as usize);
        assert_eq!(read(&pages, P - 100, 3), [2; 3]);
        assert_eq!(read(&pages, 2 * P + 19_999, 2), [2, 1]);
        assert_eq!(pages.bytes(), 3 * P);
        assert_eq!(
            staged.replaced.len(),
            1,
            "page 1's old copy, freed with `staged`"
        );
        assert_eq!(read(&copy, P, 4), [1; 4], "a snapshot keeps the old page");

        // A new page that the staged page covers whole.
        let mut staged = Staged::new(3 * P, &vec![3; STAGE_FROM]);
        pages.write_staged(3 * P, &vec![3; STAGE_FROM], &mut staged);
        assert_eq!(pages.bytes(), 3 * P + STAGE_FROM as u64);
        assert_eq!(read(&pages, 3 * P, 2), [3; 2]);
    }

    #[test]
    fn short_writes_and_writes_past_the_end_stage_nothing() {
        assert!(
            Staged::new(0, &[1; STAGE_FROM - 1])
                .pages
                .iter()
                .all(Option::is_none)
        );
        assert!(Staged::new(u64::MAX - 10, &[1; 100]).pages.is_empty());
    }
}
