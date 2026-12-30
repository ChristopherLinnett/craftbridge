//! The allocator of the library an iOS app links: a large block goes back to the system once it is freed.
//!
//! The system ends an app for the freed memory its allocator keeps as for the memory it uses, and an iPhone's keeps the
//! last 16 large blocks it was given back, whatever their sizes, and gives them up for no call. Work whose buffers differ
//! in size, as a blur's do whose radius is animated, then holds 16 of the largest beside what it uses, which at 4K is most
//! of what an app may have.
//!
//! So a block of [`LARGE_BLOCK`] or more is a mapping of its own, and every other is the system allocator's. Which of the
//! two a block is follows from its layout alone, which whoever frees it has to give, so nothing is noted of it.
//!
//! The system clears every page of a new mapping as it is first touched, which is what a mapping that waits buys: where
//! none were reused a warm preview took a tenth longer and a plain 4K export about a hundredth, its frames being far longer.
//! So a freed mapping waits for the next block of its size where there was one of that size before ([`Kept`]), and goes
//! back once one of a new size is freed: the buffers of pictures that are alike are reused, and those of pictures that
//! differ are not kept. The sizes go in steps ([`mapped_size`]), so that a buffer which grows a little with every picture
//! is of a new size at some of them only, and the others reuse it and all that is beside it. Where the system leaves the
//! app little more ([`LEAST_LEFT`]) none waits: what does goes back as the next is freed or mapped.
//!
//! The mappings carry a tag of their own ([`TAG`]), by which `vmmap`, `footprint` and Instruments show them in a row of
//! their own. `leaks` looks at the system allocator's blocks alone: one of these that is lost is in no report of it.

use mach2::kern_return::KERN_SUCCESS;
use mach2::traps::mach_task_self;
use mach2::vm_statistics::{VM_FLAGS_ANYWHERE, VM_FLAGS_FIXED, VM_MEMORY_APPLICATION_SPECIFIC_1};
use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr::{null_mut, with_exposed_provenance_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The size from which a block is a mapping. The smallest buffer of the size of a picture that a frame of 1080p takes is
/// 7.9 MiB, its pixels at 8 bits a channel; below it the blocks are small enough for the system's allocator, which gives
/// what it keeps of them back to the phone's figure by itself: the last of 256 MiB of blocks of 64 KiB showed there within
/// a few seconds of the freeing.
const LARGE_BLOCK: usize = 4 << 20;

/// The most bytes of freed mappings that wait: what one plain frame of 4K takes, 308 MiB, and not much more.
const MOST_KEPT: usize = 320 << 20;

/// What the app has to have left for a freed mapping to wait. An export and another engine's preview that began after it
/// take most of what an iPhone gives an app at 4K, and at their peak up to 300 MiB of it only waited. The system counts a
/// mapping as its pages are written, so two buffers of a picture of 4K, 127 MiB each, may be taken at the line before it
/// shows, and 500 MiB are left then.
const LEAST_LEFT: u64 = 768 << 20;

/// How many sizes are known at a time, a size as often as there were blocks of it free at once. An export of 1080p on every
/// thread of a phone frees more than 16 of its buffers, which are 8 MiB each, before it takes them again.
const PLACES: usize = 32;

/// The page of every Apple processor this is built for, which the system maps by and aligns a mapping to.
const PAGE: usize = 16 << 10;

/// The tag of every mapping, the first of those the system leaves to apps, as a memory tool names it.
const TAG: u32 = VM_MEMORY_APPLICATION_SPECIFIC_1;

/// The freed mappings of the process that wait for a block of their size.
static KEPT: Kept = Kept::new(super::memory::left_to_the_app);

/// The system's allocator, but for large blocks, which go back to the system once they are freed: what the library an iOS
/// app links allocates by. A process has one allocator, so no crate below that library chooses it, and a Rust app that
/// takes those crates may choose this one itself, with `#[global_allocator]`.
#[derive(Clone, Copy, Debug)]
pub struct ReturningAllocator;

/// Whether a block of this layout is a mapping. One aligned to more than a page is none, since no mapping promises it that.
fn is_mapped(layout: Layout) -> bool {
    layout.size() >= LARGE_BLOCK && layout.align() <= PAGE
}

/// How large the mapping of a block of `size` bytes is: an eighth more at the most, since the sizes go in eight steps from
/// one power of two to the next. The phone counts a page once it is written, so what a block does not use of a new mapping
/// costs nothing. The steps of a [`LARGE_BLOCK`] and more are whole pages.
fn mapped_size(size: usize) -> usize {
    let step = (1 << size.ilog2()) / 8;
    size.next_multiple_of(step)
}

/// `size` bytes of whole pages, all zero, at `at` if nothing is mapped there, or wherever there is room. `None` where the
/// system has none.
fn map(at: Option<usize>, size: usize) -> Option<usize> {
    let (mut address, place) = at.map_or((0, VM_FLAGS_ANYWHERE), |at| (at, VM_FLAGS_FIXED));
    // The call takes a mapping's tag in the top byte of its flags.
    let flags = place | (TAG << 24).cast_signed();
    // SAFETY: the call maps memory where this process has none, and writes the address it mapped at into `address`.
    let answer = unsafe { libc::vm_allocate(mach_task_self(), &raw mut address, size, flags) };
    (answer == KERN_SUCCESS).then_some(address)
}

/// Gives the `size` bytes of whole pages at `at` back to the system.
///
/// # Safety
///
/// They came from [`map`], and nothing uses them any more.
unsafe fn unmap(at: usize, size: usize) {
    if size > 0 {
        // SAFETY: the caller's word. The system refuses no range that is mapped, so its answer says nothing.
        unsafe { libc::vm_deallocate(mach_task_self(), at, size) };
    }
}

/// The size of the mapping a place holds, in bytes, or 0 where the place holds no mapping: a place that holds a
/// mapping carries its address above a page, so the bytes below one are free for its size in pages.
fn held_size(held: usize) -> usize {
    if held > PAGE { held % PAGE * PAGE } else { 0 }
}

/// Freed mappings that wait for a block of their size, and the sizes that came last.
struct Kept {
    /// A size in pages, or 0. A mapping of that size which waits is there with it, as its address, whose bits below a page
    /// are free.
    places: [AtomicUsize; PLACES],
    /// The bytes of the mappings in the places, and of any on its way into one.
    bytes: AtomicUsize,
    /// The place the next new size goes to. They go around in turn, so it is the one that has stood longest.
    next: AtomicUsize,
    /// The bytes the app may still take.
    left: fn() -> u64,
}

impl Kept {
    const fn new(left: fn() -> u64) -> Self {
        Self { places: [const { AtomicUsize::new(0) }; PLACES], bytes: AtomicUsize::new(0), next: AtomicUsize::new(0), left }
    }

    /// The first place that `held` finds right goes from what it holds to what is answered.
    fn change(&self, order: Ordering, held: impl Fn(usize) -> Option<usize>) -> Option<usize> {
        self.places.iter().find_map(|place| place.try_update(order, Ordering::Relaxed, &held).ok())
    }

    /// A mapping of `size` bytes, for its next owner. Its size stays.
    fn take(&self, size: usize) -> Option<usize> {
        // What the owner before this one wrote was written before the mapping came here.
        let taken = self.change(Ordering::Acquire, |held| (held_size(held) == size).then_some(size / PAGE))?;
        self.bytes.fetch_sub(size, Ordering::Relaxed);
        Some(taken - size / PAGE)
    }

    /// Has the freed mapping of `size` bytes at `at` wait where a mapping of its size did, if there is room for it. Else it
    /// goes back, and with it all that waits, where its size is a new one, as the work has changed or its sizes do, and where
    /// the app runs short.
    ///
    /// # Safety
    ///
    /// As for [`unmap`].
    unsafe fn keep(&self, at: usize, size: usize) {
        let pages = size / PAGE;
        let short = self.runs_short();
        let fits = self.bytes.fetch_add(size, Ordering::Relaxed) + size <= MOST_KEPT && !short;
        if fits && self.change(Ordering::Release, |held| (held == pages).then_some(at + pages)).is_some() {
            return;
        }
        self.bytes.fetch_sub(size, Ordering::Relaxed);
        // SAFETY: the caller's word.
        unsafe { unmap(at, size) };
        let known = self.places.iter().filter(|place| place.load(Ordering::Relaxed) % PAGE == pages).count();
        if known == 0 || short {
            self.give_back();
        }
        // A size that has every place gains none by one more, and one that waits would go for it. A size of 256 MiB or more
        // has no room beside an address, and stays a new one.
        if (known == 0 || fits && known < PLACES)
            && pages < PAGE
            && let Some(place) = self.places.get(self.next.fetch_add(1, Ordering::Relaxed) % PLACES)
        {
            self.drop_held(place.swap(pages, Ordering::AcqRel));
        }
    }

    /// Whether the app may take little more, by the system's figure.
    fn runs_short(&self) -> bool {
        (self.left)() < LEAST_LEFT
    }

    /// [`map`] for a block. What waits is no use to it, and is the first to go where the app runs short: work that takes many
    /// blocks before it frees one would hold them beside it. The system is asked only where one waits.
    fn map(&self, at: Option<usize>, size: usize) -> Option<usize> {
        if self.bytes.load(Ordering::Relaxed) > 0 && self.runs_short() {
            self.give_back();
        }
        map(at, size)
    }

    /// A mapping for a block of `size` bytes, and whether it is all zero, as only a new one is.
    fn mapping(&self, size: usize) -> Option<(usize, bool)> {
        let size = mapped_size(size);
        let kept = self.take(size).map(|at| (at, false));
        let new = || {
            self.map(None, size).or_else(|| {
                // What waits may be the room the system lacks.
                self.give_back();
                map(None, size)
            })
        };
        kept.or_else(|| new().map(|at| (at, true)))
    }

    /// Whether the mapping of `has` bytes at `at` was made one of `wants` where it is: nothing was mapped after it.
    fn grew(&self, at: usize, has: usize, wants: usize) -> bool {
        wants > has && self.map(Some(at + has), wants - has).is_some()
    }

    /// Gives back the mapping that was in what a place held, if one was.
    fn drop_held(&self, held: usize) {
        let size = held_size(held);
        if size > 0 {
            self.bytes.fetch_sub(size, Ordering::Relaxed);
            // SAFETY: what a place held is a freed mapping, and no other thread has taken it.
            unsafe { unmap(held - held % PAGE, size) };
        }
    }

    /// Gives every mapping that waits back. The sizes stay.
    fn give_back(&self) {
        self.places.iter().for_each(|place| self.drop_held(place.fetch_and(PAGE - 1, Ordering::AcqRel)));
    }
}

/// Gives the freed mappings that wait for a block of their size back to the system.
pub(super) fn give_back() {
    KEPT.give_back();
}

/// Whether a mapping of `size` bytes waits for a block of it, without taking anything. What waits of a size
/// only grows when something frees that size, so a test of a size none other frees sees its own blocks; a
/// close or an export may give them back before the test looks, which is why those tests look again.
#[cfg(test)]
pub(crate) fn waiting(size: usize) -> bool {
    KEPT.places.iter().any(|place| held_size(place.load(Ordering::Acquire)) == size)
}

/// A block of `size` bytes taken and given straight back, so that it may wait for the next of its size:
/// what a test frees when it wants a mapping of a size the allocator has seen before.
#[cfg(test)]
pub(crate) fn take_and_free(size: usize) {
    let layout = Layout::from_size_align(size, 1).unwrap();
    // SAFETY: the layout is not empty, and the block goes back at once, unused, with the same layout.
    unsafe {
        let at = ReturningAllocator.alloc(layout);
        assert!(!at.is_null(), "the system refused a block of {size} bytes");
        ReturningAllocator.dealloc(at, layout);
    }
}

/// Has a freed mapping of `size` bytes wait: the first of a size makes it known and goes back, and the second waits for the
/// next of it. Another test may have all that waits given back in between, though never each time.
#[cfg(test)]
pub(crate) fn leave_waiting(size: usize) {
    let waits = (0..200).any(|_| {
        take_and_free(size);
        waiting(size)
    });
    assert!(waits, "no block of {size} bytes waits for the next of its size");
}

/// Fails unless `what` has a freed mapping of `size` bytes that waits go back. The tests beside this one free blocks of
/// new sizes, which sends all back as well, so it is done as often as makes one of them alone.
#[cfg(test)]
pub(crate) fn gives_back_what_waits(size: usize, mut what: impl FnMut()) {
    for time in 0..100 {
        leave_waiting(size);
        what();
        assert!(!waiting(size), "it still waits, the {time}th time");
    }
}

// SAFETY: a block is the system allocator's, which keeps this contract, or a mapping of at least its size, aligned to a page,
// that nothing else has until it is freed. Nothing here unwinds.
unsafe impl GlobalAlloc for ReturningAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_mapped(layout) {
            return KEPT.mapping(layout.size()).map_or(null_mut(), |(at, _)| with_exposed_provenance_mut(at));
        }
        // SAFETY: the caller's word, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if is_mapped(layout) {
            return KEPT.mapping(layout.size()).map_or(null_mut(), |(at, zero)| {
                let block: *mut u8 = with_exposed_provenance_mut(at);
                if !zero {
                    // SAFETY: the mapping holds as many bytes, and is this block's alone.
                    unsafe { block.write_bytes(0, layout.size()) };
                }
                block
            });
        }
        // SAFETY: the caller's word, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if is_mapped(layout) {
            // SAFETY: a block of this layout is a mapping of this size, and the caller is done with it.
            return unsafe { KEPT.keep(block.expose_provenance(), mapped_size(layout.size())) };
        }
        // SAFETY: the caller's word, passed on: a block of this layout is the system allocator's.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's size makes a layout with this alignment.
        let wanted = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (is_mapped(layout), is_mapped(wanted)) {
            // SAFETY: the caller's word, passed on: a block of either layout is the system allocator's.
            (false, false) => return unsafe { System.realloc(block, layout, size) },
            (true, true) => {
                let (at, has, wants) = (block.expose_provenance(), mapped_size(layout.size()), mapped_size(size));
                // The system has the pages of a mapping back once all of it is gone. So a block that gives up more than half
                // of its own moves, and one that gives up less stays, with no byte copied.
                if (has.div_ceil(2)..=has).contains(&wants) {
                    // SAFETY: the pages of the block past those it still wants, which its owner gives up.
                    unsafe { unmap(at + wants, has - wants) };
                    return block;
                }
                // Where nothing is mapped after it the block grows with no byte copied.
                if KEPT.grew(at, has, wants) {
                    return block;
                }
            }
            _ => {}
        }
        // SAFETY: the new block is another than the old one, and each holds the bytes copied. Where there is no new one the
        // old one stays its owner's.
        unsafe {
            let new = self.alloc(wanted);
            if !new.is_null() {
                new.copy_from_nonoverlapping(block, layout.size().min(size));
                self.dealloc(block, layout);
            }
            new
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::memory::app_memory;
    use super::*;
    use mach2::vm::mach_vm_region_recurse;
    use mach2::vm_region::vm_region_submap_info_64;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    /// A block with a mark on each of its pages, which no other block has there.
    struct Block {
        at: *mut u8,
        layout: Layout,
        mark: usize,
    }

    // SAFETY: a block of memory, which any thread may use and free.
    unsafe impl Send for Block {}

    impl Block {
        fn new(size: usize, align: usize, zeroed: bool, mark: usize) -> Self {
            let layout = Layout::from_size_align(size, align).unwrap();
            // SAFETY: no layout of these tests is empty.
            let at = unsafe { if zeroed { ReturningAllocator.alloc_zeroed(layout) } else { ReturningAllocator.alloc(layout) } };
            assert!(!at.is_null() && at.addr().is_multiple_of(align), "{layout:?} at {at:?}");
            let block = Self { at, layout, mark };
            // SAFETY: each place is one of the block's.
            assert!(!zeroed || block.places(size).all(|(place, _)| unsafe { place.read() } == 0), "{layout:?} was to be zero");
            block.write();
            block
        }

        /// The first byte of every 4 KiB of the first `size`, and the last, each with what is written there.
        fn places(&self, size: usize) -> impl Iterator<Item = (*mut u8, u8)> {
            (0..size).step_by(4 << 10).chain([size - 1]).map(|n| (self.at.wrapping_add(n), (self.mark + n / 7) as u8))
        }

        fn write(&self) {
            // SAFETY: each place is one of the block's.
            self.places(self.layout.size()).for_each(|(place, mark)| unsafe { place.write(mark) });
        }

        fn is_whole(&self) -> bool {
            // SAFETY: each place is one of the block's.
            self.places(self.layout.size()).all(|(place, mark)| unsafe { place.read() } == mark)
        }

        /// The block at another size, with what both sizes hold still there.
        fn resized(mut self, size: usize) -> Self {
            assert!(self.is_whole(), "{:?}", self.layout);
            let both = self.layout.size().min(size);
            // SAFETY: the block is of this layout, and no size of these tests is 0.
            self.at = unsafe { ReturningAllocator.realloc(self.at, self.layout, size) };
            assert!(!self.at.is_null() && self.at.addr().is_multiple_of(self.layout.align()), "{:?} to {size} at {:?}", self.layout, self.at);
            self.layout = Layout::from_size_align(size, self.layout.align()).unwrap();
            // SAFETY: each place is one of the block's. The last is left out: a block made smaller has no mark there yet.
            assert!(self.places(both).take(both.div_ceil(4 << 10)).all(|(place, mark)| unsafe { place.read() } == mark), "{both} bytes, {:?}", self.layout);
            self.write();
            self
        }

        fn free(self) {
            assert!(self.is_whole(), "{:?}", self.layout);
            // SAFETY: the block is of this layout, and is gone after this.
            unsafe { ReturningAllocator.dealloc(self.at, self.layout) };
        }
    }

    #[test]
    fn a_layout_says_whether_its_block_is_a_mapping() {
        let mapped = |size, align| is_mapped(Layout::from_size_align(size, align).unwrap());
        assert!(mapped(LARGE_BLOCK, 1) && mapped(LARGE_BLOCK, PAGE) && mapped(isize::MAX as usize, 1));
        assert!(!mapped(0, 1) && !mapped(LARGE_BLOCK - 1, 1), "smaller than a large block");
        assert!(!mapped(2 * LARGE_BLOCK, 2 * PAGE), "a mapping is aligned to a page and no more");
        // SAFETY: the call takes a number and answers one.
        assert_eq!(usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }), Ok(PAGE));
    }

    #[test]
    fn a_mapping_holds_its_block_and_an_eighth_more_at_the_most() {
        let eighth = LARGE_BLOCK / 8;
        assert_eq!([LARGE_BLOCK, LARGE_BLOCK + 1, LARGE_BLOCK + eighth, 2 * LARGE_BLOCK + 1].map(mapped_size), [8, 9, 9, 18].map(|eighths| eighths * eighth));
        for size in (LARGE_BLOCK..16 * LARGE_BLOCK).step_by(12_345) {
            let mapped = mapped_size(size);
            assert!(mapped.is_multiple_of(PAGE) && (size..=size + size / 8).contains(&mapped), "{size} in {mapped}");
            assert_eq!(mapped_size(mapped), mapped, "a block of a whole mapping has that one");
        }
        assert_eq!(mapped_size(isize::MAX as usize), 1 << 63, "the largest there can be");
    }

    #[test]
    fn a_mapping_has_a_row_of_its_own_in_the_memory_tools() {
        let block = Block::new(LARGE_BLOCK, 1, false, 5);
        let mut at = block.at.expose_provenance() as u64;
        let (mut size, mut depth, mut info) = (0, 0, vm_region_submap_info_64::default());
        let mut count = vm_region_submap_info_64::count();
        // SAFETY: the call reads what is mapped at the block, and writes no more words than `count` says there are.
        let answer = unsafe { mach_vm_region_recurse(mach_task_self(), &raw mut at, &raw mut size, &raw mut depth, (&raw mut info).cast(), &raw mut count) };
        assert_eq!((answer, info.user_tag), (KERN_SUCCESS, TAG));
        block.free();
    }

    /// Eight threads take, resize and free blocks of one shared lot, so that many a block is freed or resized by another
    /// thread than took it. Every one is aligned, zero where it was to be, and holds what was written to it until the end.
    #[test]
    fn a_block_is_its_owners_alone_whatever_other_threads_take_resize_and_free() {
        const SIZES: [usize; 9] = [1, 100, 64 << 10, LARGE_BLOCK - 1, LARGE_BLOCK, LARGE_BLOCK + 1, LARGE_BLOCK + PAGE, 2 * LARGE_BLOCK, 3 * LARGE_BLOCK - 7];
        let lot = Mutex::new(Vec::new());
        std::thread::scope(|together| {
            for thread in 1..=8_usize {
                let lot = &lot;
                together.spawn(move || {
                    let mut random = thread;
                    let mut below = |most: usize| {
                        random = random.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
                        (random >> 33) % most
                    };
                    for step in 0..300 {
                        let size = SIZES[below(SIZES.len())];
                        let block = Block::new(size, [1, 64, PAGE, 4 * PAGE][below(4)], below(2) == 0, thread * 31 + step);
                        let mut held = lot.lock().unwrap();
                        held.push(block);
                        let (full, any) = (held.len() > 16, below(held.len()));
                        let any = held.swap_remove(any);
                        drop(held);
                        let any = any.resized(SIZES[below(SIZES.len())]);
                        if full {
                            any.free();
                        } else {
                            lot.lock().unwrap().push(any);
                        }
                    }
                });
            }
        });
        lot.into_inner().unwrap().into_iter().for_each(Block::free);
    }

    #[test]
    fn a_freed_mapping_that_waits_goes_back_when_the_app_asks_for_its_freed_memory() {
        // A size no other test has. Another test's blocks may push it out first, though never each time.
        const SIZE: usize = 5 << 20;
        for _ in 0..100 {
            // The first makes the size known, so the second waits.
            (0..2).for_each(|_| Block::new(SIZE, 1, false, 4).free());
            super::super::memory::give_back_freed_memory();
            assert_eq!(KEPT.take(SIZE), None);
        }
    }

    #[test]
    fn a_mapping_grows_where_it_is_unless_something_is_mapped_after_it() {
        // Another test's mapping may take the room after it first, though never each time.
        let grew_in_place = (0..100).any(|_| {
            // Made smaller by half it stays, and leaves room after it.
            let block = Block::new(8 * LARGE_BLOCK, 1, false, 1).resized(4 * LARGE_BLOCK);
            let at = block.at;
            let block = block.resized(6 * LARGE_BLOCK);
            let same = block.at == at;
            block.free();
            same
        });
        assert!(grew_in_place, "a block that had room after it moved");

        let block = Block::new(LARGE_BLOCK, 1, false, 2);
        let (at, after) = (block.at, block.at.expose_provenance() + LARGE_BLOCK);
        let taken = map(Some(after), PAGE);
        let block = block.resized(2 * LARGE_BLOCK);
        assert_ne!(block.at, at, "a block grew over what was mapped after it");
        block.free();
        if let Some(taken) = taken {
            // SAFETY: the page this test mapped.
            unsafe { unmap(taken, PAGE) };
        }
    }

    /// The system keeps every page of a mapping until all of it is gone, though it counts those of a part that went as the
    /// app's no more: only a block that moved has given them back.
    #[test]
    fn a_block_that_gives_up_more_than_half_of_its_mapping_moves_and_one_that_gives_up_less_stays() {
        for (size, moves) in [(8, false), (5, false), (4, false), (3, true), (1, true)] {
            let block = Block::new(8 * LARGE_BLOCK, 1, false, 6);
            let at = block.at;
            let block = block.resized(size * LARGE_BLOCK);
            assert_eq!(block.at != at, moves, "{size} eighths of it");
            block.free();
        }
    }

    #[test]
    fn what_the_system_cannot_map_is_refused_and_a_block_that_was_to_grow_to_it_stays() {
        let too_much = Layout::from_size_align(isize::MAX as usize, 1).unwrap();
        // SAFETY: the layout is not empty.
        assert!(unsafe { ReturningAllocator.alloc(too_much).is_null() && ReturningAllocator.alloc_zeroed(too_much).is_null() });
        assert_eq!(map(None, mapped_size(too_much.size())), None);
        for size in [100, LARGE_BLOCK] {
            let block = Block::new(size, 1, false, 3);
            // SAFETY: the block is of this layout.
            assert!(unsafe { ReturningAllocator.realloc(block.at, block.layout, too_much.size()) }.is_null());
            block.free();
        }
    }

    #[test]
    fn a_block_the_system_has_no_room_for_gets_the_room_of_what_waits() {
        craftbridge_process::rerun("platform::allocator::tests::child_with_no_room_left", &[], "a block was refused while the memory it needs waited").unwrap();
    }

    #[test]
    #[ignore = "run by a_block_the_system_has_no_room_for_gets_the_room_of_what_waits, as it leaves its process no room for a large block"]
    fn child_with_no_room_left() {
        const WAITS: usize = 192 << 20;
        const WANTED: usize = 160 << 20;
        leave_waiting(WAITS);
        // Nothing is written to these, so they take addresses and no memory.
        for size in (28..47).rev().map(|power| 1 << power).chain([WANTED]) {
            while map(None, size).is_some() {}
        }
        assert!(waiting(WAITS) && map(None, WANTED).is_none(), "the room is not what waits");
        take_and_free(WANTED);
        assert!(!waiting(WAITS));
    }

    #[test]
    fn a_freed_mapping_waits_where_one_of_its_size_came_before_until_one_of_a_new_size_does() {
        let kept = Kept::new(|| u64::MAX);
        let keep = |pages: usize| {
            let at = map(None, pages * PAGE).unwrap();
            // SAFETY: the mapping is new and nothing uses it.
            unsafe { kept.keep(at, pages * PAGE) };
            at
        };
        let waiting = || kept.bytes.load(Ordering::Relaxed) / PAGE;
        // SAFETY: the mapping has just been taken, and nothing uses it.
        let take = |pages: usize| kept.take(pages * PAGE).inspect(|&at| unsafe { unmap(at, pages * PAGE) });

        keep(1);
        keep(2);
        assert_eq!((take(1), take(2), waiting()), (None, None, 0), "the first of its size goes back");
        let (one, two) = (keep(1), keep(2));
        assert_eq!((take(3), take(2), take(2), waiting()), (None, Some(two), None, 1), "only a mapping of its size, and once");
        let two = keep(2);
        assert_eq!((waiting(), take(1), take(2)), (3, Some(one), Some(two)), "a size that was taken is still known");
        for _ in 0..3 {
            keep(1);
        }
        assert_eq!(waiting(), 2, "as many wait as were free at once before");

        // The largest that waits, and one that takes the rest of the room.
        let (large, rest) = (PAGE - 1, MOST_KEPT / PAGE - (PAGE - 1));
        for pages in [large, rest, large, rest] {
            keep(pages);
        }
        assert_eq!(waiting(), MOST_KEPT / PAGE);
        for _ in 0..PLACES {
            keep(1);
        }
        assert_eq!((take(1), waiting()), (None, MOST_KEPT / PAGE), "there is no room for a page more, and none is made");
        for pages in [PAGE, PAGE] {
            keep(pages);
            assert_eq!((take(PAGE), waiting()), (None, 0), "all goes back for a new size, as one that no place holds stays");
        }

        let again = keep(rest);
        assert_eq!(take(rest), Some(again), "its size is known after the mappings went back");
        for more in 0..PLACES {
            keep(10 + more);
        }
        keep(rest);
        assert_eq!((take(rest), waiting()), (None, 0), "as many newer sizes push it out");

        for pages in [1, 2, 2] {
            keep(pages);
        }
        assert_eq!(waiting(), 2);
        for _ in 0..3 * PLACES {
            keep(1);
        }
        assert_eq!(waiting(), PLACES, "a size gets every place where no other is wanted, and what waited there goes back");
        keep(1);
        assert_eq!(waiting(), PLACES, "one more pushes none of its own size out");
        kept.give_back();
        assert_eq!((take(1), waiting()), (None, 0));
    }

    #[test]
    fn what_waits_goes_back_as_another_is_freed_or_mapped_where_the_app_runs_short() {
        static LEFT: AtomicU64 = AtomicU64::new(0);
        // SAFETY: the pages are this test's, which is done with them.
        let free = |kept: &Kept, at: usize, pages: usize| unsafe { kept.keep(at, pages * PAGE) };
        let free_new = |kept: &Kept, pages: usize| free(kept, map(None, pages * PAGE).unwrap(), pages);
        let grow = |kept: &Kept| {
            let at = map(None, 4 * PAGE).unwrap();
            let pages = if kept.grew(at, 4 * PAGE, 5 * PAGE) { 5 } else { 4 };
            // SAFETY: as above.
            unsafe { unmap(at, pages * PAGE) };
        };
        let ways: [(&str, &dyn Fn(&Kept)); 3] = [
            ("one of a size that is known is freed", &|kept| free_new(kept, 1)),
            ("a new one is mapped", &|kept| assert!(kept.mapping(3 * PAGE).is_some_and(|(_, new)| new))),
            ("one grows where it is", &grow),
        ];
        for (way, done) in ways {
            for (left, waits) in [(LEAST_LEFT, true), (LEAST_LEFT - 1, false)] {
                let kept = Kept::new(|| LEFT.load(Ordering::Relaxed));
                LEFT.store(LEAST_LEFT, Ordering::Relaxed);
                for pages in [2, 1, 2] {
                    free_new(&kept, pages);
                }
                LEFT.store(left, Ordering::Relaxed);
                done(&kept);
                assert_eq!(kept.take(2 * PAGE).is_some(), waits, "{way}, with {left} bytes left");
                kept.give_back();
            }
        }
    }

    #[test]
    fn a_block_has_the_mapping_that_waits_for_it_and_the_system_is_not_asked() {
        let kept = Kept::new(|| panic!("the system was asked what is left"));
        assert!(kept.mapping(PAGE).is_some_and(|(_, new)| new), "nothing waits");
        kept.bytes.store(PAGE, Ordering::Relaxed);
        kept.places[0].store(map(None, PAGE).unwrap() + 1, Ordering::Relaxed);
        assert!(kept.mapping(PAGE).is_some_and(|(_, new)| !new));
    }

    /// Six threads map, write, grow and free blocks of four sizes while the app crosses the line, so that one
    /// thread's giving back lands as another frees, takes or grows, and one of them gives back on its own as the
    /// system's word that memory runs short does. A mapping holds what its own thread wrote to it until that
    /// thread gives it up, none is handed to two of them, and what waits is what is counted: once every thread
    /// is done and all has gone back, no byte is owed and no mapping stands in a place.
    #[test]
    fn threads_at_the_line_hand_no_mapping_twice_and_lose_none() {
        static LEFT: AtomicU64 = AtomicU64::new(LEAST_LEFT);
        let kept = Kept::new(|| LEFT.load(Ordering::Relaxed));
        std::thread::scope(|together| {
            for thread in 0..6_usize {
                let kept = &kept;
                together.spawn(move || {
                    // Each thread marks within a band of its own, so two handed one mapping never mark alike.
                    let mark = |step: usize| (thread * 32 + step % 32) as u8;
                    for step in 0..240 {
                        // Short one step in three, so a giving back falls where another is mapping.
                        LEFT.store(if (step + thread) % 3 == 0 { LEAST_LEFT - 1 } else { LEAST_LEFT }, Ordering::Relaxed);
                        let mut size = [PAGE, 2 * PAGE, 3 * PAGE, 5 * PAGE][(step + thread) % 4];
                        let Some((at, _)) = kept.mapping(size) else { continue };
                        // SAFETY: the mapping is this thread's alone and holds these bytes.
                        unsafe {
                            for n in (0..size).step_by(PAGE) {
                                with_exposed_provenance_mut::<u8>(at + n).write(mark(step));
                            }
                        }
                        if thread == 5 && step % 5 == 0 {
                            kept.give_back();
                        }
                        // A block grown where it is maps a page past its end, where another's may already stand.
                        if step % 5 == 4 && kept.grew(at, size, size + PAGE) {
                            size += PAGE;
                            // SAFETY: the page the grow added is the mapping's now.
                            unsafe { with_exposed_provenance_mut::<u8>(at + size - PAGE).write(mark(step)) };
                        }
                        // SAFETY: each place is one of the mapping this thread still holds, written just above.
                        let whole = unsafe { (0..size).step_by(PAGE).all(|n| with_exposed_provenance_mut::<u8>(at + n).read() == mark(step)) };
                        assert!(whole, "thread {thread} read another's mark at step {step}");
                        // SAFETY: the thread is done with this mapping and no other thread holds it.
                        unsafe { kept.keep(at, size) };
                    }
                });
            }
        });
        kept.give_back();
        assert_eq!(kept.bytes.load(Ordering::Relaxed), 0, "bytes are counted for mappings that are gone");
        assert!(kept.places.iter().all(|place| held_size(place.load(Ordering::Relaxed)) == 0), "a mapping waits after all went back");
    }

    /// Pictures of seven buffers that stay as they are and two that grow with each. Those are of a new size every time, by
    /// a few pages, and were each of them to send all back, no picture would have a buffer of the one before it.
    #[test]
    fn a_buffer_that_grows_with_every_picture_leaves_the_others_to_be_reused_and_does_not_fill_the_memory() {
        let kept = Kept::new(|| u64::MAX);
        let (mut new, mut most) = (0, 0);
        for picture in 0..60 {
            let sizes = [[8 * LARGE_BLOCK; 7].as_slice(), &[2 * LARGE_BLOCK + picture * 3 * PAGE; 2]].concat();
            let mut blocks = Vec::new();
            for size in sizes.into_iter().map(mapped_size) {
                let waited = kept.take(size);
                new += usize::from(waited.is_none());
                blocks.push((waited.or_else(|| map(None, size)).unwrap(), size));
            }
            for (at, size) in blocks {
                // SAFETY: the mapping is this picture's, which is done with it.
                unsafe { kept.keep(at, size) };
                most = most.max(kept.bytes.load(Ordering::Relaxed));
            }
        }
        kept.give_back();
        assert!(new <= 60, "{new} of 540 buffers were mapped afresh");
        assert!(most <= 9 * 8 * LARGE_BLOCK, "{most} bytes waited");
    }

    /// What the process holds, by the system's own account, after 2.5 GiB of large blocks were written and freed, half of
    /// them made smaller first. The tests beside this one hold a few hundred megabytes at the most.
    #[test]
    fn every_page_of_a_freed_mapping_goes_back() {
        let held = || app_memory().unwrap().0;
        let before = held();
        for more in 0..64 {
            let block = Block::new((40 << 20) + more * PAGE, 1, false, more);
            if more % 2 == 0 { block.resized((8 << 20) + more * PAGE).free() } else { block.free() }
        }
        let left = held().saturating_sub(before);
        assert!(left < 768 << 20, "{left} bytes are still held");
    }
}
