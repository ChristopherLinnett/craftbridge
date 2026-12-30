//! How much memory the app may still allocate, and how much there is in all, as the platform says them.
//!
//! An exporter that renders frames needs the first number to size its thread pool, and to refuse a frame the
//! memory cannot hold at all before it renders; a session needs the second beside it to hold its caches to a
//! share of the memory. EffectCraft's own memory reading has no branch for iOS or Android, so left to itself
//! it bounds the frames in flight by the thread count alone and its caches by a desktop's figure. The core
//! reads both itself, because it knows nothing of EffectCraft (AGENTS.md §2).
//!
//! Every platform answers its own figure or the reason it has none, never a figure made up in its place:
//! a caller holding work to the memory cannot tell a guess from a reading, and a guess too high lets the
//! system end the app mid-export. Every decision is plain safe code that the host tests run: what a
//! `/proc/meminfo` line says and in what unit, how the kernel's answers read, what an iPhone's two numbers
//! come to, and the words of each failure. Only the calls into the system are `unsafe`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[cfg(any(all(target_os = "ios", not(target_env = "sim")), all(test, target_vendor = "apple")))]
use mach2::task_info::{TASK_VM_INFO, task_vm_info};

/// The memory the platform says the app may still allocate, in bytes:
///
/// - on an iPhone, `os_proc_available_memory()`: what the app may allocate before the system's per-app
///   limit ends it, 0 for an app already past it;
/// - on Android and on Linux, the kernel's `MemAvailable`: its estimate of what can be allocated without
///   swapping;
/// - on a Mac, and in the iOS Simulator, which holds no app to a limit of its own and runs on the Mac's
///   memory, the host's own figure: the share of its memory the kernel counts as available
///   (`kern.memorystatus_level`, in whole percents of `hw.memsize`).
///
/// A phone counts memory the app has freed as held for as long as the app's allocator keeps it, so a figure
/// read just after a large freeing may not have moved: [`give_back_freed_memory`] says when it does.
///
/// # Errors
///
/// Why the platform gives no figure, in words: its report cannot be read or holds no figure, or the
/// platform is none of the above.
pub fn available_memory() -> Result<u64, String> {
    platform_figure()
}

/// Asks the app's allocator to give the phone back the memory the app has freed. The allocator keeps some of it
/// for the next allocations, and the phone counts that as the app's: an iPhone ends an app past its limit with
/// freed memory still in the allocator's hands.
///
/// - On an iPhone nothing asks the system's allocator for it outright: `malloc_zone_pressure_relief` finds nothing to
///   give there. It lets go of what it keeps a share at a time, about once a second, and of large blocks only as the
///   app allocates and frees: an idle app's stay with it. So each call allocates and frees a small block, and a
///   caller that waits for the memory calls this until [`available_memory`] shows it, for as long as
///   [`FREED_MEMORY_SHOWS_WITHIN`] says. The library an app links has `ReturningAllocator` for its large blocks, which
///   gives back at once the few it keeps.
/// - On Android the allocator returns a large block as it is freed, and this has it return the small ones it
///   keeps (`mallopt` with `M_PURGE`), at once.
/// - Anywhere else nothing is asked of the system's allocator: the figure there is a whole machine's.
pub fn give_back_freed_memory() {
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    super::allocator::give_back();
    platform_give_back();
}

/// Has the system's own word that memory runs short give back the memory the app has freed ([`give_back_freed_memory`]),
/// from now on and for as long as the process runs, whether an engine is at work or idle. The system tells it to the process
/// itself, so no app has a warning to pass on. Asked again, it changes nothing.
///
/// Only an Apple phone's library keeps large freed blocks to give back then: anywhere else this does nothing.
pub(crate) fn give_back_freed_memory_when_it_runs_short() {
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    pressure::hear();
}

/// The system's word that memory runs short, from `<dispatch/source.h>`.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
pub(crate) mod pressure {
    use std::ffi::{c_ulong, c_void};
    use std::ptr::null_mut;
    use std::sync::OnceLock;

    /// `DISPATCH_MEMORYPRESSURE_WARN` and `DISPATCH_MEMORYPRESSURE_CRITICAL`: the kinds of word that ask for memory.
    const SHORT: c_ulong = 0x02 | 0x04;

    /// Whether the system took the ask, once it was made.
    pub(crate) static HEARS: OnceLock<bool> = OnceLock::new();

    // In the system library every Apple process links.
    unsafe extern "C" {
        static _dispatch_source_type_memorypressure: c_void;
        fn dispatch_source_create(kind: *const c_void, handle: usize, mask: c_ulong, queue: *mut c_void) -> *mut c_void;
        fn dispatch_source_set_event_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
        fn dispatch_activate(source: *mut c_void);
    }

    /// What the system calls, on a thread of its own.
    pub(crate) extern "C" fn heard(_: *mut c_void) {
        super::give_back_freed_memory();
    }

    pub(super) fn hear() {
        HEARS.get_or_init(|| {
            // SAFETY: the kind is the system's own, its handle is 0 as the header asks, and no queue is the system's default
            // one. The source is null, and then left alone, or a new one, which gets its handler before it starts and is
            // never let go. The handler takes nothing and is there for as long as the process.
            unsafe {
                let source = dispatch_source_create(&raw const _dispatch_source_type_memorypressure, 0, SHORT, null_mut());
                if !source.is_null() {
                    dispatch_source_set_event_handler_f(source, heard);
                    dispatch_activate(source);
                }
                !source.is_null()
            }
        });
    }
}

/// How long [`available_memory`] may take to count memory the app has freed, while [`give_back_freed_memory`] is called
/// again and again:
///
/// - on an iPhone, the allocator's last share comes three to four seconds after the freeing, however much it is, and
///   the time leaves it two shares more;
/// - on Android and on Linux the figure moves as the memory is freed, and the time is for a kernel that is busy;
/// - `None` elsewhere: a Mac's figure is a percentage of the machine's memory, and stays where it was as one process
///   frees gigabytes, so there is nothing to wait for.
pub const FREED_MEMORY_SHOWS_WITHIN: Option<Duration> = if cfg!(all(target_os = "ios", not(target_env = "sim"))) {
    Some(Duration::from_secs(6))
} else if cfg!(any(target_os = "android", target_os = "linux")) {
    Some(Duration::from_secs(1))
} else {
    None
};

/// The memory a platform states in all ([`total_memory`]), by whose it is: a caller that takes a share of it
/// leaves room for the system and the other apps only where they take from the same memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotalMemory {
    /// The app's own limit, in bytes: the most the system lets the app hold before it ends it. No other app
    /// takes from it.
    AppLimit(u64),
    /// The machine's memory, in bytes, which the system and every other app take from too.
    Machine(u64),
}

impl TotalMemory {
    /// The bytes stated, the app's own or the machine's.
    #[must_use]
    pub fn bytes(self) -> u64 {
        match self {
            Self::AppLimit(bytes) | Self::Machine(bytes) => bytes,
        }
    }
}

/// The memory the platform states in all, the figure whose share stays within what the app may ever hold:
///
/// - on an iPhone, the app's own limit: what the app holds now (its physical footprint, which the system
///   holds to the limit) and what it may still allocate, together, both from one answer of the kernel's
///   (`task_info`), so that memory the app takes or frees meanwhile moves neither alone. Never the memory
///   installed: the system ends an app that passes its limit however much of the phone is free, and
///   the limit lies far below what is installed (an iPhone with 6 GB gives an app about 3 GiB), so a cache
///   kept to a share of the installed memory could grow past all the app may ever have. An app past its
///   limit, and a process that is no app and has none, may allocate nothing more, so the figure is what it
///   holds;
/// - on Android and on Linux, the kernel's `MemTotal`: the memory installed, less what the kernel keeps for
///   itself. Android holds an app's native memory to no limit of its own; it ends apps as the whole phone
///   runs short, those in the background first, so the phone's memory is what the app's is weighed against;
/// - on a Mac, and in the iOS Simulator, which runs on the Mac's memory, the memory installed (`hw.memsize`).
///
/// # Errors
///
/// Why the platform gives no figure, in words, as [`available_memory`] answers it.
pub fn total_memory() -> Result<TotalMemory, String> {
    platform_total()
}

/// An iPhone's own limit for the app.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn platform_total() -> Result<TotalMemory, String> {
    let (held, left) = app_memory()?;
    app_limit(held, left)
}

/// The kernel's `MemTotal`, from the report [`platform_figure`] reads.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn platform_total() -> Result<TotalMemory, String> {
    meminfo_figure(std::fs::read_to_string(MEMINFO), "MemTotal").map(TotalMemory::Machine)
}

/// The host's own memory, on a Mac and in the iOS Simulator.
#[cfg(any(target_os = "macos", all(target_os = "ios", target_env = "sim")))]
fn platform_total() -> Result<TotalMemory, String> {
    sysctl_number(WHOLE_MEMORY).map(TotalMemory::Machine)
}

/// A platform none of the above: it has no figure this module knows how to ask for.
#[cfg(not(any(target_os = "ios", target_os = "android", target_os = "linux", target_os = "macos")))]
fn platform_total() -> Result<TotalMemory, String> {
    Err("this platform gives no figure for the memory it has in all".to_string())
}

/// The limit of an app that holds `held` bytes and may allocate `left` more, which the system counts as the
/// limit less what the app holds.
#[cfg(any(all(target_os = "ios", not(target_env = "sim")), test))]
fn app_limit(held: u64, left: u64) -> Result<TotalMemory, String> {
    held.checked_add(left)
        .map(TotalMemory::AppLimit)
        .ok_or_else(|| format!("an app that holds {held} bytes and may allocate {left} more has a limit of more bytes than a figure counts"))
}

/// An iPhone's own figure for the app.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn platform_figure() -> Result<u64, String> {
    let answer = app_memory_left();
    u64::try_from(answer).map_err(|_| format!("os_proc_available_memory answered {answer}, more bytes than a figure counts"))
}

/// The kernel's `MemAvailable`, from the report every Android and Linux kernel since 3.14 writes.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn platform_figure() -> Result<u64, String> {
    meminfo_figure(std::fs::read_to_string(MEMINFO), "MemAvailable")
}

/// The host's own figure, on a Mac and in the iOS Simulator.
#[cfg(any(target_os = "macos", all(target_os = "ios", target_env = "sim")))]
fn platform_figure() -> Result<u64, String> {
    host_figure(sysctl_number(c"kern.memorystatus_level")?, sysctl_number(WHOLE_MEMORY)?)
}

/// The sysctl an Apple kernel answers the memory installed under.
#[cfg(any(target_os = "macos", all(target_os = "ios", any(target_env = "sim", test))))]
const WHOLE_MEMORY: &std::ffi::CStr = c"hw.memsize";

/// A platform none of the above: it has no figure this module knows how to ask for.
#[cfg(not(any(target_os = "ios", target_os = "android", target_os = "linux", target_os = "macos")))]
fn platform_figure() -> Result<u64, String> {
    Err("this platform gives no figure for the memory an app may still allocate".to_string())
}

/// One allocation and one freeing, each of them a moment at which an iPhone's allocator may let go of what it
/// keeps. The block is of whole pages, since those are what the allocator keeps.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn platform_give_back() {
    drop(std::hint::black_box(vec![1_u8; 64 << 10]));
}

/// Android's own call for it, whose option every Android the SDK runs on knows (API 28 and later).
#[cfg(target_os = "android")]
fn platform_give_back() {
    // SAFETY: the function takes two numbers, reads no memory of ours and may be called at any time from any
    // thread; `M_PURGE` ignores the second.
    unsafe { mallopt(M_PURGE, 0) };
}

/// A machine's figure, which no one process's freed memory moves enough to ask for.
#[cfg(not(any(all(target_os = "ios", not(target_env = "sim")), target_os = "android")))]
fn platform_give_back() {}

/// `<malloc.h>`'s option to release the memory not in use back to the kernel, which `libc` does not declare.
#[cfg(target_os = "android")]
const M_PURGE: std::ffi::c_int = -101;

#[cfg(target_os = "android")]
unsafe extern "C" {
    /// `mallopt` from `<malloc.h>`, in the C library every Android process links from API 26 on.
    fn mallopt(option: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
}

/// Where Android's and Linux's kernels report their memory.
#[cfg(any(target_os = "android", target_os = "linux", test))]
const MEMINFO: &str = "/proc/meminfo";

/// The figure a read of [`MEMINFO`] gives under `field`, or why it gives none: a report the system would not
/// let the app read, or one with no figure of that name in kibibytes.
#[cfg(any(target_os = "android", target_os = "linux", test))]
fn meminfo_figure(read: std::io::Result<String>, field: &str) -> Result<u64, String> {
    let text = read.map_err(|error| format!("{MEMINFO} could not be read: {error}"))?;
    parse_meminfo(&text, field).ok_or_else(|| format!("{MEMINFO} holds no {field} figure in kB"))
}

/// The figure `field` from the text of `/proc/meminfo`, in bytes. The kernel writes it in kibibytes under
/// the unit `kB`; a line in any other unit, with no number or with a number too large for bytes is no
/// figure rather than a guess, and so is a report that has no such line (`MemAvailable`'s, in a kernel older
/// than 3.14).
/// A Linux test build notes each figure a read gives under the name of the line it read, as
/// `sysctl_number` notes a Mac's answers, so the live test can hold its figure to the answers of the very
/// call that made it; a test that reads a report of its own notes its figure on its own thread, which
/// the live test never reads.
#[cfg(any(target_os = "android", target_os = "linux", test))]
fn parse_meminfo(text: &str, field: &str) -> Option<u64> {
    // `_name` is the name of the line read, which only the seam below reads, in a Linux test build.
    let (_name, value) = text.lines().filter_map(|line| line.split_once(':')).find(|(name, _)| name.trim() == field)?;
    let mut words = value.split_whitespace();
    let number: u64 = words.next()?.parse().ok()?;
    if words.next()? != "kB" || words.next().is_some() {
        return None;
    }
    let figure = number.checked_mul(1024)?;
    #[cfg(all(test, target_os = "linux"))]
    KERNEL_ANSWERS.with_borrow_mut(|answers| answers.push((_name.trim().to_string(), figure)));
    Some(figure)
}

/// The host's available memory from the kernel's two answers: `level` percent of its `total` bytes. A
/// share above the whole is no figure the kernel could mean.
#[cfg(any(target_os = "macos", all(target_os = "ios", target_env = "sim"), test))]
fn host_figure(level: u64, total: u64) -> Result<u64, String> {
    if level > 100 {
        return Err(format!("kern.memorystatus_level reads {level} percent, more than the whole memory"));
    }
    // A share of at most the whole of a 64-bit number is itself one.
    u64::try_from(u128::from(total) * u128::from(level) / 100).map_err(|_| format!("{level} percent of {total} bytes is more bytes than a figure counts"))
}

/// The number the kernel answers for the sysctl `name`, which it writes as an `int` or a 64-bit quad. On an
/// iPhone only a test asks: the memory installed there is no figure for an app.
#[cfg(any(target_os = "macos", all(target_os = "ios", any(target_env = "sim", test))))]
fn sysctl_number(name: &std::ffi::CStr) -> Result<u64, String> {
    let mut answer = [0_u8; 8];
    let mut size = answer.len();
    // SAFETY: `name` is a NUL-terminated string the call only reads; the call writes at most `size`
    // bytes into `answer`, which holds that many, and sets `size` to the bytes it wrote; a null new
    // value of length 0 sets nothing.
    let status = unsafe { libc::sysctlbyname(name.as_ptr(), answer.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0) };
    if status != 0 {
        return Err(format!("the kernel did not answer {}: {}", name.to_string_lossy(), std::io::Error::last_os_error()));
    }
    let number = sysctl_value(answer, size).ok_or_else(|| format!("the kernel answered {} in {size} bytes, which is no number", name.to_string_lossy()))?;
    #[cfg(test)]
    KERNEL_ANSWERS.with_borrow_mut(|answers| answers.push((name.to_string_lossy().into_owned(), number)));
    Ok(number)
}

#[cfg(all(test, any(target_os = "macos", target_os = "ios", target_os = "linux")))]
thread_local! {
    /// Each number the kernel answered a read on this thread, under the name it was asked by, in the
    /// order asked, so a test holds the figure to the answers of the very call that made it:
    /// `sysctl_number` notes a Mac's two answers under their sysctl names, and a read of the kernel's
    /// report on Linux notes the figure its line carried under that field's name. The level a Mac is
    /// answered and the figure a Linux machine reads both follow what other work takes and gives back
    /// between any two reads, so no value a test reads again around the call says what that call was
    /// answered. Android reads the same report, but no test there holds its figure to its answers, so
    /// its builds note nothing.
    static KERNEL_ANSWERS: std::cell::RefCell<Vec<(String, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The number in a sysctl's answer, in the machine's own byte order: its first four bytes for an `int`,
/// all eight for a quad, and no number for an answer of any other size.
#[cfg(any(target_os = "macos", all(target_os = "ios", target_env = "sim"), test))]
fn sysctl_value(answer: [u8; 8], size: usize) -> Option<u64> {
    match size {
        4 => answer.first_chunk::<4>().map(|int| u64::from(u32::from_ne_bytes(*int))),
        8 => Some(u64::from_ne_bytes(answer)),
        _ => None,
    }
}

#[cfg(all(target_os = "ios", not(target_env = "sim")))]
unsafe extern "C" {
    /// `os_proc_available_memory` from `<os/proc.h>`, in the system library every iOS process links.
    #[link_name = "os_proc_available_memory"]
    fn os_proc_available_memory_raw() -> usize;
}

/// What iOS says the app may still allocate, in bytes.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn app_memory_left() -> usize {
    // SAFETY: the function takes no arguments, reads no memory of ours and has no precondition; it only
    // returns a number.
    unsafe { os_proc_available_memory_raw() }
}

/// The same for the allocator, which has no more to say than that the app runs short.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn system_leaves() -> u64 {
    u64::try_from(app_memory_left()).unwrap_or(u64::MAX)
}

/// No limit: nothing but an iPhone holds the app to one that its freed memory counts against.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64", not(all(target_os = "ios", not(target_env = "sim")))))]
fn system_leaves() -> u64 {
    u64::MAX
}

/// What the system leaves the app past what it is about to take beside its allocator.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
pub(super) fn left_to_the_app() -> u64 {
    past_what_is_told(system_leaves())
}

/// What stays of `left` once the app has taken all it said it may take beside its allocator.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
fn past_what_is_told(left: u64) -> u64 {
    left.saturating_sub(BesideTheAllocator::in_all())
}

/// What the app may take, while this lives, with no call to its allocator: the GPU's memory is taken without one, and a
/// block's as it is first written, which may be long after it was mapped.
///
/// An iPhone's allocator has freed blocks wait only where the app has room for them, and it looks as a block is freed or
/// mapped. Between two such looks an export of heavy frames on the GPU took over 700 MiB, with 300 MiB of freed blocks
/// waiting beside it, and the system ended the app. One on four threads of the CPU came within 160 MiB of it so. So work
/// that takes much says first how much that may be, and blocks wait only where there is room for it and them. Nothing else
/// holds an app to a limit, and nothing reads it there.
#[derive(Debug)]
pub struct BesideTheAllocator(u64);

static BESIDE_THE_ALLOCATOR: AtomicU64 = AtomicU64::new(0);

impl BesideTheAllocator {
    #[must_use]
    pub fn up_to(bytes: u64) -> Self {
        BESIDE_THE_ALLOCATOR.fetch_add(bytes, Ordering::Relaxed);
        Self(bytes)
    }

    /// What all of the app may take so now.
    #[must_use]
    pub fn in_all() -> u64 {
        BESIDE_THE_ALLOCATOR.load(Ordering::Relaxed)
    }
}

impl Drop for BesideTheAllocator {
    fn drop(&mut self) {
        BESIDE_THE_ALLOCATOR.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// What the app holds now and what it may still allocate, in bytes, as the system counts both against the app's
/// limit: its physical footprint, and the figure `os_proc_available_memory` answers, which Apple's `<os/proc.h>`
/// says this call answers as well. A Mac's kernel answers the same question of a process of its own, so a Mac's
/// tests, and the Simulator's, make the call an iPhone's figure rests on.
#[cfg(any(all(target_os = "ios", not(target_env = "sim")), all(test, target_vendor = "apple")))]
pub(crate) fn app_memory() -> Result<(u64, u64), String> {
    let mut info = task_vm_info::default();
    let mut count = words(size_of::<task_vm_info>());
    // SAFETY: `mach_task_self` names this process's own task and takes nothing; `task_info` writes at most
    // `count` words into `info`, which holds that many, and sets `count` to the words it wrote. `info` is
    // plain numbers, all of them set before the call, so a field an older kernel leaves out reads 0.
    let status = unsafe { mach2::task::task_info(mach2::traps::mach_task_self(), TASK_VM_INFO, (&raw mut info).cast(), &raw mut count) };
    app_memory_answered(status, count, info.phys_footprint, info.limit_bytes_remaining)
}

/// `bytes` of an answer of `task_info`, in the words the kernel counts one in.
#[cfg(any(all(target_os = "ios", not(target_env = "sim")), all(test, target_vendor = "apple")))]
const fn words(bytes: usize) -> u32 {
    (bytes / size_of::<mach2::vm_types::natural_t>()) as u32
}

/// The words an answer has at the least where it holds what the app may still allocate, which the kernel fills
/// from iOS 13 on (`TASK_VM_INFO_REV4_COUNT` in `<mach/task_info.h>`).
#[cfg(any(all(target_os = "ios", not(target_env = "sim")), all(test, target_vendor = "apple")))]
const WITH_WHAT_IS_LEFT: u32 = words(std::mem::offset_of!(task_vm_info, limit_bytes_remaining) + size_of::<u64>());

/// The footprint `held` and what is `left` of a call that ended with `status` and answered `count` words, or why there
/// are none: a call the kernel refused, one whose answer ends before what is left, which would read as an app with
/// nothing left, and one that left the footprint out, which no process that runs has at 0.
#[cfg(any(all(target_os = "ios", not(target_env = "sim")), all(test, target_vendor = "apple")))]
fn app_memory_answered(status: i32, count: u32, held: u64, left: u64) -> Result<(u64, u64), String> {
    if status != 0 {
        return Err(format!("task_info(TASK_VM_INFO) answered {status}"));
    }
    if count < WITH_WHAT_IS_LEFT {
        return Err(format!("task_info(TASK_VM_INFO) answered {count} words, which hold nothing of what the app may still allocate"));
    }
    if held == 0 {
        return Err("task_info(TASK_VM_INFO) answered no footprint".to_string());
    }
    Ok((held, left))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A report as Android's kernel writes it, the fields around the two the core reads included.
    const REPORT: &str = "MemTotal:        3860016 kB\nMemFree:          212336 kB\nMemAvailable:    1887920 kB\nBuffers:            9040 kB\n";

    #[test]
    fn mem_available_is_read_in_bytes() {
        assert_eq!(parse_meminfo(REPORT, "MemAvailable"), Some(1_887_920 * 1024));
    }

    #[test]
    fn the_total_is_the_reports_mem_total_in_bytes() {
        assert_eq!(meminfo_figure(Ok(REPORT.to_string()), "MemTotal"), Ok(3_860_016 * 1024));
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let words = format!("/proc/meminfo could not be read: {refused}");
        assert_eq!(meminfo_figure(Err(refused), "MemTotal"), Err(words));
        assert_eq!(meminfo_figure(Ok("MemAvailable: 10 kB\n".to_string()), "MemTotal"), Err("/proc/meminfo holds no MemTotal figure in kB".to_string()));
    }

    #[test]
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    fn what_the_app_may_take_beside_its_allocator_is_not_left_for_freed_blocks() {
        let first = BesideTheAllocator::up_to(3);
        let second = BesideTheAllocator::up_to(4);
        assert_eq!(past_what_is_told(10), 3, "both are told");
        assert_eq!(past_what_is_told(6), 0, "more is told than the system leaves");
        drop(first);
        assert_eq!(past_what_is_told(10), 6);
        drop(second);
        assert_eq!(past_what_is_told(10), 10, "nothing is told once the work has ended");
    }

    #[test]
    fn only_the_line_asked_for_counts() {
        for field in ["MemAvailable", "MemTotal"] {
            // Neighbouring names that merely begin with it, or hold it, are other figures.
            let report = format!("{field}Extra: 5 kB\nX{field}: 6 kB\nMemFree: 7 kB\n");
            assert_eq!(parse_meminfo(&report, field), None);
            assert_eq!(parse_meminfo(&format!("MemFree: 7 kB\n{field}:  8 kB\n"), field), Some(8 * 1024));
        }
    }

    #[test]
    fn an_iphones_limit_is_what_the_app_holds_and_what_it_may_still_allocate() {
        assert_eq!(app_limit(120 << 20, 2928 << 20), Ok(TotalMemory::AppLimit(3048 << 20)));
        assert_eq!(app_limit(2100 << 20, 0), Ok(TotalMemory::AppLimit(2100 << 20)), "an app past its limit may allocate nothing more");
        assert_eq!(app_limit(1, u64::MAX - 1), Ok(TotalMemory::AppLimit(u64::MAX)));
        assert_eq!(
            app_limit(2, u64::MAX - 1),
            Err("an app that holds 2 bytes and may allocate 18446744073709551614 more has a limit of more bytes than a figure counts".to_string())
        );
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_figure_the_kernel_left_out_of_an_apps_memory_answers_why() {
        // The words of Apple's own header, apart from the core's count of them: 93 in all, less the four, two and one that
        // came after what is left.
        assert_eq!((words(size_of::<task_vm_info>()), WITH_WHAT_IS_LEFT), (93, 86));
        assert_eq!(app_memory_answered(0, 86, 120 << 20, 2928 << 20), Ok((120 << 20, 2928 << 20)));
        assert_eq!(app_memory_answered(0, 93, 2100 << 20, 0), Ok((2100 << 20, 0)), "an app past its limit");
        assert_eq!(
            app_memory_answered(0, 84, 120 << 20, 0),
            Err("task_info(TASK_VM_INFO) answered 84 words, which hold nothing of what the app may still allocate".to_string())
        );
        assert_eq!(app_memory_answered(4, 93, 120 << 20, 2928 << 20), Err("task_info(TASK_VM_INFO) answered 4".to_string()));
        assert_eq!(app_memory_answered(0, 93, 0, 2928 << 20), Err("task_info(TASK_VM_INFO) answered no footprint".to_string()));
    }

    /// The footprint is this process's own, in bytes: no less than what the process has written and still
    /// holds, and less than the machine has. Never compared with a footprint read before, which the tests
    /// beside this one move either way.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn the_footprint_counts_what_the_process_holds() {
        let held = std::hint::black_box(vec![1_u8; 64 << 20]);
        let (footprint, left) = app_memory().expect("the kernel answers a process of its own memory");
        eprintln!("the process holds {footprint} bytes and may allocate {left} more");
        let installed = sysctl_number(WHOLE_MEMORY).expect("the kernel answers the memory installed");
        assert!((held.len() as u64..installed).contains(&footprint), "{footprint} bytes, {} of them held here, of {installed} installed", held.len());
    }

    #[test]
    fn a_figure_that_cannot_be_read_is_no_figure() {
        for report in [
            "",
            "MemTotal: 10 kB\n",
            "MemAvailable:\n",
            "MemAvailable: kB\n",
            "MemAvailable: lots kB\n",
            "MemAvailable: -5 kB\n",
            "MemAvailable: 12\n",
            "MemAvailable: 12 MB\n",
            "MemAvailable: 12 kB extra\n",
            "MemAvailable 12 kB\n",
            "no colon at all",
        ] {
            assert_eq!(parse_meminfo(report, "MemAvailable"), None, "{report:?}");
        }
    }

    #[test]
    fn a_figure_too_large_for_bytes_is_no_figure() {
        assert_eq!(parse_meminfo("MemAvailable: 18446744073709551615 kB\n", "MemAvailable"), None);
        let largest = u64::MAX / 1024;
        assert_eq!(parse_meminfo(&format!("MemAvailable: {largest} kB\n"), "MemAvailable"), Some(largest * 1024));
        assert_eq!(parse_meminfo(&format!("MemAvailable: {} kB\n", largest + 1), "MemAvailable"), None);
    }

    #[test]
    fn a_report_that_cannot_be_read_or_holds_no_figure_answers_why() {
        assert_eq!(meminfo_figure(Ok(REPORT.to_string()), "MemAvailable"), Ok(1_887_920 * 1024));
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let words = format!("/proc/meminfo could not be read: {refused}");
        assert_eq!(meminfo_figure(Err(refused), "MemAvailable"), Err(words));
        assert_eq!(meminfo_figure(Ok("MemTotal: 10 kB\n".to_string()), "MemAvailable"), Err("/proc/meminfo holds no MemAvailable figure in kB".to_string()));
    }

    #[test]
    fn the_hosts_figure_is_its_share_of_the_whole_memory() {
        assert_eq!(host_figure(79, 64 << 30), Ok(79 * (64 << 30) / 100));
        assert_eq!(host_figure(0, 64 << 30), Ok(0), "a host with nothing to spare has no memory to give");
        assert_eq!(host_figure(100, u64::MAX), Ok(u64::MAX), "the whole of the largest memory");
        assert_eq!(host_figure(101, 64 << 30), Err("kern.memorystatus_level reads 101 percent, more than the whole memory".to_string()));
    }

    #[test]
    fn a_sysctl_answers_an_int_or_a_quad_and_nothing_else() {
        let int = [79, 0, 0, 0, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(sysctl_value(int, 4), Some(u64::from(u32::from_ne_bytes([79, 0, 0, 0]))), "only the int's own bytes count");
        let quad = (64_u64 << 30).to_ne_bytes();
        assert_eq!(sysctl_value(quad, 8), Some(64 << 30));
        for size in [0, 1, 2, 3, 5, 7, 9] {
            assert_eq!(sysctl_value(quad, size), None, "{size} bytes");
        }
    }

    /// The names a Mac's figure is read under, as its `sysctl` command is asked for them and in the order
    /// the core asks: the share of the memory available, in whole percents, then the whole memory, in
    /// bytes. Spelt here apart from the core's own, so the command checks which names the core asks for
    /// rather than repeating them.
    const HOST_NAMES: [&str; 2] = ["kern.memorystatus_level", "hw.memsize"];

    /// What a live platform reads its figure under, held to the answers its call recorded: the core must
    /// have been answered exactly `names`, in that order and no others, and the numbers answered come
    /// back in that order for the platform's own figure. One definition both live tests stand on where
    /// the platforms agree: a figure made of other answers — an ask of another name, a second read
    /// around the call, no read at all — is refused by its names before any number is read.
    fn kernel_asked(answers: &[(String, u64)], names: &[&str]) -> Result<Vec<u64>, String> {
        let asked: Vec<&str> = answers.iter().map(|(name, _)| name.as_str()).collect();
        if asked != names {
            return Err(format!("the core asked the kernel for {asked:?}, not {names:?}"));
        }
        Ok(answers.iter().map(|(_, number)| *number).collect())
    }

    /// Whether `figure` is the share the core makes of what the kernel answered it, and if not, why, in
    /// words: `answers` holds each name the core asked for with the number answered, and the `sysctl`
    /// command reads the whole memory as `memory`. The core asked for [`HOST_NAMES`] in their order, was
    /// answered that whole memory, and the figure is exactly what [`host_figure`], the one place the share
    /// is computed, makes of it at the level answered. Only the whole memory is held to a read of the
    /// test's own, since it alone stays put between two reads.
    fn held_to_the_kernels_answers(figure: u64, answers: &[(String, u64)], memory: u64) -> Result<(), String> {
        let numbers = kernel_asked(answers, &HOST_NAMES)?;
        // The names asked were HOST_NAMES' own two, in their order: the level, then the whole memory.
        let (level, answered) = (numbers[0], numbers[1]);
        if answered != memory {
            return Err(format!("the kernel answered the core {answered} bytes of memory, where sysctl reads {memory}"));
        }
        if host_figure(level, memory) != Ok(figure) {
            return Err(format!("{figure} bytes is not {level} percent of {memory} bytes, the level the kernel answered the core"));
        }
        Ok(())
    }

    /// The whole memory of a hosted macOS runner, 7 GiB, where a level is some 75 MB of it.
    const RUNNER_MEMORY: u64 = 7_516_192_768;

    /// What the kernel answers the core at `level` percent of `memory` bytes, in the order it asks.
    fn answered(level: u64, memory: u64) -> Vec<(String, u64)> {
        HOST_NAMES.iter().map(|name| name.to_string()).zip([level, memory]).collect()
    }

    #[test]
    fn a_figure_holds_at_the_level_the_kernel_answered_however_far_the_level_moved() {
        // sysctl can read the level as 68 just before the call and just after it while the call is
        // answered 69 and makes this figure: the level rose and fell back between the reads. No level
        // read around the call enters the check, so no move of the level can fail it.
        assert_eq!(held_to_the_kernels_answers(5_186_173_009, &answered(69, RUNNER_MEMORY), RUNNER_MEMORY), Ok(()));
        for level in [0, 58, 67, 78, 100] {
            let figure = host_figure(level, RUNNER_MEMORY).expect("a share of the whole memory");
            assert_eq!(held_to_the_kernels_answers(figure, &answered(level, RUNNER_MEMORY), RUNNER_MEMORY), Ok(()), "at {level} percent");
        }
    }

    #[test]
    fn a_figure_no_whole_level_gives_is_refused() {
        let figure = host_figure(69, RUNNER_MEMORY).expect("a share of the whole memory") + 1;
        assert_eq!(
            held_to_the_kernels_answers(figure, &answered(69, RUNNER_MEMORY), RUNNER_MEMORY),
            Err("5186173010 bytes is not 69 percent of 7516192768 bytes, the level the kernel answered the core".to_string())
        );
    }

    #[test]
    fn a_figure_at_any_level_but_the_one_answered_is_refused() {
        // One level off either way, and far off either way: the level the call was answered is known.
        for level in [59, 68, 70, 79] {
            let figure = host_figure(level, RUNNER_MEMORY).expect("a share of the whole memory");
            let words = format!("{figure} bytes is not 69 percent of 7516192768 bytes, the level the kernel answered the core");
            assert_eq!(held_to_the_kernels_answers(figure, &answered(69, RUNNER_MEMORY), RUNNER_MEMORY), Err(words), "at {level} percent");
        }
    }

    #[test]
    fn a_figure_of_another_memory_is_refused() {
        let half = RUNNER_MEMORY / 2;
        let figure = host_figure(69, half).expect("a share of the whole memory");
        // The kernel answered the core another whole memory than sysctl reads, and the figure is its share.
        assert_eq!(
            held_to_the_kernels_answers(figure, &answered(69, half), RUNNER_MEMORY),
            Err("the kernel answered the core 3758096384 bytes of memory, where sysctl reads 7516192768".to_string())
        );
        // The kernel answered the whole memory, and the figure is a share of another.
        assert_eq!(
            held_to_the_kernels_answers(figure, &answered(69, RUNNER_MEMORY), RUNNER_MEMORY),
            Err("2593086504 bytes is not 69 percent of 7516192768 bytes, the level the kernel answered the core".to_string())
        );
        // A memory answered a byte short is refused even where its share rounds down to the same figure.
        let figure = host_figure(69, RUNNER_MEMORY).expect("a share of the whole memory");
        assert_eq!(host_figure(69, RUNNER_MEMORY - 1), Ok(figure), "a byte less of memory, the same share");
        assert_eq!(
            held_to_the_kernels_answers(figure, &answered(69, RUNNER_MEMORY - 1), RUNNER_MEMORY),
            Err("the kernel answered the core 7516192767 bytes of memory, where sysctl reads 7516192768".to_string())
        );
    }

    #[test]
    fn the_core_asks_for_the_level_then_the_whole_memory_and_nothing_else() {
        let figure = host_figure(69, RUNNER_MEMORY).expect("a share of the whole memory");
        let refused = |asked: &str| Err(format!("the core asked the kernel for {asked}, not [\"kern.memorystatus_level\", \"hw.memsize\"]"));
        let pressure = vec![("kern.memorystatus_vm_pressure_level".to_string(), 69), ("hw.memsize".to_string(), RUNNER_MEMORY)];
        assert_eq!(held_to_the_kernels_answers(figure, &pressure, RUNNER_MEMORY), refused("[\"kern.memorystatus_vm_pressure_level\", \"hw.memsize\"]"));
        let usable = vec![("kern.memorystatus_level".to_string(), 69), ("hw.memsize_usable".to_string(), RUNNER_MEMORY)];
        assert_eq!(held_to_the_kernels_answers(figure, &usable, RUNNER_MEMORY), refused("[\"kern.memorystatus_level\", \"hw.memsize_usable\"]"));
        let mut swapped = answered(69, RUNNER_MEMORY);
        swapped.reverse();
        assert_eq!(held_to_the_kernels_answers(figure, &swapped, RUNNER_MEMORY), refused("[\"hw.memsize\", \"kern.memorystatus_level\"]"));
        let level_only = answered(69, RUNNER_MEMORY)[..1].to_vec();
        assert_eq!(held_to_the_kernels_answers(figure, &level_only, RUNNER_MEMORY), refused("[\"kern.memorystatus_level\"]"));
        let twice = [answered(69, RUNNER_MEMORY), answered(69, RUNNER_MEMORY)].concat();
        assert_eq!(
            held_to_the_kernels_answers(figure, &twice, RUNNER_MEMORY),
            refused("[\"kern.memorystatus_level\", \"hw.memsize\", \"kern.memorystatus_level\", \"hw.memsize\"]")
        );
        assert_eq!(held_to_the_kernels_answers(figure, &[], RUNNER_MEMORY), refused("[]"));
    }

    /// A Mac's figure is the kernel's own, as its `sysctl` command reads the same two values, not a
    /// number of the core's: the core asks the kernel for the names the command is asked, is answered
    /// the whole memory the command reads, and makes its figure of the level it is answered. That level
    /// is the one the call itself was given, never one read again around it, which other work moves and
    /// gives back between any two reads.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_reports_the_kernels_share_of_its_memory() {
        let (level, memory) = sysctl_reads();
        let figure = available_memory().expect("a Mac reports its figure");
        // A test runs on a thread of its own, so these are the call's answers and no other's.
        let answers = KERNEL_ANSWERS.take();
        eprintln!("available_memory() = {figure} of {memory} bytes, from the kernel's answers {answers:?}; sysctl read level {level} just before");
        if let Err(why) = held_to_the_kernels_answers(figure, &answers, memory) {
            panic!("{why}");
        }
    }

    /// What a Mac's `sysctl` command reads under [`HOST_NAMES`]: the level, then the whole memory.
    #[cfg(target_os = "macos")]
    fn sysctl_reads() -> (u64, u64) {
        let output = std::process::Command::new("/usr/sbin/sysctl").arg("-n").args(HOST_NAMES).output().expect("sysctl runs");
        let text = String::from_utf8(output.stdout).expect("sysctl writes text");
        let numbers: Vec<u64> = text.split_whitespace().map(|word| word.parse().expect("a number")).collect();
        assert_eq!(numbers.len(), HOST_NAMES.len(), "{text:?}");
        (numbers[0], numbers[1])
    }

    /// A Mac's total is its whole memory as its `sysctl` command reads it, from one answer of the kernel's.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_macs_total_is_its_whole_memory() {
        let (_, memory) = sysctl_reads();
        assert_eq!(total_memory(), Ok(TotalMemory::Machine(memory)));
        assert_eq!(kernel_asked(&KERNEL_ANSWERS.take(), &["hw.memsize"]), Ok(vec![memory]));
    }

    /// The field a Linux machine's figure is read from, as its kernel's report names it. Spelt here
    /// apart from the core's own, so the check holds which line the core reads rather than repeating
    /// its spelling — as [`HOST_NAMES`] spells the Mac's two.
    const MEMINFO_FIELD: &str = "MemAvailable";

    /// What the core read of [`MEMINFO_FIELD`] as `figure` bytes, in the one answer its call records.
    fn read_mem_available(figure: u64) -> Vec<(String, u64)> {
        vec![(MEMINFO_FIELD.to_string(), figure)]
    }

    /// Whether `figure` is the number the core read in the call that made it, and if not, why, in words:
    /// `answers` holds what the core's read of the kernel's report recorded itself under. The core read
    /// [`MEMINFO_FIELD`] from [`MEMINFO`] once, and the figure is exactly the bytes that read gave.
    /// `MemAvailable` moves at kB grain as any other work takes and gives back memory, so no reading of
    /// the report around the call says what the call was answered, and none enters the check.
    fn held_to_the_kernels_mem_available(figure: u64, answers: &[(String, u64)]) -> Result<(), String> {
        // The one name asked means the one number the core read under it.
        let numbers = kernel_asked(answers, &[MEMINFO_FIELD])?;
        if numbers[0] != figure {
            return Err(format!("{figure} bytes is not the {MEMINFO_FIELD} figure of {} bytes the core read from {MEMINFO}", numbers[0]));
        }
        Ok(())
    }

    #[test]
    fn the_mem_available_figure_holds_to_the_number_the_core_read() {
        // The figure and the call's read are one and the same number, at the kB grain the kernel writes
        // it: nothing read around the call enters the check, so no move of MemAvailable can fail a
        // figure that is right.
        let read = 1_887_920 * 1024;
        assert_eq!(held_to_the_kernels_mem_available(read, &read_mem_available(read)), Ok(()));
    }

    #[test]
    fn a_mem_available_figure_off_by_one_kibibyte_is_refused() {
        let read = 1_887_920 * 1024;
        for figure in [read - 1024, read + 1024] {
            assert_eq!(
                held_to_the_kernels_mem_available(figure, &read_mem_available(read)),
                Err(format!("{figure} bytes is not the MemAvailable figure of {read} bytes the core read from /proc/meminfo"))
            );
        }
    }

    #[test]
    fn a_mem_available_figure_of_another_field_is_refused() {
        let read = 1_887_920 * 1024;
        // The report answers one figure per name: a figure carried by any other line of it, at whatever
        // number, is refused by its names before the figure is read.
        let other = vec![("MemFree".to_string(), read)];
        assert_eq!(held_to_the_kernels_mem_available(read, &other), Err("the core asked the kernel for [\"MemFree\"], not [\"MemAvailable\"]".to_string()));
        let neighbours = vec![("MemAvailable".to_string(), read), ("Buffers".to_string(), 9040 * 1024)];
        assert_eq!(
            held_to_the_kernels_mem_available(read, &neighbours),
            Err("the core asked the kernel for [\"MemAvailable\", \"Buffers\"], not [\"MemAvailable\"]".to_string())
        );
    }

    #[test]
    fn the_core_reads_mem_available_once_in_its_call() {
        let read = 1_887_920 * 1024;
        // Once, not not at all and not twice: a second reading of the report is what a band around the
        // call would compare with, and the figure's own call reads its field no second time.
        let twice = vec![("MemAvailable".to_string(), read + 1024), ("MemAvailable".to_string(), read)];
        assert_eq!(
            held_to_the_kernels_mem_available(read, &twice),
            Err("the core asked the kernel for [\"MemAvailable\", \"MemAvailable\"], not [\"MemAvailable\"]".to_string())
        );
        assert_eq!(held_to_the_kernels_mem_available(read, &[]), Err("the core asked the kernel for [], not [\"MemAvailable\"]".to_string()));
    }

    /// A Linux machine's figure is the kernel's own: the number its `MemAvailable` line gave the core in
    /// the very call that made it, noted by the same seam the Mac's test reads its call's answers from.
    /// That number moves at kB grain as any other work takes and gives back memory, so a reading of the
    /// report made around the call races the kernel and fails a figure that is right: none enters the
    /// check.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_reports_its_kernels_mem_available() {
        let figure = available_memory().expect("Linux reports its figure");
        // A test runs on a thread of its own, so these are the call's answers and no other's.
        let answers = KERNEL_ANSWERS.take();
        eprintln!("available_memory() = {figure}, the report answered {answers:?}");
        if let Err(why) = held_to_the_kernels_mem_available(figure, &answers) {
            panic!("{why}");
        }
    }

    /// A Linux machine's total is the number its kernel's `MemTotal` line gave the core in the call that made
    /// it, and more than the kernel counts as available.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_reports_its_kernels_mem_total() {
        let total = total_memory().expect("Linux reports its total");
        assert_eq!(kernel_asked(&KERNEL_ANSWERS.take(), &["MemTotal"]), Ok(vec![total.bytes()]));
        assert_eq!(total, TotalMemory::Machine(total.bytes()));
        assert!(available_memory().expect("Linux reports its figure") < total.bytes(), "{total:?}");
    }

    /// On a phone, the total the platform gives is a plausible one: more than the app may still allocate, and
    /// on an iPhone the app's own limit, below the memory installed. The numbers go to the run's output for
    /// the person reading it.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    #[test]
    fn the_phone_reports_its_total() {
        let total = total_memory();
        let left = available_memory();
        eprintln!("total_memory() = {total:?}, available_memory() = {left:?}");
        let (total, left) = (total.expect("a phone reports its total"), left.expect("a phone reports its figure"));
        assert!(total.bytes() > left && total.bytes() < (1 << 40), "{total:?} with {left} left");
        #[cfg(all(target_os = "ios", not(target_env = "sim")))]
        {
            let installed = sysctl_number(WHOLE_MEMORY).expect("the kernel answers the memory installed");
            assert!(matches!(total, TotalMemory::AppLimit(limit) if limit < installed), "{total:?} of {installed} bytes installed");
            // Two calls, so what the process took or freed between them stands between the answers.
            let (held, also_left) = app_memory().expect("the kernel answers a process of its own memory");
            eprintln!("hw.memsize = {installed}, the app's footprint = {held}, limit_bytes_remaining = {also_left}");
            assert!(also_left.abs_diff(left) < 64 << 20, "task_info says {also_left} are left, and os_proc_available_memory {left}");
        }
        #[cfg(not(all(target_os = "ios", not(target_env = "sim"))))]
        assert!(matches!(total, TotalMemory::Machine(_)), "{total:?}");
    }

    /// What this process holds by the phone's own account of it, which no other app moves.
    #[cfg(any(target_os = "android", all(target_os = "ios", not(target_env = "sim"))))]
    fn held_now() -> u64 {
        #[cfg(target_os = "android")]
        let held = meminfo_figure(std::fs::read_to_string("/proc/self/status"), "RssAnon");
        #[cfg(target_os = "ios")]
        let held = app_memory().map(|(held, _)| held);
        held.expect("the phone says what the process holds")
    }

    /// A phone has back what the app has freed once the allocator is asked for it: in blocks of a small layer,
    /// which Android's allocator keeps, and in blocks of a 1080p one, which an iPhone's keeps as well.
    #[cfg(any(target_os = "android", all(target_os = "ios", not(target_env = "sim"))))]
    #[test]
    fn a_phone_has_back_what_the_app_has_freed() {
        const FREED: usize = 256 << 20;
        for block in [64 << 10, 32 << 20] {
            let before = held_now();
            let blocks: Vec<Vec<u8>> = (0..FREED / block).map(|_| vec![1; block]).collect();
            let full = held_now();
            drop(blocks);
            let (kept, begun) = (held_now(), std::time::Instant::now());
            while held_now() > before + FREED as u64 / 16 {
                assert!(
                    Some(begun.elapsed()) < FREED_MEMORY_SHOWS_WITHIN,
                    "{} bytes held, where {before} were before {FREED} were taken and freed",
                    held_now()
                );
                give_back_freed_memory();
                std::thread::sleep(Duration::from_millis(50));
            }
            eprintln!("blocks of {block}: {before} held before, {full} with them, {kept} as they were freed, {} after {:?}", held_now(), begun.elapsed());
        }
    }

    /// On a phone, the figure the platform gives is a real, plausible one: more than a page and below
    /// the address space a phone has. The numbers go to the run's output for the person reading it.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    #[test]
    fn the_phone_reports_a_figure() {
        let figure = available_memory();
        #[cfg(all(target_os = "ios", not(target_env = "sim")))]
        eprintln!("os_proc_available_memory() = {}", app_memory_left());
        eprintln!("available_memory() = {figure:?}");
        let bytes = figure.expect("a phone reports its figure");
        assert!(bytes > 4096 && bytes < (1 << 40), "{bytes}");
    }
}
