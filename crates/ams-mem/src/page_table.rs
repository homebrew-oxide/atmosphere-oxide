// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The bookkeeping of the standard allocator. It knows pages and offsets, but not the memory itself.
//!
//! The memory is divided into spans of pages. A span is free, or it is one large block, or it is
//! divided into chunks of the same size. The first page of a span says which, and the last page of a
//! free span says where it starts, so a span finds both of its neighbors.

use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// The size of a page of the allocator.
pub const PAGE_SIZE: usize = 0x1000;

/// The alignment that every block has.
pub const MIN_ALIGN: usize = CHUNK_GRANULARITY;

const CHUNK_GRANULARITY: usize = 0x10;

#[derive(Clone, Copy)]
#[doc(alias = "ClassInfo")]
struct Class {
    pages: usize,
    chunk_size: usize,
}

impl Class {
    const fn chunks(self) -> usize {
        self.pages * PAGE_SIZE / self.chunk_size
    }
}

macro_rules! classes {
    ($($pages:literal, $chunk_size:literal;)*) => {
        [$(Class { pages: $pages, chunk_size: $chunk_size }),*]
    };
}

/// The number of classes for blocks.
pub const CLASS_COUNT: usize = CLASSES.len() - 1;

/// The class for blocks that the allocator needs itself.
const SYSTEM_CLASS: usize = CLASS_COUNT;

/// The size of the blocks of [`PageTable::allocate_system_block`].
pub const MAX_SYSTEM_BLOCK_SIZE: usize = CLASSES[SYSTEM_CLASS].chunk_size;

/// The sizes of chunks, and how many pages waste little space with them. The last one is for the
/// allocator itself.
#[doc(alias = "ClassInfos")]
const CLASSES: [Class; 57] = classes! {
    1, 0x010; 1, 0x020; 3, 0x030; 1, 0x040; 1, 0x050; 3, 0x060; 2, 0x070; 1, 0x080;
    3, 0x090; 2, 0x0A0; 1, 0x0B0; 3, 0x0C0; 3, 0x0D0; 1, 0x0E0; 1, 0x0F0; 1, 0x100;
    1, 0x110; 1, 0x120; 3, 0x130; 3, 0x140; 1, 0x150; 2, 0x160; 1, 0x170; 3, 0x180;
    1, 0x190; 3, 0x1A0; 3, 0x1B0; 1, 0x1C0; 3, 0x1D0; 2, 0x1E0; 1, 0x200; 3, 0x210;
    2, 0x220; 1, 0x240; 3, 0x260; 2, 0x270; 3, 0x280; 1, 0x2A0; 3, 0x2D0; 2, 0x2E0;
    3, 0x300; 1, 0x330; 3, 0x360; 2, 0x380; 3, 0x3B0; 1, 0x400; 3, 0x450; 2, 0x490;
    3, 0x4C0; 1, 0x550; 3, 0x600; 2, 0x660; 3, 0x6D0; 1, 0x800; 3, 0x990; 2, 0xAA0;
    1, 0x400;
};

const MAX_CHUNK_SIZE: usize = CLASSES[CLASS_COUNT - 1].chunk_size;

/// Returns the size of the chunks of a class.
#[doc(alias = "GetChunkSize")]
pub fn chunk_size(class: usize) -> usize {
    CLASSES[class].chunk_size
}

/// The first class with chunks of at least a multiple of the granularity.
#[doc(alias = "SizeToClass")]
const FIRST_CLASS: [u8; MAX_CHUNK_SIZE / CHUNK_GRANULARITY + 1] = {
    let mut table = [0; MAX_CHUNK_SIZE / CHUNK_GRANULARITY + 1];
    let mut class = 0;
    let mut index = 0;
    while index < table.len() {
        while CLASSES[class].chunk_size < index * CHUNK_GRANULARITY {
            class += 1;
        }
        table[index] = class as u8;
        index += 1;
    }
    table
};

/// Returns the classes for blocks of the given layout. The first one is the best.
#[doc(alias = "GetClassFromSize")]
pub fn classes(size: usize, align: usize) -> impl Iterator<Item = usize> {
    let index = size.div_ceil(CHUNK_GRANULARITY);
    let first = FIRST_CLASS
        .get(index)
        .map_or(CLASS_COUNT, |class| usize::from(*class));
    (first..CLASS_COUNT).filter(move |class| CLASSES[*class].chunk_size.is_multiple_of(align))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Not the first page of a span.
    Inside,
    /// The last page of a free span with more than one page.
    FreeEnd,
    /// A page of a span with chunks, but not the first one.
    ChunksInside,
    Free,
    Large,
    Chunks,
}

const NONE: u32 = u32::MAX;

const WORDS: usize = (PAGE_SIZE / CHUNK_GRANULARITY).div_ceil(64);

const _: () = {
    let mut class = 0;
    while class < CLASSES.len() {
        assert!(CLASSES[class].chunks() <= WORDS * 64);
        class += 1;
    }
};

/// What the allocator knows about a page.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "Span")]
pub struct Page {
    kind: Kind,
    class: u8,
    used_chunks: u16,
    /// The number of pages if this is the first page of a span, or else the index of that page.
    span: u32,
    previous: u32,
    next: u32,
    /// The chunks in use, one bit for each.
    chunks: [u64; WORDS],
}

impl Page {
    pub const EMPTY: Self = Self {
        kind: Kind::Inside,
        class: 0,
        used_chunks: 0,
        span: 0,
        previous: NONE,
        next: NONE,
        chunks: [0; WORDS],
    };
}

/// Spans with the same property.
#[derive(Clone, Copy, Debug)]
struct List {
    first: u32,
}

impl List {
    const EMPTY: Self = Self { first: NONE };

    fn first(self) -> Option<usize> {
        Self::index(self.first)
    }

    fn index(link: u32) -> Option<usize> {
        (link != NONE).then_some(link as usize)
    }

    fn iter(self, pages: &[Page]) -> impl Iterator<Item = usize> {
        core::iter::successors(self.first(), |index| Self::index(pages[*index].next))
    }

    fn add(&mut self, pages: &mut [Page], index: usize) {
        if self.first != NONE {
            pages[self.first as usize].previous = index as u32;
        }
        pages[index].previous = NONE;
        pages[index].next = self.first;
        self.first = index as u32;
    }

    fn remove(&mut self, pages: &mut [Page], index: usize) {
        let Page { previous, next, .. } = pages[index];
        match previous {
            NONE => self.first = next,
            previous => pages[previous as usize].next = next,
        }
        if next != NONE {
            pages[next as usize].previous = previous;
        }
    }
}

/// There is a list for free spans of each number of pages. The last one also has all larger spans.
const FREE_LISTS: usize = 256;

fn free_list(count: usize) -> usize {
    count.min(FREE_LISTS) - 1
}

/// The state of all pages.
#[doc(alias = "TlsHeapCentral")]
#[derive(Debug)]
pub struct PageTable<'a> {
    pages: &'a mut [Page],
    /// One more than the class of the chunks in a page, or zero if it has none for blocks. This can
    /// be read without the table.
    page_classes: &'a [AtomicU8],
    /// The number of the first page if they are counted from the address zero.
    first_number: usize,
    free: [List; FREE_LISTS],
    /// The lists above that are not empty, one bit for each.
    has_free: [u64; FREE_LISTS / 64],
    /// The spans of each class that have a free chunk.
    partly_used: [List; CLASSES.len()],
}

/// How much memory is left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub total_free_size: usize,
    pub largest_free_size: usize,
}

/// Where the block at an offset is stored.
#[derive(Clone, Copy)]
enum Place {
    Large { index: usize },
    Chunk { index: usize, chunk: usize },
}

impl<'a> PageTable<'a> {
    /// A table without pages.
    pub const fn empty() -> PageTable<'static> {
        PageTable {
            pages: &mut [],
            page_classes: &[],
            first_number: 0,
            free: [List::EMPTY; FREE_LISTS],
            has_free: [0; FREE_LISTS / 64],
            partly_used: [List::EMPTY; CLASSES.len()],
        }
    }

    /// Manages pages of which all are free. The first one starts at `address`. There must be a zero
    /// in `page_classes` for each of them.
    pub fn new(pages: &'a mut [Page], page_classes: &'a [AtomicU8], address: usize) -> Self {
        let count = pages.len();
        assert!(address.is_multiple_of(PAGE_SIZE) && (1..NONE as usize).contains(&count));
        assert_eq!(count, page_classes.len());
        pages.fill(Page::EMPTY);
        let mut table = Self {
            pages,
            page_classes,
            first_number: address / PAGE_SIZE,
            ..PageTable::empty()
        };
        table.add_free(0, count);
        table
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn page_classes(&self) -> &'a [AtomicU8] {
        self.page_classes
    }

    /// Allocates a block of a class, and of no other one.
    pub fn allocate_from(&mut self, class: usize) -> Option<usize> {
        let index = self.partly_used[class].first();
        let index = index.or_else(|| self.add_chunks(class))?;
        Some(self.allocate_chunk(index))
    }

    /// Allocates a block for the allocator itself, which all other functions ignore.
    #[doc(alias = "CacheSmallMemoryForSystem")]
    pub fn allocate_system_block(&mut self) -> Option<usize> {
        self.allocate_from(SYSTEM_CLASS)
    }

    pub fn free_system_block(&mut self, offset: usize) {
        let index = offset / PAGE_SIZE;
        assert_eq!(usize::from(self.pages[index].class), SYSTEM_CLASS);
        self.free_chunk(index, offset % PAGE_SIZE / MAX_SYSTEM_BLOCK_SIZE);
    }

    /// Allocates a block and returns its offset. The alignment is the one of the address.
    ///
    /// Blocks up to a few kilobytes are chunks, and others are whole pages.
    pub fn allocate(&mut self, size: usize, align: usize) -> Option<usize> {
        if let Some(best) = classes(size, align).next() {
            return self.allocate_from(best).or_else(|| {
                // Without room for new spans, larger chunks are better than nothing.
                let mut usable = classes(size, align);
                let index = usable.find_map(|class| self.partly_used[class].first())?;
                Some(self.allocate_chunk(index))
            });
        }
        let count = size.div_ceil(PAGE_SIZE).max(1);
        let index = self.allocate_pages(count, align.div_ceil(PAGE_SIZE))?;
        self.pages[index].kind = Kind::Large;
        Some(index * PAGE_SIZE)
    }

    /// Frees the block at an offset. Returns false if there is none.
    #[must_use]
    pub fn free(&mut self, offset: usize) -> bool {
        match self.place(offset) {
            Some(Place::Large { index }) => {
                let count = self.pages[index].span as usize;
                self.pages[index].kind = Kind::Inside;
                self.add_free(index, count);
            }
            Some(Place::Chunk { index, chunk }) => self.free_chunk(index, chunk),
            None => return false,
        }
        true
    }

    /// Returns the size of the block at an offset, which is at least the one that was asked for.
    #[doc(alias = "GetAllocationSize")]
    pub fn size(&self, offset: usize) -> Option<usize> {
        Some(match self.place(offset)? {
            Place::Large { index } => self.pages[index].span as usize * PAGE_SIZE,
            Place::Chunk { index, .. } => self.class(index).chunk_size,
        })
    }

    /// Changes the size of the block at an offset without moving it, if that is possible.
    ///
    /// A block that does not need whole pages any more counts as impossible, unless `must_stay`.
    #[must_use]
    pub fn resize(&mut self, offset: usize, size: usize, must_stay: bool) -> bool {
        match self.place(offset) {
            Some(Place::Chunk { index, .. }) => {
                let current = usize::from(self.pages[index].class);
                let fits = size <= CLASSES[current].chunk_size;
                fits && (must_stay || classes(size, MIN_ALIGN).next() == Some(current))
            }
            Some(Place::Large { index }) => {
                if !must_stay && classes(size, MIN_ALIGN).next().is_some() {
                    return false;
                }
                self.resize_pages(index, size.div_ceil(PAGE_SIZE).max(1))
            }
            None => false,
        }
    }

    /// Calls `f` with the offset and the size of every block.
    #[doc(alias = "WalkAllocatedPointers")]
    pub fn for_each_block(&self, mut f: impl FnMut(usize, usize)) {
        for index in self.spans() {
            let page = &self.pages[index];
            let start = index * PAGE_SIZE;
            match page.kind {
                Kind::Large => f(start, page.span as usize * PAGE_SIZE),
                Kind::Chunks if usize::from(page.class) != SYSTEM_CLASS => {
                    let Class { chunk_size, .. } = self.class(index);
                    for chunk in (0..self.class(index).chunks()).filter(|chunk| page.has(*chunk)) {
                        f(start + chunk * chunk_size, chunk_size);
                    }
                }
                _ => {}
            }
        }
    }

    #[doc(alias = "GetMemStats")]
    pub fn statistics(&self) -> Statistics {
        let mut statistics = Statistics::default();
        for index in self.spans() {
            let page = &self.pages[index];
            let size = page.span as usize * PAGE_SIZE;
            match page.kind {
                Kind::Free => {
                    statistics.total_free_size += size;
                    statistics.largest_free_size = statistics.largest_free_size.max(size);
                }
                Kind::Chunks if usize::from(page.class) != SYSTEM_CLASS => {
                    let class = self.class(index);
                    let used = usize::from(page.used_chunks);
                    if used < class.chunks() {
                        statistics.total_free_size += size - used * class.chunk_size;
                    }
                }
                _ => {}
            }
        }
        statistics
    }

    /// Returns the first page of every span.
    fn spans(&self) -> impl Iterator<Item = usize> {
        let valid = |index: usize| (index < self.pages.len()).then_some(index);
        core::iter::successors(valid(0), move |index| {
            valid(index + self.pages[*index].span as usize)
        })
    }

    fn class(&self, index: usize) -> Class {
        CLASSES[usize::from(self.pages[index].class)]
    }

    fn place(&self, offset: usize) -> Option<Place> {
        let index = offset / PAGE_SIZE;
        let page = self.pages.get(index)?;
        let index = match page.kind {
            Kind::Large if offset.is_multiple_of(PAGE_SIZE) => return Some(Place::Large { index }),
            Kind::Chunks => index,
            Kind::ChunksInside => page.span as usize,
            _ => return None,
        };
        let Class { chunk_size, .. } = self.class(index);
        let offset = offset - index * PAGE_SIZE;
        let chunk = offset / chunk_size;
        let is_block = usize::from(self.pages[index].class) != SYSTEM_CLASS
            && offset.is_multiple_of(chunk_size)
            && chunk < self.class(index).chunks()
            && self.pages[index].has(chunk);
        is_block.then_some(Place::Chunk { index, chunk })
    }

    /// Makes a new span with chunks and returns its first page.
    #[doc(alias = "SpanToSmallMemorySpan")]
    fn add_chunks(&mut self, class: usize) -> Option<usize> {
        let count = CLASSES[class].pages;
        let index = self.allocate_pages(count, 1)?;
        for page in &mut self.pages[index + 1..index + count] {
            page.kind = Kind::ChunksInside;
            page.span = index as u32;
        }
        let page = &mut self.pages[index];
        page.kind = Kind::Chunks;
        page.class = class as u8;
        page.used_chunks = 0;
        page.chunks = [0; WORDS];
        self.partly_used[class].add(self.pages, index);
        if class != SYSTEM_CLASS {
            self.set_page_classes(index, count, class as u8 + 1);
        }
        Some(index)
    }

    fn set_page_classes(&self, index: usize, count: usize, value: u8) {
        for class in &self.page_classes[index..index + count] {
            class.store(value, Relaxed);
        }
    }

    /// Takes the first free chunk of a span that has one.
    fn allocate_chunk(&mut self, index: usize) -> usize {
        let Class { chunk_size, .. } = self.class(index);
        let chunks = self.class(index).chunks();
        let page = &mut self.pages[index];
        let words = page.chunks.iter().enumerate();
        let chunk = words
            .filter(|(_, used)| **used != u64::MAX)
            .map(|(word, used)| word * 64 + used.trailing_ones() as usize)
            .next();
        let chunk = chunk.filter(|chunk| *chunk < chunks);
        let chunk = chunk.expect("the span is in the list because it has a free chunk");
        page.chunks[chunk / 64] |= 1 << (chunk % 64);
        page.used_chunks += 1;
        if usize::from(page.used_chunks) == chunks {
            let class = usize::from(page.class);
            self.partly_used[class].remove(self.pages, index);
        }
        index * PAGE_SIZE + chunk * chunk_size
    }

    fn free_chunk(&mut self, index: usize, chunk: usize) {
        let Class { pages: count, .. } = self.class(index);
        let chunks = self.class(index).chunks();
        let page = &mut self.pages[index];
        let class = usize::from(page.class);
        let was_full = usize::from(page.used_chunks) == chunks;
        page.chunks[chunk / 64] &= !(1 << (chunk % 64));
        page.used_chunks -= 1;
        let is_unused = page.used_chunks == 0;
        if was_full && !is_unused {
            self.partly_used[class].add(self.pages, index);
        }
        if is_unused {
            if !was_full {
                self.partly_used[class].remove(self.pages, index);
            }
            for page in &mut self.pages[index..index + count] {
                page.kind = Kind::Inside;
            }
            self.set_page_classes(index, count, 0);
            self.add_free(index, count);
        }
    }

    /// Takes pages from the smallest free span that is large enough. The kind of the first page is
    /// up to the caller. The alignment is in pages.
    #[doc(alias = "AllocatePages")]
    #[doc(alias = "AllocatePagesWithBigAlign")]
    fn allocate_pages(&mut self, count: usize, align: usize) -> Option<usize> {
        let fit = |index: usize| {
            let available = self.pages[index].span as usize;
            let number = self.first_number + index;
            let skipped = number.checked_next_multiple_of(align)? - number;
            let fits = skipped.checked_add(count)? <= available;
            fits.then_some((available, index, skipped))
        };
        let (available, index, skipped) = (free_list(count)..FREE_LISTS)
            .filter(|list| self.has_free[list / 64] >> (list % 64) & 1 != 0)
            .find_map(|list| self.free[list].iter(self.pages).filter_map(fit).min())?;
        self.remove_free(index);
        let start = index + skipped;
        self.pages[start].span = count as u32;
        if skipped > 0 {
            self.add_free(index, skipped);
        }
        if available > skipped + count {
            self.add_free(start + count, available - skipped - count);
        }
        Some(start)
    }

    fn resize_pages(&mut self, index: usize, count: usize) -> bool {
        let old_count = self.pages[index].span as usize;
        if count > old_count {
            let end = index + old_count;
            let room = match self.pages.get(end) {
                Some(Page {
                    kind: Kind::Free,
                    span,
                    ..
                }) => old_count + *span as usize,
                _ => old_count,
            };
            if count > room {
                return false;
            }
            self.remove_free(end);
            self.pages[index].span = count as u32;
            if room > count {
                self.add_free(index + count, room - count);
            }
        } else if count < old_count {
            self.pages[index].span = count as u32;
            self.add_free(index + count, old_count - count);
        }
        true
    }

    /// Adds pages that nobody uses, and merges them with the free spans around them.
    #[doc(alias = "FreePages")]
    fn add_free(&mut self, mut start: usize, mut count: usize) {
        let before = start.checked_sub(1).and_then(|last| {
            let page = &self.pages[last];
            match page.kind {
                Kind::Free => Some(last),
                Kind::FreeEnd => Some(page.span as usize),
                _ => None,
            }
        });
        if let Some(before) = before {
            count += self.remove_free(before);
            start = before;
        }
        let after = start + count;
        if self
            .pages
            .get(after)
            .is_some_and(|page| page.kind == Kind::Free)
        {
            count += self.remove_free(after);
        }
        if count > 1 {
            let last = &mut self.pages[start + count - 1];
            last.kind = Kind::FreeEnd;
            last.span = start as u32;
        }
        self.pages[start].kind = Kind::Free;
        self.pages[start].span = count as u32;
        let list = free_list(count);
        self.free[list].add(self.pages, start);
        self.has_free[list / 64] |= 1 << (list % 64);
    }

    /// Removes a free span and returns its number of pages.
    fn remove_free(&mut self, index: usize) -> usize {
        let count = self.pages[index].span as usize;
        let list = free_list(count);
        self.free[list].remove(self.pages, index);
        if self.free[list].first == NONE {
            self.has_free[list / 64] &= !(1 << (list % 64));
        }
        self.pages[index].kind = Kind::Inside;
        self.pages[index + count - 1].kind = Kind::Inside;
        count
    }
}

impl Page {
    fn has(&self, chunk: usize) -> bool {
        self.chunks[chunk / 64] >> (chunk % 64) & 1 != 0
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;
    use std::collections::BTreeMap;
    use std::vec;
    use std::vec::Vec;

    impl PageTable<'_> {
        /// Goes through all pages and compares them with the lists.
        fn check(&self) {
            let mut free = Vec::new();
            let mut partly_used = Vec::new();
            let mut expected = 0;
            for index in self.spans() {
                assert_eq!(index, expected);
                let page = &self.pages[index];
                let count = page.span as usize;
                assert!(count > 0);
                expected += count;
                let inside = &self.pages[index + 1..index + count];
                match page.kind {
                    Kind::Free => {
                        if let Some((last, inside)) = inside.split_last() {
                            assert_eq!((last.kind, last.span as usize), (Kind::FreeEnd, index));
                            assert!(inside.iter().all(|page| page.kind == Kind::Inside));
                        }
                        let after = self.pages.get(index + count);
                        assert!(
                            after.is_none_or(|page| page.kind != Kind::Free),
                            "not merged"
                        );
                        free.push((free_list(count), index));
                    }
                    Kind::Large => assert!(inside.iter().all(|page| page.kind == Kind::Inside)),
                    Kind::Chunks => {
                        assert!(
                            inside.iter().all(|page| page.kind == Kind::ChunksInside
                                && page.span as usize == index)
                        );
                        let used: u32 = page.chunks.iter().map(|word| word.count_ones()).sum();
                        assert_eq!(used, u32::from(page.used_chunks));
                        assert!(used > 0);
                        if (used as usize) < self.class(index).chunks() {
                            partly_used.push((usize::from(page.class), index));
                        }
                    }
                    kind => panic!("{kind:?} is not the start of a span"),
                }
                let class = match page.kind {
                    Kind::Chunks if usize::from(page.class) != SYSTEM_CLASS => page.class + 1,
                    _ => 0,
                };
                let mut classes = self.page_classes[index..index + count].iter();
                assert!(classes.all(|value| value.load(Relaxed) == class));
            }
            assert_eq!(expected, self.pages.len());

            let listed = |lists: &[List]| {
                let lists = lists.iter().enumerate();
                let all = lists.flat_map(|(list, spans)| {
                    spans.iter(self.pages).map(move |index| (list, index))
                });
                let mut all: Vec<_> = all.collect();
                all.sort_unstable();
                all
            };
            free.sort_unstable();
            partly_used.sort_unstable();
            assert_eq!(listed(&self.free), free);
            assert_eq!(listed(&self.partly_used), partly_used);
            for list in 0..FREE_LISTS {
                let has_free = self.has_free[list / 64] >> (list % 64) & 1 != 0;
                assert_eq!(has_free, self.free[list].first != NONE);
            }
        }

        fn blocks(&self) -> BTreeMap<usize, usize> {
            let mut blocks = BTreeMap::new();
            self.for_each_block(|offset, size| {
                assert_eq!(blocks.insert(offset, size), None);
            });
            blocks
        }
    }

    fn page_classes(count: usize) -> Vec<AtomicU8> {
        (0..count).map(|_| AtomicU8::new(0)).collect()
    }

    #[test]
    fn classes_match_their_sizes() {
        for size in 0..=MAX_CHUNK_SIZE {
            let class = classes(size, MIN_ALIGN).next().unwrap();
            assert!(CLASSES[class].chunk_size >= size);
            assert!(class == 0 || CLASSES[class - 1].chunk_size < size);
        }
        assert_eq!(classes(MAX_CHUNK_SIZE + 1, MIN_ALIGN).next(), None);
        assert_eq!(classes(0x10, PAGE_SIZE).next(), None);
        let aligned = classes(0x210, 0x200).next().unwrap();
        assert_eq!(CLASSES[aligned].chunk_size, 0x400);
    }

    /// Random operations against a model of the blocks.
    fn stress(page_count: usize, first_number: usize, seed: u32, sizes: fn(u64) -> usize) {
        let mut pages = vec![Page::EMPTY; page_count];
        let page_classes = page_classes(page_count);
        let base = first_number * PAGE_SIZE;
        let mut table = PageTable::new(&mut pages, &page_classes, base);
        let mut generator = TinyMt::from_seed(seed);
        let mut model: BTreeMap<usize, usize> = BTreeMap::new();
        let is_free = |model: &BTreeMap<usize, usize>, offset: usize, size: usize| {
            let before = model.range(..offset + size).next_back();
            before.is_none_or(|(other, size)| other + size <= offset)
        };
        let mut failures = 0;
        for round in 0..20_000 {
            let choice = generator.next_u64();
            let size = sizes(generator.next_u64());
            let known = (!model.is_empty()).then(|| {
                let index = generator.next_u64() as usize % model.len();
                model
                    .iter()
                    .nth(index)
                    .map(|(offset, size)| (*offset, *size))
                    .unwrap()
            });
            match (choice % 8, known) {
                (0..4, _) | (_, None) => {
                    let align = MIN_ALIGN << (generator.next_u64() % 12);
                    let align = if choice & 8 == 0 { MIN_ALIGN } else { align };
                    let Some(offset) = table.allocate(size, align) else {
                        failures += 1;
                        continue;
                    };
                    let block_size = table.size(offset).unwrap();
                    assert!(block_size >= size.max(1));
                    assert_eq!((base + offset) % align, 0);
                    assert!(offset + block_size <= page_count * PAGE_SIZE);
                    assert!(is_free(&model, offset, block_size));
                    model.insert(offset, block_size);
                }
                (4..7, Some((offset, block_size))) => {
                    assert_eq!(table.size(offset), Some(block_size));
                    assert_eq!(table.size(offset + 8), None);
                    assert!(table.free(offset));
                    assert!(!table.free(offset), "freed twice");
                    model.remove(&offset);
                }
                (_, Some((offset, block_size))) => {
                    let must_stay = choice & 8 == 0;
                    let is_resized = table.resize(offset, size, must_stay);
                    let new_size = table.size(offset).unwrap();
                    if is_resized {
                        assert!(new_size >= size);
                        model.remove(&offset);
                        assert!(is_free(&model, offset, new_size));
                        model.insert(offset, new_size);
                    } else {
                        assert_eq!(new_size, block_size);
                        assert!(!must_stay || size > block_size);
                    }
                }
            }
            if round % 64 == 0 {
                table.check();
                assert_eq!(table.blocks(), model);
            }
        }
        assert!(failures > 0, "the test never ran out of memory");
        for offset in model.into_keys() {
            assert!(table.free(offset));
        }
        table.check();
        let all = page_count * PAGE_SIZE;
        let everything_free = Statistics {
            total_free_size: all,
            largest_free_size: all,
        };
        assert_eq!(table.statistics(), everything_free);
    }

    #[test]
    fn blocks_never_overlap() {
        stress(3, 1, 1, |random| random as usize % 0x400);
        stress(64, 0x1235, 2, |random| random as usize % 0x1000);
        stress(700, 0x7_1003, 3, |random| random as usize % 0x4_0000);
        // Mostly small blocks, with a large one now and then.
        stress(600, 0x100, 4, |random| match random % 16 {
            0 => (random >> 8) as usize % 0x10_0000,
            _ => (random >> 8) as usize % 0x900,
        });
    }

    #[test]
    fn takes_the_smallest_gap() {
        let mut pages = [Page::EMPTY; 20];
        let page_classes = page_classes(20);
        let mut table = PageTable::new(&mut pages, &page_classes, PAGE_SIZE);
        let offsets =
            [4, 1, 2, 1, 2, 1].map(|count| table.allocate(count * PAGE_SIZE, 16).unwrap());
        for index in [0, 2, 4] {
            assert!(table.free(offsets[index]));
        }
        // Two gaps are equally good, so it is the first one.
        assert_eq!(table.allocate(2 * PAGE_SIZE, 16), Some(offsets[2]));
        assert_eq!(table.allocate(PAGE_SIZE, 16), Some(offsets[4]));
        // Alignment can make a gap too small.
        assert_eq!(
            table.allocate(4 * PAGE_SIZE, 8 * PAGE_SIZE),
            Some(15 * PAGE_SIZE)
        );
        assert_eq!(table.allocate(3 * PAGE_SIZE, 16), Some(0));
        table.check();
        assert_eq!(table.statistics().largest_free_size, 4 * PAGE_SIZE);
        assert_eq!(table.allocate(usize::MAX, 16), None);
        assert_eq!(table.allocate(PAGE_SIZE, 1 << 63), None);
    }

    #[test]
    fn uses_larger_chunks_if_nothing_else_is_left() {
        let mut pages = [Page::EMPTY; 1];
        let page_classes = page_classes(1);
        let mut table = PageTable::new(&mut pages, &page_classes, 0);
        assert_eq!(table.allocate(0x100, 16), Some(0));
        assert_eq!(table.allocate(0x20, 0x20), Some(0x100));
        assert_eq!(table.size(0x100), Some(0x100));
        assert_eq!(table.allocate(0x101, 16), None);
        assert_eq!(table.statistics().total_free_size, 0xE00);
        assert_eq!(table.statistics().largest_free_size, 0);
    }

    #[test]
    fn system_blocks_are_invisible() {
        let mut pages = [Page::EMPTY; 3];
        let page_classes = page_classes(3);
        let mut table = PageTable::new(&mut pages, &page_classes, PAGE_SIZE);
        let system: Vec<_> = std::iter::from_fn(|| table.allocate_system_block())
            .take(5)
            .collect();
        let block = table.allocate(MAX_SYSTEM_BLOCK_SIZE, 16).unwrap();
        table.check();
        assert_eq!(
            table.blocks().into_iter().collect::<Vec<_>>(),
            [(block, 0x400)]
        );
        assert_eq!(table.statistics().total_free_size, 3 * 0x400);
        for offset in system {
            assert_eq!(table.size(offset), None);
            assert!(!table.free(offset));
            table.free_system_block(offset);
            table.check();
        }
        assert!(table.free(block));
        assert_eq!(table.statistics().largest_free_size, 3 * PAGE_SIZE);
    }

    #[test]
    fn an_empty_table_has_nothing() {
        let mut table = PageTable::empty();
        assert_eq!(table.allocate(1, 16), None);
        assert!(!table.free(0));
        assert_eq!(table.statistics(), Statistics::default());
    }
}
