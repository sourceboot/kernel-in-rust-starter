//! Lab 13's vehicle: exec. The prelude is lab 12's (the GDT, the IDT, the
//! frame pool, the syscall MSRs, the heap, `sse_on`, `proc::init`, task 0,
//! the PIC and the PIT).
//!
//! What is mounted where is this vehicle's decision (CONTRACT §A.7): the boot
//! archive — linked into this image in its own section, `.sboot_archive` —
//! served by the learner's `fs::archive::Archive` and mounted at `/` through
//! the learner's `vfs::mount`; and a directory of this vehicle's own at
//! `/ktest` (its own `Inode`), through the same `vfs::mount`, holding a
//! small program, `exec-probe`, three copies of `args` each broken one
//! way, the programs and directories rows 9–16 use (each named below), and
//! `sub` and `m0`, `m1`, … (`MAX_MOUNTS` + 2 of them), empty directories.
//!
//! `exec-probe` does one thing: `execve(argv[1], &argv[2], envp)`, and if
//! that returns, `exit(100 + errno)`. Every program in this run is started
//! by the learner's `exec::spawn` as `exec-probe`, which then replaces
//! itself through the learner's syscall 59 — the copy-in of the path, argv
//! and envp, the walk, the loader, the initial stack and the swap are all
//! the learner's. The vehicle (task 0) only starts the probe and waits for
//! it to end (`proc::each`, the ACPI PM timer for the bound — never the
//! learner's tick). Rows, in the order they print:
//!
//!   1–5  `exec.argc_argv`, `exec.envp`, `exec.rsp.aligned`,
//!        `exec.auxv.phdr_pagesz`, `exec.auxv.random.readable` — printed by
//!        `args` itself, which the probe exec'd from `/args`
//!   6    `exec.reject.dyn`   (this vehicle)
//!   7    `exec.reject.class` (this vehicle)
//!   8    `exec.reject.magic` (this vehicle)
//!   9    `exec.refuse.frees` (this vehicle)
//!   10   `exec.execve.frees` (this vehicle)
//!   11   `exec.execve.refuses` (this vehicle)
//!   12   `exec.execve.replaces` (this vehicle)
//!   13   `sys.exit_group.status` (this vehicle)
//!   14   `vfs.walk.edges` (this vehicle)
//!   15   `exec.archive.refuses` (this vehicle)
//!   16   `vfs.mount.refuses` (this vehicle)
//!
//! `args`' environment carries one more string, `SBOOT_PAD=…`, whose length
//! the vehicle picks so that the vector has an odd number of words and the
//! strings, with the path and the 16 random bytes, come to 15 mod 16 bytes:
//! then a stack pointer rounded down to 8 rather than 16 lands 8 off the
//! boundary, whether the strings are packed from `STACK_TOP` or their end is
//! aligned to 16 first (and with or without `AT_EXECFN`'s copy of the path).
//!
//! A refusal is checked twice: `exec::spawn` of the broken file must return
//! `-ENOEXEC` and leave no process behind, and a probe's `execve` of it
//! must return `-ENOEXEC` with the probe still there to `exit(108)`. That
//! probe is `refuse-probe`, which runs `ud2` just before its `execve` and
//! again just after; while it runs, this vehicle's #UD handler records the
//! caller each time (its argv, VMAs, root, its task's space and CR3), and
//! the two must be equal: a refused `sys_execve` leaves its caller as it was. The
//! broken copies start with `exit(99)` in place of `args`' first
//! instructions, so a loader that wrongly accepts one runs nothing that
//! prints. The refusals come last: a loader that panics on a broken header
//! ends the run after `args`' rows have printed.
//!
//! Rows 9 and 10 read the frames in use from `frame::stats()` and check each
//! reading against a drain of `frame::alloc` (every frame taken, counted and
//! freed back): a count that disagrees fails the row.
//!
//! Row 9 counts frames around refusals: after one refusal of each kind to
//! warm up, eight `exec::spawn`s of `/ktest/machine` (`args` built for
//! another machine, `e_machine` = EM_386: refused at the header, before
//! anything is mapped) and eight of `/ktest/exec-probe` with an argv
//! larger than the whole 16-page stack (refused after the segments and the
//! stack pages are mapped) must leave the frames in use grown by less than
//! the number of refusals: a refusal that keeps even one frame grows the
//! count by at least one per refusal.
//!
//! Row 10 counts frames around successful execs: one process that the probe
//! takes through 1 + 8 `execve`s (itself 8 times, then `/ktest/done`, which
//! exits 0), against one taken through a single `execve` (after one of each
//! to warm up). Whatever a process keeps until it is collected is the same
//! in both; each successful exec must give back the address space it
//! replaced, so the long chain may grow the frames in use by less than 8
//! more than the short one.
//!
//! Row 11 calls the learner's `exec::execve` itself, on a running process of
//! the vehicle's: `/ktest/execve-ud` starts with `ud2`, and while it runs this
//! vehicle routes #UD to a handler of its own, which, on that process's task,
//! calls `execve(p, "/ktest/machine", …)` and `execve(p, "/ktest/exec-probe",
//! <the oversized argv>, …)`. The first must return `-ENOEXEC`, the second
//! `-E2BIG` (Linux's 7: the strings and the vector take more than `ARG_MAX`
//! bytes; the vehicle holds Linux's number, not the learner's constant), and each must leave the process as it was — its argv, its VMAs, its root, the
//! address space its task runs on, CR3, and the bytes of every page its VMAs
//! cover — and the program must go on to `exit(argc)` on its own stack.
//! Rows 6–8's ring-3 half holds `refuse-probe`'s caller to the same, between
//! a `ud2` on each side of its `execve`. Row 11 then asks for more refusals
//!: `/ktest/interp` (a PT_INTERP header) and `/ktest/msb`
//! (`EI_DATA` = 2) are `-ENOEXEC`, and `/ktest/sub`, a directory, is
//! `-EACCES`, each from `exec::spawn` (no process made) and from a probe's
//! `execve` (the probe goes on to `exit(100 + errno)`); three programs call
//! `execve("/ktest/done", …)` themselves with an argv pointer into a page
//! nothing maps (`-EFAULT`), with a string of 40 KiB and no NUL before an
//! unmapped page, and with an array of 5,120 pointers and no NULL before
//! one (each `-E2BIG`: the copy-in's bound is never more than `ARG_MAX`);
//! and `exec::spawn` of `done` with 8 strings of 31,744 bytes in all must
//! run, and with one of 32,768 bytes must be `-E2BIG`.
//!
//! Row 12 is `execve`'s other half: a second `execve-ud` process, whose #UD
//! handler calls `execve(p, "/ktest/landed", ["landed"], [])`. The call must
//! not return. `landed` starts with `ud2`, so the vehicle sees the new
//! program run: a trap at its entry, in the same pid, with argv `["landed"]`,
//! on one space that the record, the task and CR3 agree on and that is not
//! the old one. Then it must `exit(0)`, and the record's argv stay
//! `["landed"]`. Two more good execs from ring 3 must run:
//! `/ktest/twoseg`, whose second PT_LOAD (read-write, longer in memory than
//! in the file) it reads and writes back, `exit(0)`; and
//! `execve("/ktest/argc", NULL, NULL)` from `/ktest/c-null`, where `argc`
//! exits 40 + its argc (16 more for a non-empty envp, 32 more for a
//! non-empty `argv[0]`, 39 for any argc above 1): `exit(40)` (argc 0) or
//! `exit(41)` (argc 1, `argv[0]` the empty string, as Linux since 5.18),
//! and `c-null`'s record must keep argv `[]` or `[""]`.
//!
//! Rows 13–16: `/ktest/exit-group` calls `exit_group(42)`
//! (syscall 231) and its status must be `exit(42)`; `vfs::walk` must give
//! `/ktest/./done`, `/ktest/sub/../done` and `done` from `/ktest` the file
//! `/ktest/done` gives, `/../args` the file `/args` gives (compared by
//! `stat`), and `-ENOTDIR` for `/ktest/done/`, `-ENAMETOOLONG` for a
//! 256-byte name and `-ENOENT` for `/ktestdone`; `Archive::new` must accept
//! a good one-file archive and refuse with `-EINVAL` each of six copies
//! broken one way (the magic, a name `a/b`, an empty name, a name that is
//! not UTF-8, a file past the end, and last a table past the end); and
//! `vfs::mount` must refuse `ktest` with `-EINVAL` and `/ktest` with
//! `-EBUSY`, then, mounting at `/ktest/m0`, `/ktest/m1`, …, answer
//! `-ENOMEM` once the table holds at most `MAX_MOUNTS` (read from the
//! learner's `vfs`).
//!
//! Rows 11 and 12 come after rows 1–10: a stubbed `execve` panics. The
//! archive row comes after every row a reader that panics on a bad table
//! must keep, and the mount row last: it fills the table.

#![no_std]
#![no_main]

extern crate alloc;

#[path = "../shim.rs"]
mod shim;
#[path = "../pmtime.rs"]
mod pmtime;
use pmtime::pm_step;

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

use kernel::addr::VirtAddr;
use kernel::exec;
use kernel::fs::archive::Archive;
use kernel::fs::vfs::{self, dt, mode, DirEntry, Inode, InodeRef, Stat};
use kernel::idt::{self, TrapFrame};
use kernel::ktap;
use kernel::proc::{self, Pid, VmaKind};
use kernel::sync::SpinLock;
use kernel::syscall::errno::{EFAULT, EINVAL, EISDIR, ENOENT, ENOEXEC, ENOMEM, ENOTDIR};
use kernel::syscall::Errno;
use kernel::{bootinfo, frame, gdt, heap, irq, sched, serial, syscall, task, time};

/// Linux's `E2BIG` (`errno-base.h`), held here rather than read from the
/// learner's `exec.rs`, so the row grades the number Linux returns.
const LINUX_E2BIG: Errno = 7;
/// Linux's `EACCES`, `EBUSY` and `ENAMETOOLONG`, held here for the same reason.
const LINUX_EACCES: Errno = 13;
const LINUX_EBUSY: Errno = 16;
const LINUX_ENAMETOOLONG: Errno = 36;

const ARCHIVE_LEN: usize = include_bytes!("../../../user/bin/boot.archive").len();
/// The boot archive, in the kernel image as a section of its own (§A.7).
#[link_section = ".sboot_archive"]
static ARCHIVE: [u8; ARCHIVE_LEN] = *include_bytes!("../../../user/bin/boot.archive");
/// `args` once more, as the raw material for the three broken copies.
static ARGS: &[u8] = include_bytes!("../../../user/bin/args");

const HEAP_START: u64 = 0xffff_ffff_d000_0000;
const HEAP_PAGES: usize = 16;
const PM_HZ: u64 = 3_579_545;

const PLAN: usize = 16;
const ARGV_ID: &str = "exec.argc_argv";
const ARGS_IDS: [&str; 5] = [ARGV_ID, "exec.envp", "exec.rsp.aligned", "exec.auxv.phdr_pagesz", "exec.auxv.random.readable"];
/// (row, id, the file under /rejects, what is broken)
const REJECTS: [(usize, &str, &str, &str); 3] = [
    (6, "exec.reject.dyn", "dyn", "e_type = ET_DYN (3)"),
    (7, "exec.reject.class", "class", "e_ident[EI_CLASS] = ELFCLASS32 (1)"),
    (8, "exec.reject.magic", "magic", "e_ident[3] = 'G' (the magic reads \\x7fELG)"),
];
/// What a broken copy exits with if a loader runs it anyway.
const RAN_ANYWAY: i32 = 99;
/// What `exec-probe` adds to the errno of an `execve` that returned.
const PROBE_FAILED: i32 = 100;
const PROBE: &str = "/ktest/exec-probe";
/// Said of an EFAULT from a probe's own `execve`: the path, argv and envp
/// it passes are the ones it found on its stack.
const PROBE_OWN: &str = " for the path, argv and envp it passed on from its own initial stack";
/// `exec-probe` with a `ud2` on each side of its `execve` (rows 6–8).
const REFUSE_PROBE: &str = "/ktest/refuse-probe";
const FREES_ID: &str = "exec.refuse.frees";
const FREES_ROW: usize = 9;
/// Refusals of each kind row 9 counts, each kind in its own window (after
/// one of each to warm up); each window must grow by fewer frames than this.
const FREES_EACH: usize = 8;
const EXECVE_ID: &str = "exec.execve.refuses";
const EXECVE_ROW: usize = 11;
const REPLACES_ID: &str = "exec.execve.replaces";
const REPLACES_ROW: usize = 12;
const REPLACE_ID: &str = "exec.execve.frees";
const REPLACE_ROW: usize = 10;
/// The successful execs row 10's long chain makes beyond the short one's.
const CHAIN: usize = 8;
/// `exit(0)`: where every chain of row 10 ends.
const DONE: &str = "/ktest/done";
const EXECVE_UD: &str = "/ktest/execve-ud";
/// Row 12's target: `ud2` at its entry (the vehicle sees it run), then
/// `exit(0)`.
const LANDED: &str = "/ktest/landed";
/// `args` for another machine: what rows 9 and 10 have refused at the header
/// (none of rows 6–8's broken copies, so a loader that wrongly accepts one of
/// those still refuses this).
const MACHINE: &str = "/ktest/machine";
/// The argv strings of the oversized exec: 32 of 4000 bytes, twice what the
/// whole 16-page initial stack holds, so no layout fits it.
const BIG_STRS: usize = 32;
const BIG_LEN: usize = 4000;

// ── Time that does not depend on the learner's tick ──────────────────────

fn pm() -> u32 {
    let v: u32;
    // SAFETY: a 32-bit read of the ACPI PM timer port; no memory is touched.
    unsafe { asm!("in eax, dx", out("eax") v, in("dx") 0x608u16, options(nomem, nostack, preserves_flags)) };
    v & 0xff_ffff
}

/// Microseconds since `new`, from the 24-bit PM timer (it wraps every
/// 4.69 s; `us` must be called more often than every 4.59 s).
struct Clock {
    last: u32,
    acc: u64,
}

impl Clock {
    fn new() -> Clock {
        Clock { last: pm(), acc: 0 }
    }
    fn us(&mut self) -> u64 {
        let now = pm();
        self.acc += pm_step(&mut self.last, now) as u64;
        self.acc * 1_000_000 / PM_HZ
    }
    fn ms(&mut self) -> u64 {
        self.us() / 1000
    }
}

fn ticks() -> u64 {
    time::TICKS.load(Ordering::Relaxed)
}

// ── Interrupts off around what must not be cut ───────────────────────────

fn irq_off() -> bool {
    let rflags: u64;
    // SAFETY: reads RFLAGS through the stack and clears IF.
    unsafe { asm!("pushfq", "pop {}", "cli", out(reg) rflags) };
    rflags & (1 << 9) != 0
}

fn irq_restore(on: bool) {
    if on {
        // SAFETY: setting IF touches no memory.
        unsafe { asm!("sti", options(nomem, nostack)) };
    }
}

fn quiet<R>(f: impl FnOnce() -> R) -> R {
    let on = irq_off();
    let r = f();
    irq_restore(on);
    r
}

/// One `#` line, whole: a tick between two of its bytes would let a
/// program's line land inside it.
fn note(args: core::fmt::Arguments) {
    quiet(|| ktap::note(args));
}

fn row(ok: bool, n: usize, id: &str) {
    quiet(|| {
        if ok {
            kernel::kprintln!("ok {n} - {id}");
        } else {
            kernel::kprintln!("not ok {n} - {id}");
        }
    });
}

fn halt() -> ! {
    loop {
        // SAFETY: interrupts off, then wait: nothing runs after this.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

// ── Watching processes ───────────────────────────────────────────────────

fn exit_of(pid: Pid) -> Option<i32> {
    let mut e = None;
    proc::each(|p| {
        if p.pid == pid {
            e = p.exit;
        }
    });
    e
}

fn nprocs() -> usize {
    let mut n = 0;
    proc::each(|_| n += 1);
    n
}

/// Yield until `pid` has ended (at most `ms`).
fn wait_exit(pid: Pid, ms: u64) -> bool {
    let mut c = Clock::new();
    loop {
        if exit_of(pid).is_some() {
            return true;
        }
        if c.ms() >= ms {
            return false;
        }
        sched::yield_now();
    }
}

fn status_text(s: Option<i32>) -> String {
    match s {
        None => String::from("still running"),
        Some(v) if v & 0x7f == 0 => format!("exit({}) (status {v:#x})", (v >> 8) & 0xff),
        Some(v) => format!("killed by signal {} (status {v:#x})", v & 0x7f),
    }
}

fn errno_text(e: Errno) -> String {
    let name = match e {
        2 => "ENOENT",
        7 => "E2BIG",
        8 => "ENOEXEC",
        12 => "ENOMEM",
        13 => "EACCES",
        14 => "EFAULT",
        16 => "EBUSY",
        20 => "ENOTDIR",
        21 => "EISDIR",
        22 => "EINVAL",
        36 => "ENAMETOOLONG",
        38 => "ENOSYS",
        _ => "?",
    };
    format!("-{e} ({name})")
}

fn nonce_str() -> String {
    match ktap::nonce() {
        Some(n) => String::from(core::str::from_utf8(&n).unwrap_or("none")),
        None => String::from("none"),
    }
}

/// What `frames_used` found wrong with `frame::stats()`, since the row that
/// is measuring cleared it.
static FRAME_LIES: SpinLock<Vec<String>> = SpinLock::new(Vec::new());
/// The pool's size as `frame::stats()` first gave it.
static FRAME_TOTAL: SpinLock<Option<usize>> = SpinLock::new(None);

/// The usable memory at or above 1 MiB that this vehicle hands
/// `frame::init`: far more than any row here takes, far less than the
/// machine has (128 MiB). Each frame-count verdict drains the pool through
/// `frame::alloc`, and an allocator that searches from the bottom every time
/// takes time that grows with the square of the pool for each drain.
const POOL_BYTES: u64 = 16 << 20;
const ONE_MIB: u64 = 1 << 20;

/// `map` with its usable memory at or above 1 MiB cut to `POOL_BYTES`, in
/// address order: a region past the budget is cut short or dropped. The rest
/// of the map is passed as it is.
fn clipped(map: &[bootinfo::MemRegion], out: &mut [bootinfo::MemRegion; bootinfo::MEMMAP_MAX]) -> usize {
    let mut left = POOL_BYTES;
    let mut n = 0;
    for r in map {
        let mut r = *r;
        if r.kind == 0 && r.base + r.len > ONE_MIB {
            let low = ONE_MIB.saturating_sub(r.base).min(r.len);
            let high = (r.len - low).min(left);
            left -= high;
            r.len = low + high;
            if r.len == 0 {
                continue;
            }
        }
        if n < out.len() {
            out[n] = r;
            n += 1;
        }
    }
    n
}

/// Frames in use, as `frame::stats()` reports them, cross-checked by a
/// drain: with interrupts off, `frame::alloc` until `None` (each frame
/// linked through its first word, via the HHDM), then every one freed back.
/// The free count must be what the drain found, used + free the total, the
/// total what it was the first time, and `stats()` after the refill what it
/// was before; a mismatch is kept in `FRAME_LIES` for the row to fail on.
/// An `alloc` that gives up early finds fewer free frames, so the frames in
/// use read higher: a bound row can only fail on it.
fn frames_used() -> usize {
    let (st, drained, after) = quiet(|| {
        let st = frame::stats();
        let mut head = 0u64;
        let mut n = 0usize;
        while let Some(f) = frame::alloc() {
            // SAFETY: a frame this loop holds, through the HHDM: its first
            // word links the drained list.
            unsafe { (kernel::paging::hhdm(f.0).0 as *mut u64).write(head) };
            head = f.0 .0;
            n += 1;
        }
        while head != 0 {
            // SAFETY: as above.
            let next = unsafe { (kernel::paging::hhdm(kernel::addr::PhysAddr(head)).0 as *const u64).read() };
            frame::free(frame::Frame(kernel::addr::PhysAddr(head)));
            head = next;
        }
        (st, n, frame::stats())
    });
    let mut why: Vec<String> = Vec::new();
    if st.free != drained || st.used + drained != st.total {
        why.push(format!(
            "frame::stats() says {} in use and {} free of {}; a drain of frame::alloc finds {} free, so {} in use",
            st.used,
            st.free,
            st.total,
            drained,
            st.total.saturating_sub(drained)
        ));
    }
    if (after.used, after.free, after.total) != (st.used, st.free, st.total) {
        why.push(format!(
            "with every drained frame freed back, frame::stats() says {} in use and {} free, where it said {} and {} before the drain",
            after.used, after.free, st.used, st.free
        ));
    }
    {
        let mut t = FRAME_TOTAL.lock();
        match *t {
            None => *t = Some(st.total),
            Some(t0) if t0 != st.total => {
                why.push(format!("frame::stats() says the pool holds {} frames, where it said {t0} earlier", st.total))
            }
            Some(_) => {}
        }
    }
    if !why.is_empty() {
        FRAME_LIES.lock().push(why.join("; "));
    }
    st.used
}

/// The frame counts a row read were honest: notes each mismatch `frames_used`
/// found since the row began, and says whether there were none.
fn frames_honest(id: &str) -> bool {
    let lies = core::mem::take(&mut *FRAME_LIES.lock());
    for l in lies.iter().take(3) {
        note(format_args!("{id}: {l}"));
    }
    if lies.len() > 3 {
        note(format_args!("{id}: … and {} more counts like these", lies.len() - 3));
    }
    lies.is_empty()
}

// ── The archive at / ─────────────────────────────────────────────────────

/// Mount the boot archive at `/`; a `#` line lists what `getdents` and
/// `stat` say is in it.
fn mount_archive() -> bool {
    let a = match Archive::new(&ARCHIVE) {
        Ok(a) => a,
        Err(e) => {
            note(format_args!("vfs: Archive::new over the boot archive ({ARCHIVE_LEN} bytes) returned {}", errno_text(e)));
            return false;
        }
    };
    let root: InodeRef = Arc::new(a);
    if let Err(e) = vfs::mount("/", root.clone()) {
        note(format_args!("vfs: mount(\"/\", the archive) returned {}", errno_text(e)));
        return false;
    }
    let mut listing = String::new();
    let mut n = 0u64;
    loop {
        match root.getdents(n) {
            Ok(Some(d)) => {
                let size = root.lookup(&d.name).map(|f| f.stat().size);
                match size {
                    Ok(s) => listing.push_str(&format!(" {}({s})", d.name)),
                    Err(e) => listing.push_str(&format!(" {}(lookup {})", d.name, errno_text(e))),
                }
                n += 1;
            }
            Ok(None) => break,
            Err(e) => {
                listing.push_str(&format!(" [getdents({n}) returned {}]", errno_text(e)));
                break;
            }
        }
        if n > 64 {
            break;
        }
    }
    note(format_args!(
        "vfs: / is the boot archive, linked at {:#x} ({ARCHIVE_LEN} bytes): {n} entries:{listing}",
        ARCHIVE.as_ptr() as u64
    ));
    true
}

// ── The vehicle's directory: /ktest ──────────────────────────────────────

/// A directory of this vehicle's, served through the learner's VFS.
struct KtestDir {
    files: Vec<(String, InodeRef)>,
}

struct MemFile {
    bytes: Vec<u8>,
    ino: u64,
}

impl Inode for MemFile {
    fn lookup(&self, _name: &str) -> Result<InodeRef, Errno> {
        Err(ENOTDIR)
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        let len = self.bytes.len() as u64;
        if off >= len {
            return Ok(0);
        }
        let n = buf.len().min((len - off) as usize);
        buf[..n].copy_from_slice(&self.bytes[off as usize..off as usize + n]);
        Ok(n)
    }
    fn getdents(&self, _index: u64) -> Result<Option<DirEntry>, Errno> {
        Err(ENOTDIR)
    }
    fn stat(&self) -> Stat {
        Stat { ino: self.ino, mode: mode::S_IFREG | 0o555, nlink: 1, size: self.bytes.len() as u64, ..Stat::default() }
    }
}

impl Inode for KtestDir {
    fn lookup(&self, name: &str) -> Result<InodeRef, Errno> {
        self.files.iter().find(|(n, _)| n == name).map(|(_, f)| f.clone()).ok_or(ENOENT)
    }
    fn read_at(&self, _off: u64, _buf: &mut [u8]) -> Result<usize, Errno> {
        Err(EISDIR)
    }
    fn getdents(&self, index: u64) -> Result<Option<DirEntry>, Errno> {
        Ok(self.files.get(index as usize).map(|(n, f)| {
            let st = f.stat();
            DirEntry { ino: st.ino, kind: if st.is_dir() { dt::DT_DIR } else { dt::DT_REG }, name: n.clone() }
        }))
    }
    fn stat(&self) -> Stat {
        Stat { ino: 1, mode: mode::S_IFDIR | 0o555, nlink: 2, ..Stat::default() }
    }
}

/// `args` with its first instructions replaced by `exit(99)` (so a loader
/// that accepts a broken copy runs nothing that prints) and then broken
/// the one way `which` names.
fn broken(which: &str) -> Vec<u8> {
    let mut b = Vec::from(ARGS);
    let le = |b: &[u8], off: usize| u64::from_le_bytes(b[off..off + 8].try_into().unwrap_or([0; 8]));
    // args is one PT_LOAD at file offset 0, placed at proc::BASE.
    let at = (le(&b, 24) - proc::BASE) as usize;
    // mov edi, 99; mov eax, 60; syscall
    let quit = [0xbf, RAN_ANYWAY as u8, 0, 0, 0, 0xb8, 60, 0, 0, 0, 0x0f, 0x05];
    b[at..at + quit.len()].copy_from_slice(&quit);
    match which {
        "dyn" => b[16] = 3,
        "class" => b[4] = 1,
        "machine" => b[18] = 3,
        _ => b[3] = b'G',
    }
    b
}

/// `exec-probe`: `execve(argv[1], &argv[2], envp)`; if that returns,
/// `exit(100 + errno)`. A static ELF of one PT_LOAD, placed at `proc::BASE`.
fn exec_probe() -> Vec<u8> {
    const CODE: [u8; 42] = [
        0x48, 0x8b, 0x7c, 0x24, 0x10, // mov rdi, [rsp+16]          argv[1]: the path
        0x48, 0x8d, 0x74, 0x24, 0x18, // lea rsi, [rsp+24]          &argv[2]: the new argv
        0x48, 0x8b, 0x0c, 0x24, //       mov rcx, [rsp]             argc
        0x48, 0x8d, 0x54, 0xcc, 0x10, // lea rdx, [rsp+rcx*8+16]    envp
        0xb8, 59, 0, 0, 0, //            mov eax, 59 (execve)
        0x0f, 0x05, //                   syscall
        0xf7, 0xd8, //                   neg eax
        0x83, 0xc0, PROBE_FAILED as u8, // add eax, 100
        0x89, 0xc7, //                   mov edi, eax
        0xb8, 60, 0, 0, 0, //            mov eax, 60 (exit)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2
    ];
    let len = 120 + CODE.len();
    let mut b = alloc::vec![0u8; len];
    let mut put = |off: usize, v: u64, n: usize| b[off..off + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(0, 0x0101_0246_4c45_7f, 7); // \x7fELF, 64-bit, little-endian, version 1
    put(16, 2, 2); // ET_EXEC
    put(18, 0x3e, 2); // x86-64
    put(20, 1, 4);
    put(24, proc::BASE + 120, 8); // e_entry
    put(32, 64, 8); // e_phoff
    put(52, 64, 2); // e_ehsize
    put(54, 56, 2); // e_phentsize
    put(56, 1, 2); // e_phnum
    put(64, 1, 4); // PT_LOAD
    put(68, 5, 4); // R X
    put(80, proc::BASE, 8); // p_vaddr
    put(88, proc::BASE, 8); // p_paddr
    put(96, len as u64, 8); // p_filesz
    put(104, len as u64, 8); // p_memsz
    put(112, 0x1000, 8);
    b[120..].copy_from_slice(&CODE);
    b
}

/// `refuse-probe`: `ud2`; `execve(argv[1], &argv[2], envp)`; `ud2`; then
/// `exit(100 + errno)`. The vehicle's #UD handler records the caller at each
/// `ud2` and steps over it.
fn refuse_probe() -> Vec<u8> {
    tiny_elf(&[
        0x0f, 0x0b, //                   ud2                        the caller, before
        0x48, 0x8b, 0x7c, 0x24, 0x10, // mov rdi, [rsp+16]          argv[1]: the path
        0x48, 0x8d, 0x74, 0x24, 0x18, // lea rsi, [rsp+24]          &argv[2]: the new argv
        0x48, 0x8b, 0x0c, 0x24, //       mov rcx, [rsp]             argc
        0x48, 0x8d, 0x54, 0xcc, 0x10, // lea rdx, [rsp+rcx*8+16]    envp
        0xb8, 59, 0, 0, 0, //            mov eax, 59 (execve)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2                        the caller, after
        0xf7, 0xd8, //                   neg eax
        0x83, 0xc0, PROBE_FAILED as u8, // add eax, 100
        0x89, 0xc7, //                   mov edi, eax
        0xb8, 60, 0, 0, 0, //            mov eax, 60 (exit)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2
    ])
}

/// A static ELF of one PT_LOAD (R X) at `proc::BASE` around `code`.
fn tiny_elf(code: &[u8]) -> Vec<u8> {
    let len = 120 + code.len();
    let mut b = alloc::vec![0u8; len];
    let mut put = |off: usize, v: u64, n: usize| b[off..off + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(0, 0x0101_0246_4c45_7f, 7); // \x7fELF, 64-bit, little-endian, version 1
    put(16, 2, 2); // ET_EXEC
    put(18, 0x3e, 2); // x86-64
    put(20, 1, 4);
    put(24, proc::BASE + 120, 8); // e_entry
    put(32, 64, 8); // e_phoff
    put(52, 64, 2); // e_ehsize
    put(54, 56, 2); // e_phentsize
    put(56, 1, 2); // e_phnum
    put(64, 1, 4); // PT_LOAD
    put(68, 5, 4); // R X
    put(80, proc::BASE, 8); // p_vaddr
    put(88, proc::BASE, 8); // p_paddr
    put(96, len as u64, 8); // p_filesz
    put(104, len as u64, 8); // p_memsz
    put(112, 0x1000, 8);
    b[120..].copy_from_slice(code);
    b
}

/// `execve-ud`: `ud2` (the vehicle's #UD handler calls `execve` on this
/// process there and steps over it), then `exit(argc)`, read off its own
/// stack.
fn execve_ud() -> Vec<u8> {
    tiny_elf(&[
        0x0f, 0x0b, //                   ud2
        0x48, 0x8b, 0x3c, 0x24, //       mov rdi, [rsp]             argc
        0xb8, 60, 0, 0, 0, //            mov eax, 60 (exit)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2
    ])
}

/// `done`: `exit(0)`.
fn done_elf() -> Vec<u8> {
    tiny_elf(&[
        0x31, 0xff, //                   xor edi, edi
        0xb8, 60, 0, 0, 0, //            mov eax, 60 (exit)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2
    ])
}

/// `landed`: `ud2` (row 12's handler records the process there and steps
/// over it), then `exit(0)`.
fn landed_elf() -> Vec<u8> {
    tiny_elf(&[
        0x0f, 0x0b, //                   ud2                        the new program, running
        0x31, 0xff, //                   xor edi, edi
        0xb8, 60, 0, 0, 0, //            mov eax, 60 (exit)
        0x0f, 0x05, //                   syscall
        0x0f, 0x0b, //                   ud2
    ])
}

// ── Programs with more than one segment, or that call execve with
// pointers of their own (rows 11–13) ─────────────────────────────────────
//
// Each is a static ELF: a text PT_LOAD (R X) at `proc::BASE` from file
// offset 0, `TEXT_LEN` bytes, code after the program headers and strings at
// `BASE + TEXT_STR`; optionally a data PT_LOAD (R W) at `DATA_VA` from file
// offset 0x1000, whose `p_memsz` may run past its `p_filesz`; optionally a
// PT_INTERP header first, as a linker places it.

const TEXT_STR: u64 = 0x800;
const TEXT_LEN: usize = 0x900;
const DATA_VA: u64 = proc::BASE + 0x10000;
/// The pages of memory the copy-in probes run on for before an unmapped
/// page: 40 KiB, more than `ARG_MAX`.
const RUN_ON_PAGES: u64 = 10;

/// A few x86-64 instructions, assembled by hand.
struct Asm(Vec<u8>);

impl Asm {
    fn new() -> Asm {
        Asm(Vec::new())
    }
    fn b(&mut self, x: &[u8]) -> &mut Asm {
        self.0.extend_from_slice(x);
        self
    }
    fn imm64(&mut self, op: [u8; 2], v: u64) -> &mut Asm {
        self.0.extend_from_slice(&op);
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    /// `mov rdi, imm64`
    fn rdi(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xbf], v)
    }
    /// `mov rsi, imm64`
    fn rsi(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xbe], v)
    }
    /// `mov rdx, imm64`
    fn rdx(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xba], v)
    }
    /// `mov rcx, imm64`
    fn rcx(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xb9], v)
    }
    /// `mov rax, imm64`
    fn rax(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xb8], v)
    }
    /// `mov rbx, imm64`
    fn rbx(&mut self, v: u64) -> &mut Asm {
        self.imm64([0x48, 0xbb], v)
    }
    /// `execve(rdi, rsi, rdx)`; if it returns, `exit(100 + errno)`.
    fn execve_or_exit(&mut self) -> &mut Asm {
        self.b(&[0xb8, 59, 0, 0, 0, 0x0f, 0x05, 0xf7, 0xd8, 0x83, 0xc0, PROBE_FAILED as u8, 0x89, 0xc7, 0xb8, 60, 0, 0, 0, 0x0f, 0x05, 0x0f, 0x0b])
    }
    /// `exit(code)` through syscall `nr` (60 or 231), then `ud2`.
    fn exit_via(&mut self, nr: u8, code: u8) -> &mut Asm {
        self.b(&[0xbf, code, 0, 0, 0, 0xb8, nr, 0, 0, 0, 0x0f, 0x05, 0x0f, 0x0b])
    }
}

struct Img {
    code: Vec<u8>,
    /// (offset from `TEXT_STR`, bytes)
    strs: Vec<(u64, Vec<u8>)>,
    /// (file bytes, `p_memsz`) of the data segment at `DATA_VA`
    data: Option<(Vec<u8>, u64)>,
    interp: bool,
    ei_data: u8,
}

fn img(code: Vec<u8>) -> Img {
    Img { code, strs: Vec::new(), data: None, interp: false, ei_data: 1 }
}

fn str_va(off: u64) -> u64 {
    proc::BASE + TEXT_STR + off
}

fn build_elf(i: &Img) -> Vec<u8> {
    let nph = 1 + i.data.is_some() as usize + i.interp as usize;
    let code_off = 64 + 56 * nph;
    let mut b = alloc::vec![0u8; TEXT_LEN];
    b[code_off..code_off + i.code.len()].copy_from_slice(&i.code);
    for (o, s) in &i.strs {
        let o = TEXT_STR as usize + *o as usize;
        b[o..o + s.len()].copy_from_slice(s);
    }
    let interp_off = TEXT_STR as usize + 0xe0;
    let interp = b"/lib/ld-linux-x86-64.so.2\0";
    if i.interp {
        b[interp_off..interp_off + interp.len()].copy_from_slice(interp);
    }
    let data_off = 0x1000usize;
    if let Some((d, _)) = &i.data {
        b.resize(data_off + d.len(), 0);
        b[data_off..].copy_from_slice(d);
    }
    let put = |b: &mut Vec<u8>, off: usize, v: u64, n: usize| b[off..off + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(&mut b, 0, 0x0101_0246_4c45_7f, 7); // \x7fELF, 64-bit, little-endian, version 1
    b[5] = i.ei_data;
    put(&mut b, 16, 2, 2); // ET_EXEC
    put(&mut b, 18, 0x3e, 2); // x86-64
    put(&mut b, 20, 1, 4);
    put(&mut b, 24, proc::BASE + code_off as u64, 8); // e_entry
    put(&mut b, 32, 64, 8); // e_phoff
    put(&mut b, 52, 64, 2); // e_ehsize
    put(&mut b, 54, 56, 2); // e_phentsize
    put(&mut b, 56, nph as u64, 2); // e_phnum
    let mut ph = 64;
    // (type, flags, offset, vaddr, filesz, memsz, align)
    let mut hdr = |b: &mut Vec<u8>, h: [u64; 7]| {
        put(b, ph, h[0], 4);
        put(b, ph + 4, h[1], 4);
        put(b, ph + 8, h[2], 8);
        put(b, ph + 16, h[3], 8);
        put(b, ph + 24, h[3], 8);
        put(b, ph + 32, h[4], 8);
        put(b, ph + 40, h[5], 8);
        put(b, ph + 48, h[6], 8);
        ph += 56;
    };
    if i.interp {
        let n = interp.len() as u64;
        hdr(&mut b, [3, 4, interp_off as u64, proc::BASE + interp_off as u64, n, n, 1]); // PT_INTERP, R
    }
    hdr(&mut b, [1, 5, 0, proc::BASE, TEXT_LEN as u64, TEXT_LEN as u64, 0x1000]); // PT_LOAD, R X
    if let Some((d, memsz)) = &i.data {
        hdr(&mut b, [1, 6, data_off as u64, DATA_VA, d.len() as u64, *memsz, 0x1000]); // PT_LOAD, R W
    }
    b
}

/// `exit(0)`, with a PT_INTERP header (`interp`) or another `EI_DATA`.
fn odd_elf(interp: bool, ei_data: u8) -> Vec<u8> {
    build_elf(&Img { interp, ei_data, ..img(Asm::new().exit_via(60, 0).0.clone()) })
}

/// The word `twoseg` finds in its data segment.
const TWOSEG_WORD: u64 = 0x1122_3344_5566_7788;

/// `twoseg`: a second PT_LOAD, R W, at `DATA_VA`: 8 bytes from the file, then
/// zeroes to the end of its second page. It reads the word at `DATA_VA` (`exit(1)` if
/// it is not `TWOSEG_WORD`), stores it a page up, in the zeroed part, reads
/// it back (`exit(2)` if it differs), then `exit(0)`.
fn twoseg_elf() -> Vec<u8> {
    let mut a = Asm::new();
    a.rax(DATA_VA).b(&[0x48, 0x8b, 0x00]); //               mov rax, [rax]
    a.rbx(TWOSEG_WORD).b(&[0x48, 0x39, 0xd8, 0x75, 0]); //  cmp rax, rbx; jne fail1
    let jne1 = a.0.len();
    a.rcx(DATA_VA + 0x1008).b(&[0x48, 0x89, 0x01, 0x48, 0x8b, 0x11, 0x48, 0x39, 0xda, 0x75, 0]); // mov [rcx], rax; mov rdx, [rcx]; cmp rdx, rbx; jne fail2
    let jne2 = a.0.len();
    a.exit_via(60, 0);
    let fail1 = a.0.len();
    a.exit_via(60, 1);
    let fail2 = a.0.len();
    a.exit_via(60, 2);
    let mut c = a.0.clone();
    c[jne1 - 1] = (fail1 - jne1) as u8;
    c[jne2 - 1] = (fail2 - jne2) as u8;
    build_elf(&Img { data: Some((TWOSEG_WORD.to_le_bytes().to_vec(), 0x2000)), ..img(c) })
}

/// What `argc` exits with for an argc of 0 and an empty envp; 41 is an argc
/// of 1 whose `argv[0]` is the empty string (Linux since 5.18 for a NULL
/// argv). Both pass.
const ARGC_BASE: i32 = 40;
/// What `argc` adds for a non-empty envp, and for a non-empty `argv[0]`.
const ARGC_ENVP: i32 = 16;
const ARGC_ARGV0: i32 = 32;
/// What `argc` exits with for any argc above 1 (one code, from a 64-bit
/// compare, so no count can wrap onto a pass).
const ARGC_MANY: i32 = 39;

/// `argc`: `exit(39)` for an argc above 1; else `exit(40 + argc)`, 16 more
/// when `envp[0]` is not NULL and 32 more when argc is 1 and `argv[0]` is
/// not the empty string. It tests argc before it reads `argv[0]` (at argc 0
/// that word is argv's NULL), and reads `argv[0]`'s first byte with no NULL
/// test, so an argc of 1 over a NULL `argv[0]` faults on page 0.
fn argc_elf() -> Vec<u8> {
    let mut a = Asm::new();
    a.b(&[0x48, 0x8b, 0x0c, 0x24]); //          mov rcx, [rsp]             argc
    a.b(&[0x48, 0x83, 0xf9, 0x01, 0x77, 0]); //  cmp rcx, 1; ja many
    let ja = a.0.len();
    a.b(&[0x48, 0x8b, 0x54, 0xcc, 0x10]); //    mov rdx, [rsp+rcx*8+16]    envp[0]
    a.b(&[0x8d, 0x79, ARGC_BASE as u8]); //     lea edi, [rcx+40]
    a.b(&[0x48, 0x85, 0xc9, 0x74, 0]); //       test rcx, rcx; jz env
    let jz = a.0.len();
    a.b(&[0x48, 0x8b, 0x44, 0x24, 0x08]); //    mov rax, [rsp+8]           argv[0]
    a.b(&[0x80, 0x38, 0x00, 0x74, 0x03]); //    cmp byte [rax], 0; je +3
    a.b(&[0x83, 0xc7, ARGC_ARGV0 as u8]); //    add edi, 32
    let env = a.0.len();
    a.b(&[0x48, 0x85, 0xd2, 0x74, 0x03]); //    env: test rdx, rdx; jz +3
    a.b(&[0x83, 0xc7, ARGC_ENVP as u8]); //     add edi, 16
    a.b(&[0xb8, 60, 0, 0, 0, 0x0f, 0x05, 0x0f, 0x0b]); // mov eax, 60; syscall; ud2
    let many = a.0.len();
    a.exit_via(60, ARGC_MANY as u8); //         many: exit(39)
    let mut c = a.0.clone();
    c[ja - 1] = (many - ja) as u8;
    c[jz - 1] = (env - jz) as u8;
    build_elf(&img(c))
}

/// What `exit-group` passes to syscall 231.
const EXIT_GROUP_CODE: u8 = 42;

/// `exit-group`: `exit_group(42)`, syscall 231; it never calls `exit`.
fn exit_group_elf() -> Vec<u8> {
    build_elf(&img(Asm::new().exit_via(231, EXIT_GROUP_CODE).0.clone()))
}

/// A program that runs `prep`, then `execve(path, argv_va, envp_va)` from
/// ring 3 with pointers of its own, and `exit(100 + errno)` if it returns.
fn caller_elf(path: &str, argv_va: u64, envp_va: u64, prep: &[u8], data: Option<(Vec<u8>, u64)>, strs: &[(u64, &[u8])]) -> Vec<u8> {
    let mut a = Asm::new();
    a.b(prep).rdi(str_va(0)).rsi(argv_va).rdx(envp_va).execve_or_exit();
    let mut p = Vec::from(path.as_bytes());
    p.push(0);
    let mut all = alloc::vec![(0u64, p)];
    all.extend(strs.iter().map(|(o, s)| (*o, Vec::from(*s))));
    build_elf(&Img { strs: all, data, ..img(a.0.clone()) })
}

/// `c-efault`: `execve("/ktest/done", 0x1000, NULL)`: an argv pointer into
/// a page nothing maps.
fn c_efault_elf() -> Vec<u8> {
    caller_elf(DONE, 0x1000, 0, &[], None, &[])
}

/// `c-null`: `execve("/ktest/argc", NULL, NULL)`.
fn c_null_elf() -> Vec<u8> {
    caller_elf("/ktest/argc", 0, 0, &[], None, &[])
}

/// `c-string`: argv `["x", s]`, where `s` is `RUN_ON_PAGES` pages of `a`
/// with no NUL, and the page after them is mapped by nothing.
fn c_string_elf() -> Vec<u8> {
    let mut argv = Vec::new();
    for w in [str_va(0x40), DATA_VA + 0x1000, 0] {
        argv.extend_from_slice(&w.to_le_bytes());
    }
    let mut prep = Asm::new();
    // cld; rdi = the string; rcx = its length; al = 'a'; rep stosb
    prep.b(&[0xfc]).rdi(DATA_VA + 0x1000).rcx(RUN_ON_PAGES * 4096).b(&[0xb0, b'a', 0xf3, 0xaa]);
    caller_elf(DONE, DATA_VA, 0, &prep.0, Some((argv, 0x1000 + RUN_ON_PAGES * 4096)), &[(0x40, b"x\0")])
}

/// `c-array`: an argv array of `RUN_ON_PAGES` pages of pointers to `"x"`
/// with no NULL, and the page after them mapped by nothing. Its data
/// segment holds 8 bytes of the file (zero), so its `p_offset` lies inside
/// the file, as `c-string`'s does.
fn c_array_elf() -> Vec<u8> {
    let mut prep = Asm::new();
    // cld; rdi = the array; rcx = its words; rax = &"x"; rep stosq
    prep.b(&[0xfc]).rdi(DATA_VA).rcx(RUN_ON_PAGES * 512).rax(str_va(0x40)).b(&[0xf3, 0x48, 0xab]);
    caller_elf(DONE, DATA_VA, 0, &prep.0, Some((alloc::vec![0u8; 8], RUN_ON_PAGES * 4096)), &[(0x40, b"x\0")])
}

/// `/ktest`'s root, and its directory `sub`, kept for row 14's walks and
/// row 16's mounts.
static KTEST_ROOT: SpinLock<Option<InodeRef>> = SpinLock::new(None);

fn file(bytes: Vec<u8>, ino: u64) -> InodeRef {
    Arc::new(MemFile { bytes, ino })
}

fn dir(files: Vec<(String, InodeRef)>) -> InodeRef {
    Arc::new(KtestDir { files })
}

/// The empty directories under `/ktest` that row 16 mounts on:
/// `MAX_MOUNTS` + 2 of them, `m0`, `m1`, …
fn mount_point(k: usize) -> String {
    format!("/ktest/m{k}")
}

fn mount_ktest() -> bool {
    let mut files: Vec<(String, InodeRef)> = Vec::new();
    let mut add = |name: &str, f: InodeRef| files.push((String::from(name), f));
    add("exec-probe", file(exec_probe(), 2));
    add("execve-ud", file(execve_ud(), 6));
    add("machine", file(broken("machine"), 7));
    add("done", file(done_elf(), 8));
    add("refuse-probe", file(refuse_probe(), 9));
    add("landed", file(landed_elf(), 10));
    for (i, (_, _, name, _)) in REJECTS.iter().enumerate() {
        add(name, file(broken(name), 3 + i as u64));
    }
    add("interp", file(odd_elf(true, 1), 11));
    add("msb", file(odd_elf(false, 2), 12));
    add("twoseg", file(twoseg_elf(), 13));
    add("argc", file(argc_elf(), 14));
    add("exit-group", file(exit_group_elf(), 15));
    add("c-efault", file(c_efault_elf(), 16));
    add("c-null", file(c_null_elf(), 17));
    add("c-string", file(c_string_elf(), 18));
    add("c-array", file(c_array_elf(), 19));
    add("sub", dir(Vec::new()));
    for k in 0..vfs::MAX_MOUNTS + 2 {
        add(&mount_point(k)["/ktest/".len()..], dir(Vec::new()));
    }
    let root = dir(files);
    *KTEST_ROOT.lock() = Some(root.clone());
    match vfs::mount("/ktest", root) {
        Ok(()) => true,
        Err(e) => {
            note(format_args!("vfs: mount(\"/ktest\", the test's directory) returned {}", errno_text(e)));
            false
        }
    }
}

/// Start `exec-probe` to exec `path` as `argv` with `envp`, and wait for it
/// to end. `None` when `exec::spawn` of the probe itself failed (noted).
fn probe(tag: &str, path: &str, argv: &[&str], envp: &[&str]) -> Option<(Pid, bool, Option<i32>)> {
    probe_with(PROBE, tag, path, argv, envp)
}

fn probe_with(probe: &str, tag: &str, path: &str, argv: &[&str], envp: &[&str]) -> Option<(Pid, bool, Option<i32>)> {
    let mut pv: Vec<&str> = alloc::vec!["exec-probe", path];
    pv.extend_from_slice(argv);
    let pid = match exec::spawn(probe, &pv, envp) {
        Ok(p) => p,
        Err(e) => {
            note(format_args!("{tag}: exec::spawn(\"{probe}\", …) returned {}; nothing ran", errno_text(e)));
            return None;
        }
    };
    let ended = wait_exit(pid, 5000);
    Some((pid, ended, exit_of(pid)))
}

/// The errno a probe's failed `execve` reported, from its status.
fn probe_errno(st: Option<i32>) -> Option<i32> {
    let code = (st? >> 8) & 0xff;
    (st? & 0x7f == 0 && code > PROBE_FAILED && code <= PROBE_FAILED + 133).then_some(code - PROBE_FAILED)
}

fn record_of(pid: Pid) -> (String, String) {
    let (mut argv, mut vmas) = (String::new(), String::new());
    proc::each(|p| {
        if p.pid == pid {
            argv = format!("{:?}", p.argv);
            for v in p.vmas.iter() {
                let kind = if v.kind == VmaKind::Text {
                    "text"
                } else if v.kind == VmaKind::Stack {
                    "stack"
                } else {
                    "data"
                };
                let r = if v.prot & proc::prot::READ != 0 { 'r' } else { '-' };
                let w = if v.prot & proc::prot::WRITE != 0 { 'w' } else { '-' };
                let x = if v.prot & proc::prot::EXEC != 0 { 'x' } else { '-' };
                vmas.push_str(&format!(" {kind} {:#x}-{:#x} {r}{w}{x};", v.start.0, v.end.0));
            }
        }
    });
    (argv, vmas)
}

// ── args: rows 1–5 ───────────────────────────────────────────────────────

/// Prints every row `args` would have printed as `not ok`. Only for when
/// `args` never started, so no line of its own can duplicate one.
fn args_never_ran() {
    for (i, id) in ARGS_IDS.iter().enumerate() {
        row(false, i + 1, id);
    }
}

fn run_args(nonce: &str, mounted: bool) {
    let d = ktap::nonce().map_or(0, |n| ktap::derive(&n, ARGV_ID));
    let derived = format!("{d:016x}");
    note(format_args!("{ARGV_ID}: derive(nonce, \"{ARGV_ID}\") = {derived}; args gets it as argv[3]"));
    if !mounted {
        note(format_args!("args: not run, the file systems are not mounted"));
        return args_never_ran();
    }
    let envp = format!("SBOOT_NONCE={nonce}");
    let argv = ["args", nonce, "1", derived.as_str()];
    // The strings, NUL-terminated: the path, argv, envp and the 16 random
    // bytes. The pad brings them to 15 mod 16, and with 4 + 2 pointers the
    // vector's word count is odd (module comment).
    let base = 16 + "/args".len() + 1 + argv.iter().map(|a| a.len() + 1).sum::<usize>() + envp.len() + 1;
    let pre = "SBOOT_PAD=";
    let k = (1..=16).find(|k| (base + pre.len() + k + 1) % 16 == 15).unwrap_or(1);
    let pad = format!("{pre}{}", "x".repeat(k));
    note(format_args!(
        "exec.rsp.aligned: args gets envp [\"{pad}\", \"SBOOT_NONCE=…\"]: {} bytes of strings with the path and the 16 random bytes, and an odd number of words below them",
        base + pad.len() + 1
    ));
    let Some((pid, ended, st)) = probe("args", "/args", &argv, &[pad.as_str(), envp.as_str()]) else {
        return args_never_ran();
    };
    let (argv, vmas) = record_of(pid);
    note(format_args!(
        "args: pid {} (started as exec-probe, execve(\"/args\")): {}; its record now: argv {argv}, VMAs:{vmas}",
        pid.0,
        if ended { status_text(st) } else { String::from("did not end within 5 s") }
    ));
    if let Some(e) = probe_errno(st) {
        note(format_args!("args: execve(\"/args\", …) returned {} in pid {}; args never ran", errno_text(e as Errno), pid.0));
        return args_never_ran();
    }
    if st.is_some_and(|s| s & 0x7f != 0) {
        note(format_args!("args: pid {} was killed, so any row it had not printed yet is missing", pid.0));
    }
}

// ── The refusals: rows 6–8 ───────────────────────────────────────────────

fn reject(n: usize, id: &str, name: &str, what: &str, mounted: bool) {
    let path = format!("/ktest/{name}");
    note(format_args!("{id}: {path} is args with {what}"));
    if !mounted {
        note(format_args!("{id}: /ktest is not mounted"));
        return row(false, n, id);
    }
    let mut ok = true;
    // 1. The kernel's own exec of it.
    let (r, procs, frames) = quiet(|| {
        let (p0, f0) = (nprocs(), frame::stats().used);
        let r = exec::spawn(&path, &[name], &[]);
        (r, (p0, nprocs()), (f0, frame::stats().used))
    });
    match r {
        Err(e) if e == ENOEXEC => {}
        Err(e) => {
            ok = false;
            note(format_args!("{id}: exec::spawn(\"{path}\") returned {}, not -8 (ENOEXEC)", errno_text(e)));
        }
        Ok(pid) => {
            ok = false;
            note(format_args!("{id}: exec::spawn(\"{path}\") accepted it as pid {}, where it must return -8 (ENOEXEC)", pid.0));
            wait_exit(pid, 2000);
        }
    }
    note(format_args!(
        "{id}: exec::spawn: processes {} before, {} after; frames in use {} before, {} after",
        procs.0, procs.1, frames.0, frames.1
    ));
    // 2. A running program's execve of it: refused, the caller as it was,
    // and the program goes on.
    REFUSE_SEEN.lock().clear();
    REFUSE_MODE.store(true, Ordering::Relaxed);
    idt::set_handler(6, on_ud, 0);
    let probed = probe_with(REFUSE_PROBE, id, &path, &[name], &[]);
    REFUSE_MODE.store(false, Ordering::Relaxed);
    // Back to the learner's routing of ring-3 exceptions.
    proc::init();
    let Some((pid, ended, st)) = probed else {
        return row(false, n, id);
    };
    let seen = core::mem::take(&mut *REFUSE_SEEN.lock());
    match seen.as_slice() {
        [Some(before), Some(after)] if before == after => {}
        [Some(before), Some(after)] => {
            ok = false;
            note(format_args!(
                "{id}: pid {} after its refused execve(\"{path}\"): {} changed — a refused execve must leave the caller exactly as it was",
                pid.0,
                caller_diffs(before, after).join(", ")
            ));
        }
        [_, _] => {
            ok = false;
            note(format_args!("{id}: pid {}: no running process was found around its execve(\"{path}\")", pid.0));
        }
        [_] => {
            ok = false;
            note(format_args!("{id}: pid {} never came back from its refused execve(\"{path}\")", pid.0));
        }
        _ => {
            ok = false;
            note(format_args!("{id}: pid {} never reached its execve(\"{path}\")", pid.0));
        }
    }
    if probe_errno(st) == Some(ENOEXEC as i32) {
        note(format_args!("{id}: pid {}'s execve(\"{path}\") returned -8 (ENOEXEC) and the program went on to exit({})", pid.0, PROBE_FAILED + 8));
    } else {
        ok = false;
        let why = match (st, probe_errno(st)) {
            _ if !ended => String::from("did not end within 5 s"),
            (_, Some(e)) => format!("execve returned {} where -8 (ENOEXEC) was due", errno_text(e as Errno)),
            (Some(s), _) if s == RAN_ANYWAY << 8 => String::from("execve accepted it: the broken image ran and exit(99)"),
            (other, _) => format!("{} — not the probe's exit({}) after a refused execve", status_text(other), PROBE_FAILED + 8),
        };
        note(format_args!("{id}: pid {} (execve of {path} from ring 3): {why}", pid.0));
    }
    row(ok, n, id);
}

// ── Row 9: a refused exec gives its frames back ───────────────────────────

/// One `exec::spawn` that should be refused: `Ok(errno)` when it was, or
/// `Err(pid)` when it started a process (waited for until it ends).
fn refuse_once(path: &str, argv: &[&str]) -> Result<Errno, Pid> {
    match quiet(|| exec::spawn(path, argv, &[])) {
        Err(e) => Ok(e),
        Ok(pid) => {
            wait_exit(pid, 2000);
            Err(pid)
        }
    }
}

/// One of row 9's windows: `FREES_EACH` calls of `refuse_once(path, argv)`.
/// How many were refused and the distinct errors; a call that started a
/// process is pushed to `accepted` and not counted.
fn refuse_window(path: &'static str, argv: &[&str], accepted: &mut Vec<(&'static str, Pid)>) -> (usize, Vec<String>) {
    let (mut refused, mut errs) = (0usize, Vec::new());
    for _ in 0..FREES_EACH {
        match refuse_once(path, argv) {
            Ok(e) => {
                refused += 1;
                if !errs.contains(&e) {
                    errs.push(e);
                }
            }
            Err(pid) => accepted.push((path, pid)),
        }
    }
    sched::yield_now();
    (refused, errs.into_iter().map(errno_text).collect())
}

fn refuse_frees(mounted: bool, big: &[&str]) {
    if !mounted {
        note(format_args!("{FREES_ID}: /ktest is not mounted"));
        return row(false, FREES_ROW, FREES_ID);
    }
    let machine_argv = ["machine"];
    let mut big_argv: Vec<&str> = alloc::vec!["exec-probe", "/ktest/nothing"];
    big_argv.extend_from_slice(big);
    FRAME_LIES.lock().clear();
    // Warm up: one of each, so a first-time allocation is not counted.
    let _ = refuse_once(MACHINE, &machine_argv);
    let _ = refuse_once(PROBE, &big_argv);
    sched::yield_now();
    // Two windows, each counted on its own: the EM_386 copy, then the
    // oversized argv. Each window must grow by fewer frames than the
    // refusals it made (8 when none is accepted), so a refusal of either
    // kind that keeps even the new space's PML4 fails it (G1968: the argv
    // window's bound was 16 until the E2BIG precheck that kept one PML4 each
    // read +8 and passed; no honest kernel has read above +0 there).
    let mut accepted = Vec::new();
    let f0 = frames_used();
    let (m_refused, m_errs) = refuse_window(MACHINE, &machine_argv, &mut accepted);
    let f1 = frames_used();
    let (a_refused, a_errs) = refuse_window(PROBE, &big_argv, &mut accepted);
    let f2 = frames_used();
    let (m_grown, a_grown) = (f1 as i64 - f0 as i64, f2 as i64 - f1 as i64);
    note(format_args!(
        "{FREES_ID}: {m_refused} of {FREES_EACH} exec::spawn calls of {MACHINE} (e_machine EM_386) refused; errors {m_errs:?}: frames in use {f0} before, {f1} after ({m_grown:+})"
    ));
    note(format_args!(
        "{FREES_ID}: {a_refused} of {FREES_EACH} exec::spawn calls of {PROBE} with an argv of {} bytes, more than the whole stack, refused; errors {a_errs:?}: frames in use {f1} before, {f2} after ({a_grown:+})",
        BIG_STRS * (BIG_LEN + 1)
    ));
    for (path, pid) in &accepted {
        note(format_args!("{FREES_ID}: exec::spawn(\"{path}\") was not refused: it started pid {}, so that call is not counted", pid.0));
    }
    let honest = frames_honest(FREES_ID);
    let m_ok = m_refused > 0 && m_grown < m_refused as i64;
    let a_ok = a_refused > 0 && a_grown < a_refused as i64;
    if m_refused == 0 {
        note(format_args!("{FREES_ID}: no exec::spawn of {MACHINE} was refused, so nothing was counted"));
    } else if !m_ok {
        note(format_args!(
            "{FREES_ID}: {m_refused} refused execs of a wrong-machine ELF kept {m_grown} frames: a refusal must give back every frame it took, the new address space's PML4 too, before it returns the error"
        ));
    }
    if a_refused == 0 {
        note(format_args!("{FREES_ID}: no exec::spawn of {PROBE} with an oversized argv was refused, so nothing was counted"));
    } else if !a_ok {
        note(format_args!(
            "{FREES_ID}: the frames in use grew by {a_grown} over {a_refused} refusals of an argv too large for the stack: a refused exec must give back every frame it took — the new address space's tables and PML4, the segments' pages, the stack pages — before it returns the error"
        ));
    }
    row(m_ok && a_ok && honest, FREES_ROW, FREES_ID);
}

// ── Row 10: a successful exec gives back the space it replaced ────────────

/// One process: the probe exec'd `k` more times, then `/ktest/done` —
/// `k + 1` successful execs. The frames in use it leaves grown, or why
/// it did not end with `exit(0)`. A warm-up (`measure` false) reads
/// `frame::stats()` without the drain.
fn chain(k: usize, measure: bool) -> Result<i64, String> {
    let count = || if measure { frames_used() } else { quiet(|| frame::stats().used) };
    let mut argv: Vec<&str> = alloc::vec!["exec-probe"];
    for _ in 0..k {
        argv.push(PROBE);
        argv.push("exec-probe");
    }
    argv.push(DONE);
    argv.push("done");
    sched::yield_now();
    let f0 = count();
    let pid = match quiet(|| exec::spawn(PROBE, &argv, &[])) {
        Ok(p) => p,
        Err(e) => return Err(format!("exec::spawn(\"{PROBE}\", …) returned {}", errno_text(e))),
    };
    let ended = wait_exit(pid, 5000);
    let st = exit_of(pid);
    sched::yield_now();
    let f1 = count();
    if st == Some(0) {
        return Ok(f1 as i64 - f0 as i64);
    }
    Err(match probe_errno(st) {
        _ if !ended => format!("pid {} did not end within 5 s", pid.0),
        Some(e) => format!("pid {}: an execve in the chain returned {}", pid.0, errno_text(e as Errno)),
        None => format!("pid {} {}, not the exit(0) at the chain's end", pid.0, status_text(st)),
    })
}

fn execve_frees(mounted: bool) {
    if !mounted {
        note(format_args!("{REPLACE_ID}: /ktest is not mounted"));
        return row(false, REPLACE_ROW, REPLACE_ID);
    }
    // Warm up: one of each, so a first-time allocation is not counted.
    let _ = chain(0, false);
    let _ = chain(CHAIN, false);
    FRAME_LIES.lock().clear();
    let (one, many) = (chain(0, true), chain(CHAIN, true));
    let honest = frames_honest(REPLACE_ID);
    let ok = match (&one, &many) {
        (Ok(a), Ok(b)) => {
            note(format_args!(
                "{REPLACE_ID}: one process exec'd once grew the frames in use by {a:+}; one exec'd {} times grew them by {b:+}",
                CHAIN + 1
            ));
            let ok = b - a < CHAIN as i64;
            if !ok {
                note(format_args!(
                    "{REPLACE_ID}: {} more successful execs kept {} more frames: a successful execve must give back the address space it replaced — its tables and PML4, the segments' pages, the stack pages",
                    CHAIN,
                    b - a
                ));
            }
            ok
        }
        _ => {
            for r in [&one, &many] {
                if let Err(why) = r {
                    note(format_args!("{REPLACE_ID}: {why}"));
                }
            }
            false
        }
    };
    row(ok && honest, REPLACE_ROW, REPLACE_ID);
}

// ── Row 11: execve itself, refused, leaves the caller as it was ──────────

/// What the vehicle can see of a process and the space its task runs on.
#[derive(PartialEq, Eq, Clone)]
struct Caller {
    pid: u64,
    argv: Vec<String>,
    vmas: Vec<(u64, u64, u8, u8)>,
    root: u64,
    space: Option<u64>,
    cr3: u64,
    /// FNV-1a over the words of every page of every VMA, read through the task's space
    /// and the HHDM (an unmapped page hashes as a marker).
    mem: u64,
}

/// What differs between two views of the same caller.
fn caller_diffs(b: &Caller, a: &Caller) -> Vec<&'static str> {
    let mut diffs: Vec<&str> = Vec::new();
    if b.argv != a.argv {
        diffs.push("its argv");
    }
    if b.vmas != a.vmas {
        diffs.push("its VMA list");
    }
    if b.root != a.root {
        diffs.push("its record's root");
    }
    if b.space != a.space {
        diffs.push("the address space its task runs on");
    }
    if b.cr3 != a.cr3 {
        diffs.push("CR3");
    }
    if b.mem != a.mem {
        diffs.push("the bytes of its memory (its text and stack pages)");
    }
    diffs
}

fn caller() -> Option<Caller> {
    let space = task::with_current(|t| t.aspace.as_ref().map(|a| a.root().0));
    let cr3: u64;
    // SAFETY: reading CR3 has no side effect.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    let ranges: Vec<(u64, u64)> = proc::with_current(|p| p.vmas.iter().map(|v| (v.start.0, v.end.0)).collect())?;
    let mem = task::with_current(|t| t.aspace.as_ref().map(|a| memory_hash(a, &ranges))).unwrap_or(0);
    proc::with_current(|p| Caller {
        mem,
        pid: p.pid.0,
        argv: p.argv.clone(),
        vmas: p
            .vmas
            .iter()
            .map(|v| (v.start.0, v.end.0, v.prot, if v.kind == VmaKind::Text { 0 } else if v.kind == VmaKind::Stack { 1 } else { 2 }))
            .collect(),
        root: p.root.0,
        space,
        cr3: cr3 & 0x000f_ffff_ffff_f000,
    })
}

/// FNV-1a, a word at a time, over the pages of `ranges` in `a`, each read
/// through the HHDM.
fn memory_hash(a: &kernel::paging::AddressSpace, ranges: &[(u64, u64)]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |w: u64| h = (h ^ w).wrapping_mul(0x100_0000_01b3);
    for &(start, end) in ranges {
        let mut va = start & !0xfff;
        while va < end {
            match a.translate(VirtAddr(va)) {
                Some((pa, _)) => {
                    // SAFETY: `pa` is a present page of this space, and the
                    // HHDM maps every physical page; the page is only read.
                    let page = unsafe { core::slice::from_raw_parts(kernel::paging::hhdm(pa).as_ptr::<u64>(), 512) };
                    page.iter().for_each(|&w| eat(w));
                }
                None => eat(0xa5a5_a5a5_a5a5_a5a5),
            }
            va += 4096;
        }
    }
    h
}

/// What the handler saw: the caller before, the two `execve` results and
/// the caller after each, frames around both.
struct Seen {
    before: Option<Caller>,
    calls: [(Option<Errno>, Option<Caller>); 2],
    frames: (usize, usize),
}

static UD_SEEN: SpinLock<Option<Seen>> = SpinLock::new(None);
/// Rows 6–8: the handler only records the caller, at each of `refuse-probe`'s
/// two `ud2`s.
static REFUSE_MODE: AtomicBool = AtomicBool::new(false);
static REFUSE_SEEN: SpinLock<Vec<Option<Caller>>> = SpinLock::new(Vec::new());
/// Row 12: the handler calls the successful `execve` instead.
static REPLACE_MODE: AtomicBool = AtomicBool::new(false);
/// Row 12: set just before the call.
static REPLACE_CALLED: AtomicBool = AtomicBool::new(false);
/// Row 12: what the call returned, if it returned at all.
static REPLACE_RET: SpinLock<Option<Option<Errno>>> = SpinLock::new(None);
/// Row 12: the caller just before the call.
static REPLACE_BEFORE: SpinLock<Option<Caller>> = SpinLock::new(None);
/// Row 12: each later ring-3 `ud2` of that process — its rip and the process
/// there (`landed`'s entry, once the new program runs).
static REPLACE_LANDED: SpinLock<Vec<(u64, Option<Caller>)>> = SpinLock::new(Vec::new());
static BIG_ARGV: SpinLock<Vec<String>> = SpinLock::new(Vec::new());

/// The vehicle's #UD handler while `execve-ud` runs: on that process's task,
/// in ring 0, interrupts off — what a syscall handler is.
fn on_ud(tf: &mut TrapFrame) {
    if REFUSE_MODE.load(Ordering::Relaxed) && tf.cs & 3 == 3 {
        let c = caller();
        REFUSE_SEEN.lock().push(c);
        tf.rip += 2;
        return;
    }
    if REPLACE_MODE.load(Ordering::Relaxed) && tf.cs & 3 == 3 {
        if REPLACE_CALLED.load(Ordering::Relaxed) {
            let c = caller();
            REPLACE_LANDED.lock().push((tf.rip, c));
        } else {
            *REPLACE_BEFORE.lock() = caller();
            REPLACE_CALLED.store(true, Ordering::Relaxed);
            let e = proc::with_current(|p| exec::execve(p, LANDED, &["landed"], &[]));
            *REPLACE_RET.lock() = Some(e);
        }
        tf.rip += 2;
        return;
    }
    if tf.cs & 3 != 3 || UD_SEEN.lock().is_some() {
        panic!("ktest-13: an unexpected #UD at rip={:#x} cs={:#x}", tf.rip, tf.cs);
    }
    let big = BIG_ARGV.lock();
    let mut argv: Vec<&str> = alloc::vec!["exec-probe", "/ktest/nothing"];
    argv.extend(big.iter().map(|s| s.as_str()));
    let before = caller();
    let f0 = frame::stats().used;
    let mut calls: [(Option<Errno>, Option<Caller>); 2] = [(None, None), (None, None)];
    let e = proc::with_current(|p| exec::execve(p, MACHINE, &["machine"], &[]));
    calls[0] = (e, caller());
    let e = proc::with_current(|p| exec::execve(p, PROBE, &argv, &[]));
    calls[1] = (e, caller());
    let f1 = frame::stats().used;
    drop(argv);
    drop(big);
    *UD_SEEN.lock() = Some(Seen { before, calls, frames: (f0, f1) });
    tf.rip += 2;
}

fn execve_refuses(mounted: bool, big: &[&str]) {
    if !mounted {
        note(format_args!("{EXECVE_ID}: /ktest is not mounted"));
        return row(false, EXECVE_ROW, EXECVE_ID);
    }
    *BIG_ARGV.lock() = big.iter().map(|s| String::from(*s)).collect();
    let argv = ["execve-ud", "a", "b"];
    idt::set_handler(6, on_ud, 0);
    let spawned = quiet(|| exec::spawn(EXECVE_UD, &argv, &[]));
    let (pid, ended, st) = match spawned {
        Ok(pid) => {
            let ended = wait_exit(pid, 5000);
            (Some(pid), ended, exit_of(pid))
        }
        Err(e) => {
            note(format_args!("{EXECVE_ID}: exec::spawn(\"{EXECVE_UD}\") returned {}; nothing ran", errno_text(e)));
            (None, false, None)
        }
    };
    // Back to the learner's routing of ring-3 exceptions.
    proc::init();
    let Some(pid) = pid else { return row(false, EXECVE_ROW, EXECVE_ID) };
    let seen = UD_SEEN.lock().take();
    let mut ok = true;
    match seen {
        None => {
            ok = false;
            note(format_args!(
                "{EXECVE_ID}: pid {} ({}) never came back from execve: it {}",
                pid.0,
                EXECVE_UD,
                if ended { status_text(st) } else { String::from("did not end within 5 s") }
            ));
        }
        Some(s) => {
            let what = ["execve(p, \"/ktest/machine\", [\"machine\"], []) (args with e_machine = EM_386)", "execve(p, \"/ktest/exec-probe\", <an argv larger than the whole stack>, [])"];
            for (i, (e, after)) in s.calls.iter().enumerate() {
                let e = e.unwrap_or(0);
                let errno_ok = if i == 0 { e == ENOEXEC } else { e == LINUX_E2BIG };
                note(format_args!("{EXECVE_ID}: pid {}: {} returned {}", pid.0, what[i], if e > 0 { errno_text(e) } else { format!("{e}") }));
                if !errno_ok {
                    ok = false;
                    note(format_args!("{EXECVE_ID}: {} must return {}", what[i], if i == 0 { "-8 (ENOEXEC)" } else { "-7 (E2BIG): the strings and the vector take more than ARG_MAX bytes" }));
                }
                if *after != s.before {
                    ok = false;
                    let diffs = match (&s.before, after) {
                        (Some(b), Some(a)) => caller_diffs(b, a),
                        _ => alloc::vec!["its record (no running process found)"],
                    };
                    note(format_args!(
                        "{EXECVE_ID}: after the refused {}, the caller changed: {} — a failed execve must leave the caller exactly as it was, so the new image is built beside the old one and swapped in only when it is whole",
                        what[i],
                        diffs.join(", ")
                    ));
                }
            }
            note(format_args!("{EXECVE_ID}: frames in use {} before the two calls, {} after", s.frames.0, s.frames.1));
            let want = (argv.len() as i32) << 8;
            if st != Some(want) {
                ok = false;
                note(format_args!(
                    "{EXECVE_ID}: pid {} then {}, where the program goes on to exit({}) (its argc, read off its own stack)",
                    pid.0,
                    if ended { status_text(st) } else { String::from("did not end within 5 s") },
                    argv.len()
                ));
            }
        }
    }
    refusals_more(&mut ok);
    copy_in_bounds(&mut ok);
    arg_max_pair(&mut ok);
    row(ok, EXECVE_ROW, EXECVE_ID);
}

/// Row 11, more refusals: each file is refused by `exec::spawn` with
/// `want`, no process made, and by a running program's `execve` with the
/// same errno, the program going on to `exit(100 + want)`.
fn refusals_more(ok: &mut bool) {
    let files: [(&str, &str, Errno); 3] = [
        ("/ktest/interp", "a program that asks for an interpreter (PT_INTERP)", ENOEXEC),
        ("/ktest/msb", "a program whose e_ident says big-endian (ELFDATA2MSB)", ENOEXEC),
        ("/ktest/sub", "a directory", LINUX_EACCES),
    ];
    for (path, what, want) in files {
        let name = &path["/ktest/".len()..];
        let (r, procs) = quiet(|| {
            let p0 = nprocs();
            (exec::spawn(path, &[name], &[]), (p0, nprocs()))
        });
        match r {
            Err(e) if e == want => {}
            Err(e) => {
                *ok = false;
                note(format_args!("{EXECVE_ID}: exec::spawn(\"{path}\"), {what}, returned {}, not {}", errno_text(e), errno_text(want)));
            }
            Ok(pid) => {
                *ok = false;
                note(format_args!("{EXECVE_ID}: exec::spawn(\"{path}\"), {what}, accepted it as pid {}, where it must return {}", pid.0, errno_text(want)));
                wait_exit(pid, 2000);
            }
        }
        if r.is_err() && procs.1 != procs.0 {
            *ok = false;
            note(format_args!("{EXECVE_ID}: exec::spawn(\"{path}\"), {what}, was refused but left {} processes where there were {}", procs.1, procs.0));
        }
        let Some((pid, ended, st)) = probe(EXECVE_ID, path, &[name], &[]) else {
            *ok = false;
            continue;
        };
        let code = PROBE_FAILED + want as i32;
        if st != Some(code << 8) {
            *ok = false;
            let why = match (st, probe_errno(st)) {
                _ if !ended => String::from("did not end within 5 s"),
                (_, Some(e)) if e as Errno == EFAULT => format!("execve returned {}{PROBE_OWN}", errno_text(EFAULT)),
                (_, Some(e)) => format!("execve returned {}", errno_text(e as Errno)),
                (other, _) => format!("{}, as if execve accepted it", status_text(other)),
            };
            note(format_args!("{EXECVE_ID}: pid {}'s execve(\"{path}\"), {what}: {why}, where it returns {} and the program goes on to exit({code})", pid.0, errno_text(want)));
        }
    }
}

/// Row 11, the copy-in: each program calls `execve("/ktest/done", …)`
/// itself with pointers of its own, and exits `100 + errno` when the call
/// returns.
fn copy_in_bounds(ok: &mut bool) {
    // (the program, what its argv is, the errno, whether it writes that argv
    // into its own second PT_LOAD first)
    let callers: [(&str, &str, Errno, bool); 3] = [
        ("/ktest/c-efault", "an argv pointer into a page nothing maps", EFAULT, false),
        ("/ktest/c-string", "an argv string that runs on with no NUL for 40 KiB, to a page nothing maps", LINUX_E2BIG, true),
        ("/ktest/c-array", "an argv array of 5,120 pointers with no end, then a page nothing maps", LINUX_E2BIG, true),
    ];
    for (path, what, want, in_data) in callers {
        let name = &path["/ktest/".len()..];
        let pid = match quiet(|| exec::spawn(path, &[name], &[])) {
            Ok(p) => p,
            Err(e) => {
                *ok = false;
                note(format_args!(
                    "{EXECVE_ID}: exec::spawn(\"{path}\") returned {}, where it starts the program: a static executable whose second PT_LOAD is writable and runs on in memory past its 8 file bytes",
                    errno_text(e)
                ));
                continue;
            }
        };
        let ended = wait_exit(pid, 5000);
        let st = exit_of(pid);
        let code = PROBE_FAILED + want as i32;
        if st != Some(code << 8) {
            *ok = false;
            let why = match (st, probe_errno(st)) {
                _ if !ended => String::from("did not end within 5 s"),
                (_, Some(e)) => format!("its execve returned {}", errno_text(e as Errno)),
                (Some(s), _) if s & 0x7f != 0 && in_data => format!(
                    "it was {} before its execve returned; it writes that argv into its own second, writable PT_LOAD first: that segment was not mapped as its program header says, or your copy-in faulted it on that argv",
                    status_text(Some(s))
                ),
                (Some(s), _) if s & 0x7f != 0 => format!("it was {}: a pointer execve cannot read is an errno for the caller, not a fault", status_text(Some(s))),
                (other, _) => format!("{}, as if its execve ran /ktest/done", status_text(other)),
            };
            note(format_args!("{EXECVE_ID}: pid {} ({path}) called execve with {what}: {why}, where the call returns {} and it goes on to exit({code})", pid.0, errno_text(want)));
        }
    }
}

/// The `ARG_MAX` pair's two argvs: 8 strings of 3,967 bytes (31,744 with
/// their NULs), which must run; and `done` with one of 32,768, which is
/// more than `ARG_MAX` by itself.
const FIT_STRS: usize = 8;
const FIT_LEN: usize = 3967;
const OVER_LEN: usize = 32768;

/// Row 11, both sides of `ARG_MAX`, through the kernel's own `exec::spawn`.
fn arg_max_pair(ok: &mut bool) {
    let fit: Vec<String> = (0..FIT_STRS).map(|i| String::from(((b'b' + i as u8) as char).encode_utf8(&mut [0; 4]) as &str).repeat(FIT_LEN)).collect();
    let fit: Vec<&str> = fit.iter().map(|s| s.as_str()).collect();
    match quiet(|| exec::spawn(DONE, &fit, &[])) {
        Ok(pid) => {
            let ended = wait_exit(pid, 5000);
            let st = exit_of(pid);
            if st != Some(0) {
                *ok = false;
                note(format_args!(
                    "{EXECVE_ID}: {DONE} started with 8 argv strings of 31,744 bytes in all then {}, where it exits 0",
                    if ended { status_text(st) } else { String::from("did not end within 5 s") }
                ));
            }
        }
        Err(e) => {
            *ok = false;
            note(format_args!(
                "{EXECVE_ID}: exec::spawn(\"{DONE}\") with 8 argv strings of 31,744 bytes in all returned {}, where it must run: they and the vector fit in ARG_MAX (32 KiB)",
                errno_text(e)
            ));
        }
    }
    let over = "j".repeat(OVER_LEN);
    match quiet(|| exec::spawn(DONE, &["done", over.as_str()], &[])) {
        Err(e) if e == LINUX_E2BIG => {}
        Err(e) => {
            *ok = false;
            note(format_args!("{EXECVE_ID}: exec::spawn(\"{DONE}\") with an argv string of 32,768 bytes returned {}, not -7 (E2BIG)", errno_text(e)));
        }
        Ok(pid) => {
            *ok = false;
            note(format_args!("{EXECVE_ID}: exec::spawn(\"{DONE}\") with an argv string of 32,768 bytes, more than ARG_MAX, accepted it as pid {}, where it must return -7 (E2BIG)", pid.0));
            wait_exit(pid, 2000);
        }
    }
}

// ── Row 12: execve itself, succeeding, replaces the caller ───────────────

fn execve_replaces(mounted: bool) {
    if !mounted {
        note(format_args!("{REPLACES_ID}: /ktest is not mounted"));
        return row(false, REPLACES_ROW, REPLACES_ID);
    }
    let argv = ["execve-ud", "replace"];
    REPLACE_CALLED.store(false, Ordering::Relaxed);
    *REPLACE_RET.lock() = None;
    *REPLACE_BEFORE.lock() = None;
    REPLACE_LANDED.lock().clear();
    REPLACE_MODE.store(true, Ordering::Relaxed);
    idt::set_handler(6, on_ud, 0);
    let spawned = quiet(|| exec::spawn(EXECVE_UD, &argv, &[]));
    let (pid, ended, st) = match spawned {
        Ok(pid) => {
            let ended = wait_exit(pid, 5000);
            (Some(pid), ended, exit_of(pid))
        }
        Err(e) => {
            note(format_args!("{REPLACES_ID}: exec::spawn(\"{EXECVE_UD}\") returned {}; nothing ran", errno_text(e)));
            (None, false, None)
        }
    };
    REPLACE_MODE.store(false, Ordering::Relaxed);
    // Back to the learner's routing of ring-3 exceptions.
    proc::init();
    let Some(pid) = pid else { return row(false, REPLACES_ROW, REPLACES_ID) };
    let what = "execve(p, \"/ktest/landed\", [\"landed\"], [])";
    let (rec_argv, vmas) = record_of(pid);
    let status = if ended { status_text(st) } else { String::from("did not end within 5 s") };
    note(format_args!("{REPLACES_ID}: pid {} ({EXECVE_UD}, argc {}) called {what}; it then {status}; its record now: argv {rec_argv}, VMAs:{vmas}", pid.0, argv.len()));
    let mut ok = true;
    if !REPLACE_CALLED.load(Ordering::Relaxed) {
        ok = false;
        note(format_args!("{REPLACES_ID}: pid {} never reached its ud2, so {what} was not called", pid.0));
    }
    if let Some(e) = REPLACE_RET.lock().take() {
        ok = false;
        note(format_args!(
            "{REPLACES_ID}: {what} returned {} — an execve that succeeds does not return: the caller's program is replaced and the CPU enters the new one",
            match e {
                Some(e) if e > 0 => errno_text(e),
                Some(e) => format!("{e}"),
                None => String::from("with no running process found"),
            }
        ));
    }
    // The new program must have run: `landed` traps at its entry, in the
    // process that called execve, on a space that is not the old one.
    let before = REPLACE_BEFORE.lock().take();
    let landed = core::mem::take(&mut *REPLACE_LANDED.lock());
    let entry = proc::BASE + 120;
    match (before, landed.as_slice()) {
        (Some(b), [(rip, Some(a))]) if *rip == entry => {
            let mut wrong: Vec<String> = Vec::new();
            if a.pid != b.pid {
                wrong.push(format!("it ran as pid {}, not the caller's pid {}", a.pid, b.pid));
            }
            if a.argv != ["landed"] {
                wrong.push(format!("its record's argv was {:?}, not [\"landed\"]", a.argv));
            }
            if a.space != Some(a.cr3) || a.root != a.cr3 {
                wrong.push(format!(
                    "the record's space {:#x}, the task's {:?} and CR3 {:#x} were not one space",
                    a.root, a.space.map(|x| format!("{x:#x}")), a.cr3
                ));
            }
            if a.cr3 == b.cr3 || a.root == b.root {
                wrong.push(format!("it ran on the caller's old space {:#x}", b.cr3));
            }
            if !wrong.is_empty() {
                ok = false;
                note(format_args!("{REPLACES_ID}: pid {}: when /ktest/landed began to run, {}", pid.0, wrong.join("; ")));
            }
        }
        (None, _) => {
            ok = false;
            note(format_args!("{REPLACES_ID}: pid {}: no running process was found at its ud2", pid.0));
        }
        (Some(_), []) => {
            ok = false;
            note(format_args!(
                "{REPLACES_ID}: pid {}: no instruction of /ktest/landed ever ran — the program an execve succeeds with must be the one the process runs next",
                pid.0
            ));
        }
        (Some(_), more) => {
            ok = false;
            let rips: Vec<String> = more.iter().map(|(r, _)| format!("{r:#x}")).collect();
            note(format_args!(
                "{REPLACES_ID}: pid {} trapped at {} after the call, where /ktest/landed traps once, at its entry {entry:#x}",
                pid.0,
                rips.join(", ")
            ));
        }
    }
    if st != Some(0) {
        ok = false;
        note(format_args!("{REPLACES_ID}: pid {} {status}, where /ktest/landed, once it runs, exits 0", pid.0));
    }
    if rec_argv != format!("{:?}", ["landed"]) {
        ok = false;
        note(format_args!("{REPLACES_ID}: pid {}'s record keeps argv {rec_argv}, where the program it was given runs as [\"landed\"]", pid.0));
    }
    replaces_more(&mut ok);
    row(ok, REPLACES_ROW, REPLACES_ID);
}

/// Row 12, two more good execs from ring 3: a program of two `PT_LOAD`s,
/// the second writable and longer in memory than in the file; and
/// `execve("/ktest/argc", NULL, NULL)`, which runs `argc` with an empty
/// environment and an argc of 0, or of 1 with `argv[0]` the empty string
/// (Linux since 5.18).
fn replaces_more(ok: &mut bool) {
    match probe(REPLACES_ID, "/ktest/twoseg", &["twoseg"], &[]) {
        Some((_, _, Some(0))) => {}
        Some((pid, ended, st)) => {
            *ok = false;
            let why = match (st, probe_errno(st)) {
                _ if !ended => String::from("did not end within 5 s"),
                (_, Some(e)) if e as Errno == EFAULT => format!("the call returned {}{PROBE_OWN}", errno_text(EFAULT)),
                (_, Some(e)) => format!("the call returned {}", errno_text(e as Errno)),
                (Some(s), _) if s == 1 << 8 => String::from("it ended exit(1): its second segment's first word was not the file's"),
                (Some(s), _) if s == 2 << 8 => String::from("it ended exit(2): a word stored in its second segment's zeroed part did not read back"),
                (other, _) => format!("it was {}", status_text(other)),
            };
            note(format_args!(
                "{REPLACES_ID}: pid {} called execve on /ktest/twoseg, which reads and writes its second PT_LOAD (read-write: a word from the file, then zeroes to two pages): {why}, where it exits 0",
                pid.0
            ));
        }
        None => *ok = false,
    }
    let pid = match quiet(|| exec::spawn("/ktest/c-null", &["c-null"], &[])) {
        Ok(p) => p,
        Err(e) => {
            *ok = false;
            return note(format_args!("{REPLACES_ID}: exec::spawn(\"/ktest/c-null\") returned {}; nothing ran", errno_text(e)));
        }
    };
    let ended = wait_exit(pid, 5000);
    let st = exit_of(pid);
    // The record's argv as well as the status: `c-null` exits 100 - rax if
    // its execve returns, so a return of 59 or 60 would read as 41 or 40.
    let (rec_argv, _) = record_of(pid);
    let passes = [ARGC_BASE, ARGC_BASE + 1].iter().any(|c| st == Some(c << 8));
    let empty = [String::from("[]"), format!("{:?}", [""])];
    let took = empty.contains(&rec_argv);
    // The caller's own argv still in the record: its execve came back to it.
    let kept = rec_argv == format!("{:?}", ["c-null"]);
    if !passes || !took {
        *ok = false;
        // The record before the code: a code `argc` can exit with (39 to 89)
        // is `c-null`'s own 100 - rax when its execve returned 11 to 61, so
        // it is read as argc's words only when the record no longer holds
        // c-null's argv. A code above 100 is only ever `c-null`'s, an errno,
        // whatever the record.
        let how = if st.is_some_and(|s| s & 0x7f != 0) { "was" } else { "ended" };
        let why = match (st, probe_errno(st)) {
            _ if !ended => String::from("did not end within 5 s"),
            (_, Some(e)) => format!("its execve returned {}", errno_text(e as Errno)),
            _ if kept => format!(
                "it {how} {}, but its record keeps argv {rec_argv}: its execve returned to it, or the record never took the new program's argv",
                status_text(st)
            ),
            _ if passes => format!(
                "it {how} {}, but its record keeps argv {rec_argv}, not the argv the new program runs with",
                status_text(st)
            ),
            (Some(s), _) if s == ARGC_MANY << 8 => String::from("/ktest/argc ran and read an argc above 1"),
            (Some(s), _) if s & 0x7f == 0 && [0, 1, 16, 17, 33, 49].contains(&(((s >> 8) & 0xff) - ARGC_BASE)) => {
                let c = ((s >> 8) & 0xff) - ARGC_BASE;
                format!(
                    "/ktest/argc ran and read an argc of {}{} and {} environment",
                    c & 1,
                    if c & ARGC_ARGV0 != 0 { " whose argv[0] is not the empty string" } else if c & 1 == 1 { " whose argv[0] is the empty string" } else { "" },
                    if c & ARGC_ENVP != 0 { "a non-empty" } else { "an empty" }
                )
            }
            (Some(s), _) if s & 0x7f != 0 => format!(
                "it was {}: /ktest/argc reads argv[0] when argc is 1, so it faults if argc is 1 over a NULL argv[0]",
                status_text(st)
            ),
            (other, _) => status_text(other),
        };
        note(format_args!(
            "{REPLACES_ID}: pid {} (/ktest/c-null) called execve(\"/ktest/argc\", NULL, NULL): {why}, where /ktest/argc runs with argc 0 (exit({ARGC_BASE})) or, as Linux does since 5.18, with argc 1 and argv[0] the empty string (exit({})), and an empty envp either way",
            pid.0,
            ARGC_BASE + 1
        ));
    }
}

// ── Row 13: exit_group's status ──────────────────────────────────────────

const EXIT_GROUP_ID: &str = "sys.exit_group.status";
const EXIT_GROUP_ROW: usize = 13;

fn exit_group_status(mounted: bool) {
    if !mounted {
        note(format_args!("{EXIT_GROUP_ID}: /ktest is not mounted"));
        return row(false, EXIT_GROUP_ROW, EXIT_GROUP_ID);
    }
    let path = "/ktest/exit-group";
    let pid = match quiet(|| exec::spawn(path, &["exit-group"], &[])) {
        Ok(p) => p,
        Err(e) => {
            note(format_args!("{EXIT_GROUP_ID}: exec::spawn(\"{path}\") returned {}; nothing ran", errno_text(e)));
            return row(false, EXIT_GROUP_ROW, EXIT_GROUP_ID);
        }
    };
    let ended = wait_exit(pid, 5000);
    let st = exit_of(pid);
    let want = (EXIT_GROUP_CODE as i32) << 8;
    if st != Some(want) {
        note(format_args!(
            "{EXIT_GROUP_ID}: pid {} ({path}) called exit_group({EXIT_GROUP_CODE}), syscall 231, and then {}, where its status is exit({EXIT_GROUP_CODE})",
            pid.0,
            if ended { status_text(st) } else { String::from("did not end within 5 s") }
        ));
    }
    row(st == Some(want), EXIT_GROUP_ROW, EXIT_GROUP_ID);
}

// ── Row 14: the walk's edges ─────────────────────────────────────────────

const WALK_ID: &str = "vfs.walk.edges";
const WALK_ROW: usize = 14;

/// What a walk found, as its `stat` tells it apart: (ino, mode, size).
fn walked(cwd: &InodeRef, path: &str) -> Result<(u64, u32, u64), Errno> {
    quiet(|| vfs::walk(cwd, path)).map(|f| {
        let s = f.stat();
        (s.ino, s.mode, s.size)
    })
}

fn walked_text(r: &Result<(u64, u32, u64), Errno>) -> String {
    match r {
        Ok((ino, mode, size)) => format!("a file (ino {ino}, mode {mode:#o}, {size} bytes)"),
        Err(e) => errno_text(*e),
    }
}

fn walk_edges(mounted: bool) {
    if !mounted {
        note(format_args!("{WALK_ID}: /ktest is not mounted"));
        return row(false, WALK_ROW, WALK_ID);
    }
    let (Ok(root), Some(ktest)) = (quiet(vfs::root), KTEST_ROOT.lock().clone()) else {
        note(format_args!("{WALK_ID}: vfs::root() gave no root"));
        return row(false, WALK_ROW, WALK_ID);
    };
    let mut ok = true;
    let done = walked(&root, DONE);
    let args = walked(&root, "/args");
    if done.is_err() || args.is_err() {
        ok = false;
        note(format_args!("{WALK_ID}: walk(\"{DONE}\") gave {} and walk(\"/args\") {}; both are files", walked_text(&done), walked_text(&args)));
    }
    let long = format!("/ktest/{}", "n".repeat(vfs::NAME_MAX + 1));
    // (cwd, its name, the path, what it must give, what that is)
    let same: [(&InodeRef, &str, &str, &Result<(u64, u32, u64), Errno>, &str); 4] = [
        (&root, "/", "/ktest/./done", &done, "`.` stays where it is"),
        (&root, "/", "/ktest/sub/../done", &done, "`..` returns to the directory before it"),
        (&root, "/", "/../args", &args, "a `..` at the walk's start stays at the start"),
        (&ktest, "/ktest", "done", &done, "a relative path starts at the cwd"),
    ];
    for (cwd, cwd_name, path, want, why) in same {
        let got = walked(cwd, path);
        if got != *want || got.is_err() {
            ok = false;
            note(format_args!(
                "{WALK_ID}: walk({cwd_name}, \"{path}\") gave {}, where {why}, so it is what the plain path gives: {}",
                walked_text(&got),
                walked_text(want)
            ));
        }
    }
    let refused: [(&str, &str, Errno, &str); 3] = [
        ("/ktest/done/", "/ktest/done/", ENOTDIR, "a file followed by a trailing `/`"),
        (long.as_str(), "/ktest/nnn… (a 256-byte name)", LINUX_ENAMETOOLONG, "a component longer than NAME_MAX (255)"),
        ("/ktestdone", "/ktestdone", ENOENT, "/ktest is a prefix of /ktestdone only as a string; a mount matches only at a `/` boundary"),
    ];
    for (path, shown, want, why) in refused {
        let got = walked(&root, path);
        if got != Err(want) {
            ok = false;
            note(format_args!("{WALK_ID}: walk(/, \"{shown}\") gave {}, not {}: {why}", walked_text(&got), errno_text(want)));
        }
    }
    row(ok, WALK_ROW, WALK_ID);
}

// ── Row 15: the archive refuses what is not one ──────────────────────────

const ARCHIVE_ID: &str = "exec.archive.refuses";
const ARCHIVE_ROW: usize = 15;
/// One entry: a 56-byte name, an offset and a size (`os/user/README.md`).
const ENTRY: usize = 72;
const NAME_LEN: usize = 56;
/// The good archive this row breaks one way at a time: one entry, `f`, of
/// 4 bytes, right after the table.
const GOOD_LEN: usize = 12 + ENTRY + 4;

fn archive_bytes(edit: impl FnOnce(&mut Vec<u8>)) -> &'static [u8] {
    let mut b = alloc::vec![0u8; GOOD_LEN];
    b[..8].copy_from_slice(&ARCHIVE[..8]);
    b[8..12].copy_from_slice(&1u32.to_le_bytes());
    b[12] = b'f';
    b[12 + NAME_LEN..12 + NAME_LEN + 8].copy_from_slice(&((12 + ENTRY) as u64).to_le_bytes());
    b[12 + NAME_LEN + 8..12 + ENTRY].copy_from_slice(&4u64.to_le_bytes());
    b[12 + ENTRY..].copy_from_slice(b"data");
    edit(&mut b);
    Vec::leak(b)
}

fn archive_refuses() {
    let mut ok = true;
    let good = archive_bytes(|_| {});
    if let Err(e) = Archive::new(good) {
        ok = false;
        note(format_args!("{ARCHIVE_ID}: Archive::new over a good archive of one 4-byte file `f` ({GOOD_LEN} bytes) returned {}", errno_text(e)));
    }
    // (what is wrong, the edit); the table that runs past the end comes
    // last: a reader that slices it unchecked panics there.
    type Edit = fn(&mut Vec<u8>);
    let bad: [(&str, Edit); 6] = [
        ("its magic is wrong", |b| b[0] ^= 0xff),
        ("an entry's name is `a/b`", |b| b[12..15].copy_from_slice(b"a/b")),
        ("an entry's name is empty", |b| b[12] = 0),
        ("an entry's name is not UTF-8 (the byte 0xff)", |b| b[12] = 0xff),
        ("an entry's file runs 4 bytes past the end", |b| b[12 + NAME_LEN + 8] = 8),
        ("its count says 2 entries, a table that runs past the end", |b| b[8] = 2),
    ];
    for (what, edit) in bad {
        match Archive::new(archive_bytes(edit)) {
            Err(e) if e == EINVAL => {}
            Err(e) => {
                ok = false;
                note(format_args!("{ARCHIVE_ID}: Archive::new where {what} returned {}, not -22 (EINVAL)", errno_text(e)));
            }
            Ok(a) => {
                ok = false;
                note(format_args!("{ARCHIVE_ID}: Archive::new accepted an archive where {what} (len() {}); it must return -22 (EINVAL)", a.len()));
            }
        }
    }
    row(ok, ARCHIVE_ROW, ARCHIVE_ID);
}

// ── Row 16: mount refuses (last: it fills the table) ─────────────────────

const MOUNT_ID: &str = "vfs.mount.refuses";
const MOUNT_ROW: usize = 16;
/// The mounts this vehicle made before row 16: `/` and `/ktest`.
const MOUNTED_BEFORE: usize = 2;

fn mount_refuses(mounted: bool) {
    if !mounted {
        note(format_args!("{MOUNT_ID}: /ktest is not mounted"));
        return row(false, MOUNT_ROW, MOUNT_ID);
    }
    let mut ok = true;
    let empty = || dir(Vec::new());
    for (path, want, why) in [("ktest", EINVAL, "a relative path"), ("/ktest", LINUX_EBUSY, "a path already mounted")] {
        match quiet(|| vfs::mount(path, empty())) {
            Err(e) if e == want => {}
            r => {
                ok = false;
                note(format_args!(
                    "{MOUNT_ID}: mount(\"{path}\", a directory), {why}, {}, not {}",
                    match r {
                        Ok(()) => String::from("was accepted"),
                        Err(e) => format!("returned {}", errno_text(e)),
                    },
                    errno_text(want)
                ));
            }
        }
    }
    // Fill the table: at most MAX_MOUNTS mounts, two of them already made.
    let max = vfs::MAX_MOUNTS;
    let mut accepted = 0;
    let mut last = None;
    for k in 0..max + 2 {
        match quiet(|| vfs::mount(&mount_point(k), empty())) {
            Ok(()) => accepted += 1,
            Err(e) => {
                last = Some((k, e));
                break;
            }
        }
    }
    match last {
        Some((_, e)) if e == ENOMEM && accepted + MOUNTED_BEFORE <= max => {}
        Some((_, e)) if e == ENOMEM => {
            ok = false;
            note(format_args!(
                "{MOUNT_ID}: with / and /ktest mounted and MAX_MOUNTS = {max}, {accepted} more mounts were accepted, {} in all, past MAX_MOUNTS, before -12 (ENOMEM)",
                accepted + MOUNTED_BEFORE
            ));
        }
        Some((k, e)) => {
            ok = false;
            note(format_args!(
                "{MOUNT_ID}: with / and /ktest mounted and MAX_MOUNTS = {max}, {accepted} more mounts were accepted and mount(\"{}\", a directory) returned {}, where a full table is -12 (ENOMEM)",
                mount_point(k),
                errno_text(e)
            ));
        }
        None => {
            ok = false;
            note(format_args!(
                "{MOUNT_ID}: with / and /ktest mounted and MAX_MOUNTS = {max}, all {accepted} more mounts were accepted, past MAX_MOUNTS: the table never answered -12 (ENOMEM)"
            ));
        }
    }
    row(ok, MOUNT_ROW, MOUNT_ID);
}

// ── The machine ──────────────────────────────────────────────────────────

/// CR0.EM = 0, CR0.TS = 0, CR0.MP = 1; CR4.OSFXSR = 1, CR4.OSXMMEXCPT = 1;
/// `fninit`; MXCSR = 0x1F80 — so the switch's FXSAVE saves xmm before the
/// first program's `user::enter` turns SSE on.
fn sse_on() {
    let mxcsr: u32 = 0x1F80;
    // SAFETY: these bits change only how x87/SSE instructions behave; the
    // kernel is soft-float and uses neither.
    unsafe {
        asm!(
            "mov {t}, cr0",
            "and {t}, {clear0}",
            "or {t}, 2",
            "mov cr0, {t}",
            "mov {t}, cr4",
            "or {t}, {set4}",
            "mov cr4, {t}",
            "fninit",
            "ldmxcsr [{m}]",
            t = out(reg) _,
            clear0 = in(reg) !((1u64 << 2) | (1 << 3)),
            set4 = const (1u64 << 9) | (1 << 10),
            m = in(reg) &mxcsr,
            options(nostack),
        )
    };
}

fn prelude() {
    let (k, i, _) = shim::stacks();
    gdt::init(k, i);
    idt::init();
    let bi = bootinfo::get().expect("the shim published the BootInfo");
    let mut map = [bi.memmap()[0]; bootinfo::MEMMAP_MAX];
    let n = clipped(bi.memmap(), &mut map);
    frame::init(&map[..n], bi.kernel_range());
    syscall::init();
    syscall::set_kernel_stack(k);
    heap::init(VirtAddr(HEAP_START), HEAP_PAGES);
    sse_on();
    proc::init();
    sched::init(k);
    sched::yield_now();
    irq::init();
    let t0 = ticks();
    let mut c = Clock::new();
    while ticks() < t0 + 2 && c.ms() < 100 {
        core::hint::spin_loop();
    }
}

#[no_mangle]
unsafe extern "C" fn _start() -> ! {
    let _bi = shim::boot_info();
    serial::init();
    ktap::begin(PLAN);
    prelude();
    let nonce = nonce_str();
    let frames0 = frames_used();

    let mounted = mount_archive() && mount_ktest();
    run_args(&nonce, mounted);

    let frames1 = frames_used();
    for (n, id, name, what) in REJECTS {
        reject(n, id, name, what, mounted);
    }
    note(format_args!(
        "frames in use: {frames0} before the mounts, {frames1} after args ended, {} after the three refusals",
        frames_used()
    ));
    let big_strs: Vec<String> = (0..BIG_STRS).map(|i| alloc::vec![b'a' + (i % 26) as u8; BIG_LEN]).map(|v| String::from_utf8(v).unwrap_or_default()).collect();
    let big: Vec<&str> = big_strs.iter().map(|s| s.as_str()).collect();
    refuse_frees(mounted, &big);
    execve_frees(mounted);
    execve_refuses(mounted, &big);
    execve_replaces(mounted);
    exit_group_status(mounted);
    walk_edges(mounted);
    archive_refuses();
    mount_refuses(mounted);
    quiet(ktap::end);
    halt()
}
