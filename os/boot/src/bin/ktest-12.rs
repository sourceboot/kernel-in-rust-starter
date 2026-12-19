//! Lab 12's vehicle: processes. The prelude is lab 11's (the GDT, the IDT,
//! the frame pool, the syscall MSRs, the heap, `sse_on`, task 0, the PIC
//! and the PIT) plus the learner's `proc::init`, which routes the ring-3
//! exceptions (#DE, #DB, #UD, #SS, #GP, #XM) to `proc::kill` as a #PF goes
//! to `mm::fault` (CONTRACT §A.9 S2, §A.6). `kill.ud_gp.routed` observes the
//! four TCG can raise: a `ud2`, a `hlt`, a division by zero and a TF probe,
//! plus an SSE division by zero that TCG lets through to a `ud2`; each kill
//! line read off COM1 through an I/O breakpoint (below).
//!
//! Every program runs as a process the learner's `proc::spawn_user` built,
//! preempted by the learner's tick like any task. The vehicle (task 0) only
//! starts them and watches: `proc::each` for how each one ended, the task
//! table for its address space, the ACPI PM timer (never the learner's tick)
//! for every bound. The programs report their own rows through the
//! learner's `write(1)`, one line per call (a syscall runs with interrupts
//! off, so a line is never cut); the vehicle prints its own with interrupts
//! off for the same reason. Rows are numbered in the order they print:
//!
//!   1, 2  `ring3.cs.rpl` from the two `hi` instances (in either order)
//!   3     `proc.two.aspaces.order` (this vehicle)
//!   4     `sys.badnum.enosys` (hostile-badnum)
//!   5     `sys.badptr.efault` (hostile-badptr)
//!   6     `proc.exit.frees` (this vehicle: frames in use across programs
//!         that exit and programs that are killed, after a warm-up)
//!   7     `vma.covers.prot` (this vehicle: the learner's `VmaList` on a list
//!         the vehicle builds)
//!   8     `regs.survive.preempt` (hostile-spin, the reporter)
//!   9     `kill.spin.preempted` (this vehicle)
//!   10    `kill.kwrite` (this vehicle, after the spinners: the kernel that
//!         killed hostile-kwrite went on serving)
//!   11    `sys.badptr.no_vma` (this vehicle: a probe's `write(1, p, 16)` on
//!         a page the vehicle maps USER into its address space outside
//!         every VMA must be refused: S5, the VMA list asked before the
//!         page tables — *added 2026-10-19, s12 widening round*)
//!   12    `vma.insert.sorted` (this vehicle: the learner's
//!         `VmaList::insert` on ranges handed out of order, then an overlap,
//!         an unaligned and an empty range — *added 2026-10-19, s12
//!         widening round*)
//!   13    `kill.ud_gp.routed` (this vehicle: a `proc::init` that misses a
//!         vector ends the run in lab 05's default, and only this row and
//!         the next are lost; #DE, #DB and the #XM tripwire added 2026-11-02,
//!         G1897)
//!   14    `proc.spawn.refuses` (this vehicle, last: an argv of one 3,500-byte
//!         string, which fits the stack's top page, accepted and run to
//!         exit(0); four images that break one flat-image rule each, refused
//!         with -ENOEXEC; then an argv of one 40 KiB string, refused with
//!         -E2BIG, a second time with the free frames as they were — *added
//!         2026-12-17, sprint 21 #325; the argv that fits, fix round 1*)
//!
//! `ring3.cs.rpl` appears twice. The judge looks only at the rubric's ids
//! and passes one only when exactly one result line names it, so the pair
//! touches no lab 12 grade — and `ring3.cs.rpl` must never be a lab 12 row.
//! Both lines count in the plan.
//! Before the first program runs, a kernel task the vehicle spawns reads
//! the TSS's `rsp0` off the CPU (`sgdt`, the TSS descriptor's base, as
//! ktest-04 does) and compares it with its own kernel stack's top. A
//! mismatch prints one `#` line naming lab 11's cause — the switch does
//! not point `rsp0` and the syscall entry at the next task's stack — and
//! changes no row: without it the first ring-3 trap lands on another task's
//! stack and the run ends in a #PF that names nothing (class B, TPM log
//! 2026-10-19, B12).
//! The two spinners never exit: they still run while row 11's probes do, and
//! after the last row the vehicle prints `# sboot end` and halts with
//! interrupts off, so nothing runs after it.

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
use alloc::vec::Vec;
use core::arch::{asm, naked_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use kernel::addr::{PhysAddr, VirtAddr};
use kernel::idt;
use kernel::ktap;
use kernel::mm::{self, pf, KillReason};
use kernel::idt::TrapFrame;
use kernel::paging;
use kernel::proc::{self, KillLine, Pid, Vma, VmaKind, VmaList};
use kernel::task::{self, Tid};
use kernel::{bootinfo, frame, gdt, heap, irq, sched, serial, syscall, time};

static HI: &[u8] = include_bytes!("../../../user/bin/hi");
static BADNUM: &[u8] = include_bytes!("../../../user/bin/hostile-badnum");
static BADPTR: &[u8] = include_bytes!("../../../user/bin/hostile-badptr");
static KWRITE: &[u8] = include_bytes!("../../../user/bin/hostile-kwrite");
static SPIN: &[u8] = include_bytes!("../../../user/bin/hostile-spin");

const HEAP_START: u64 = 0xffff_ffff_d000_0000;
const HEAP_PAGES: usize = 16;
const PM_HZ: u64 = 3_579_545;

const PLAN: usize = 14;
const ORDER_ID: &str = "proc.two.aspaces.order";
const N_ORDER: usize = 3;
const N_BADNUM: &str = "4";
const N_BADPTR: &str = "5";
const FREES_ID: &str = "proc.exit.frees";
const N_FREES: usize = 6;
/// Programs per path after the warm-up; frames in use must grow by fewer.
const FREES_RUNS: usize = 8;
const VMA_ID: &str = "vma.covers.prot";
const N_VMA: usize = 7;
const REGS_ID: &str = "regs.survive.preempt";
const N_REGS: usize = 8;
const SPIN_ID: &str = "kill.spin.preempted";
/// The most the median wait for a turn may be beside the two spinners. An
/// honest kernel's is two ticks (one slice each): 3.02-3.07 ms in 127 boots
/// of the reference and eight honest variants at host loads 7.6-29.6
/// (2026-10-19, s12 fix round 4), while the longest single wait reached
/// 226 ms. Unlike the reference's, a longer quantum's median grows with
/// the host's load: a kernel that switches away from ring 3 every 4th tick
/// waits 12.1-18.4 ms at loads 13-20, and every 10th 30-48 ms (fix round 5,
/// which raised this from 15 ms); every 25th, 77 ms with the host idle.
const SPIN_MEDIAN_US: u64 = 50_000;
/// The least the median time inside one `yield_now` call may be. Lab 11's
/// scheduler is round robin with a one-tick quantum, so a call holds the
/// noise instance's whole slice, tick to tick: one PIT period
/// (`PIT_PERIOD_NS`), the floor. Timed around the call alone, because the
/// wait from turn to turn also holds this task's own look for the
/// reporter's row, which a `yield_now` that never switches turns into the
/// whole wait: 200 us at host load 4.5, 568 us at 26.
/// Added 2026-10-19, s12 fix round 5 (TPM B18 condition 4).
const SPIN_MEDIAN_MIN_US: u64 = 1_000;
/// One period of the PIT at lab 06's divisor 1193: 1193 / 1,193,182 Hz.
/// The PIT and the PM timer run on the same machine clock.
const PIT_PERIOD_NS: u64 = 999_847;
/// The ceiling's allowance over the learner's tick count: the two
/// spinners' increments, if `on_tick` counts after `sched::tick()` and each
/// was preempted there and has not yet resumed to count. Both counters are
/// read with interrupts off, so no tick falls between the two reads.
const SPIN_TICK_SLACK: u64 = 2;
const N_SPIN: usize = 9;
const KWRITE_ID: &str = "kill.kwrite";
const N_KWRITE: usize = 10;
const NOVMA_ID: &str = "sys.badptr.no_vma";
const N_NOVMA: usize = 11;
const INSERT_ID: &str = "vma.insert.sorted";
const N_INSERT: usize = 12;
const ROUTED_ID: &str = "kill.ud_gp.routed";
const N_ROUTED: usize = 13;
const SPAWN_ID: &str = "proc.spawn.refuses";
const N_SPAWN: usize = 14;
/// What hostile-kwrite stores to: HHDM + 0x1000, present, U = 0.
const KADDR: u64 = 0xffff_8000_0000_1000;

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

/// What `proc::each` says about one process.
struct Seen {
    task: Tid,
    ppid: Pid,
    root: PhysAddr,
    argv: Vec<String>,
    text: Option<(u64, u64, u8)>,
    stack: Option<(u64, u64, u8)>,
}

fn seen(pid: Pid) -> Option<Seen> {
    let mut out = None;
    proc::each(|p| {
        if p.pid == pid {
            let mut text = None;
            let mut stack = None;
            for v in p.vmas.iter() {
                let r = Some((v.start.0, v.end.0, v.prot));
                match v.kind {
                    VmaKind::Text => text = r,
                    VmaKind::Stack => stack = r,
                    // Data, and every kind a later lab adds (Anon at 25).
                    _ => {}
                }
            }
            out = Some(Seen {
                task: p.task,
                ppid: p.ppid,
                root: p.root,
                argv: p.argv.clone(),
                text,
                stack,
            });
        }
    });
    out
}

fn exit_of(pid: Pid) -> Option<i32> {
    let mut e = None;
    proc::each(|p| {
        if p.pid == pid {
            e = p.exit;
        }
    });
    e
}

/// Yield until every process in `pids` has ended (at most `ms`).
fn wait_exit(pids: &[Pid], ms: u64) -> bool {
    let mut c = Clock::new();
    loop {
        if pids.iter().all(|&p| exit_of(p).is_some()) {
            return true;
        }
        if c.ms() >= ms {
            return false;
        }
        sched::yield_now();
    }
}

/// The task's address space: its root, and where `va` lands in it.
fn space_of(tid: Tid, va: u64) -> Option<(PhysAddr, Option<u64>)> {
    task::with_table(|t| {
        t.get(tid).and_then(|t| t.aspace.as_ref()).map(|a| (a.root(), a.translate(VirtAddr(va)).map(|(pa, _)| pa.0)))
    })
}

fn nonce_str() -> String {
    match ktap::nonce() {
        Some(n) => String::from(core::str::from_utf8(&n).unwrap_or("none")),
        None => String::from("none"),
    }
}

fn spawn(img: &[u8], argv: &[&str]) -> Option<Pid> {
    match proc::spawn_user(img, argv) {
        Ok(p) => Some(p),
        Err(e) => {
            note(format_args!("proc::spawn_user({}) returned -{e}", argv[0]));
            None
        }
    }
}

fn status_text(s: Option<i32>) -> String {
    match s {
        None => String::from("still running"),
        Some(v) if v & 0x7f == 0 => format!("exit({}) (status {v:#x})", (v >> 8) & 0xff),
        Some(v) => format!("killed by signal {} (status {v:#x})", v & 0x7f),
    }
}

// ── proc.two.aspaces.order ───────────────────────────────────────────────

/// Spawn the two `hi` instances and check what can be seen before either
/// runs. Called with interrupts off.
fn spawn_and_look(nonce: &str, first: [&str; 2]) -> (Option<(Pid, Pid)>, bool) {
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{ORDER_ID}: {why}"));
    };
    let (pa, pb, before) = {
        let a = spawn(HI, &["hi", nonce, first[0]]);
        let b = spawn(HI, &["hi", nonce, first[1]]);
        let look = |p: Option<Pid>| p.and_then(|p| seen(p).map(|s| (p, s)));
        let la = look(a);
        let lb = look(b);
        let spaces = [&la, &lb].map(|l| l.as_ref().and_then(|(_, s)| space_of(s.task, proc::BASE)));
        (a, b, (la, lb, spaces))
    };
    let (Some(a), Some(b)) = (pa, pb) else {
        fail(format_args!("the two hi processes could not both be spawned"));
        return (None, false);
    };
    let (Some((_, sa)), Some((_, sb))) = (&before.0, &before.1) else {
        fail(format_args!("proc::each does not list the two processes spawn_user returned (pids {} and {})", a.0, b.0));
        return (None, false);
    };
    let mut order = Vec::new();
    proc::each(|p| {
        if p.pid == a || p.pid == b {
            order.push(p.pid);
        }
    });
    if order != [a, b] {
        fail(format_args!("proc::each lists them as {:?}, not in spawn order (pid {} then pid {})", order, a.0, b.0));
    }
    if b.0 <= a.0 {
        fail(format_args!("the second process's pid {} is not above the first's {}", b.0, a.0));
    }
    for (p, s, idx) in [(a, sa, first[0]), (b, sb, first[1])] {
        let want = ["hi", nonce, idx];
        if s.argv.iter().map(|x| x.as_str()).ne(want.iter().copied()) {
            fail(format_args!("pid {}'s argv reads {:?}, not the one passed", p.0, s.argv));
        }
        if s.ppid != Pid(0) {
            fail(format_args!("pid {}'s ppid is {}; the kernel spawned it (0)", p.0, s.ppid.0));
        }
        match s.text {
            Some((lo, _, prot)) if lo == proc::BASE && prot & proc::prot::WRITE == 0 && prot & proc::prot::EXEC != 0 => {}
            other => fail(format_args!("pid {}'s Text VMA is {:x?}; expected one at {:#x}, executable, not writable", p.0, other, proc::BASE)),
        }
        match s.stack {
            Some((_, hi, prot)) if hi == proc::STACK_TOP && prot & proc::prot::WRITE != 0 => {}
            other => fail(format_args!("pid {}'s Stack VMA is {:x?}; expected one ending at {:#x}, writable", p.0, other, proc::STACK_TOP)),
        }
    }
    let [ra, rb] = before.2;
    match (ra, rb) {
        (Some((ra, Some(fa))), Some((rb, Some(fb)))) => {
            note(format_args!(
                "{ORDER_ID}: pid {} (index {}) runs on CR3 {:#x}, its {:#x} in frame {:#x}; pid {} (index {}) on CR3 {:#x}, frame {:#x}",
                a.0, first[0], ra.0, proc::BASE, fa, b.0, first[1], rb.0, fb
            ));
            if ra == rb {
                fail(format_args!("both processes' tasks hold the same address space ({:#x})", ra.0));
            }
            if fa == fb {
                fail(format_args!("both processes' {:#x} lands in the same frame ({fa:#x})", proc::BASE));
            }
            if ra != sa.root || rb != sb.root {
                fail(format_args!("a process's recorded root differs from its task's address space"));
            }
            let guard = proc::STACK_TOP - (proc::STACK_PAGES + 1) * 4096;
            for (pid, root) in [(a, ra), (b, rb)] {
                if leaf_entry(root, proc::BASE).is_some_and(|e| e & 2 != 0) {
                    fail(format_args!("pid {}'s text page at {:#x} is mapped writable; its text is read-only", pid.0, proc::BASE));
                }
                if leaf_entry(root, guard).is_some() {
                    fail(format_args!(
                        "pid {}'s page at {guard:#x}, the guard page below its {} stack pages, is mapped; the guard page is never mapped",
                        pid.0,
                        proc::STACK_PAGES
                    ));
                }
            }
            for (pid, f) in [(a, fa), (b, fb)] {
                let page = &HI[..HI.len().min(4096)];
                // SAFETY: the frame behind a mapped user page, read through the HHDM.
                let have = unsafe { core::slice::from_raw_parts(paging::hhdm(PhysAddr(f)).as_ptr::<u8>(), page.len()) };
                if have != page {
                    fail(format_args!("pid {}'s first text page does not hold hi's first {} bytes", pid.0, page.len()));
                }
            }
        }
        _ => fail(format_args!("a process's task has no address space with {:#x} mapped", proc::BASE)),
    }
    (Some((a, b)), ok)
}

/// The entry that maps `va` in the space rooted at `root` (a 4 KiB page's,
/// or a large page's), or `None` when an entry on the way is not present.
fn leaf_entry(root: PhysAddr, va: u64) -> Option<u64> {
    const M: u64 = 0x000f_ffff_ffff_f000;
    let mut t = root.0;
    for shift in [39u32, 30, 21, 12] {
        // SAFETY: a page table of a process that has not run yet, through the HHDM; the index is below 512.
        let e = unsafe { paging::hhdm(PhysAddr(t)).as_ptr::<u64>().add(((va >> shift) & 511) as usize).read_volatile() };
        if e & 1 == 0 {
            return None;
        }
        if shift == 12 || e & (1 << 7) != 0 {
            return Some(e);
        }
        t = e & M;
    }
    None
}

/// Two `hi` instances, both spawned before either runs. Which argv index
/// (KTAP number 1 or 2) the first one gets is the nonce's:
/// `derive(nonce, "proc.two.aspaces.order") & 1` = 0 → the first spawned is
/// handed "1" and the second "2"; = 1 → the first "2", the second "1".
/// Prints its own row.
fn two_hi(nonce: &str) {
    let ok = two_hi_run(nonce);
    if ok {
        row(true, N_ORDER, ORDER_ID);
    }
}

fn two_hi_run(nonce: &str) -> bool {
    let d = ktap::nonce().map_or(0, |n| ktap::derive(&n, ORDER_ID));
    let first: [&str; 2] = if d & 1 == 0 { ["1", "2"] } else { ["2", "1"] };
    note(format_args!(
        "{ORDER_ID}: derive(nonce, \"{ORDER_ID}\") = {d:016x}; the first hi spawned is handed index {}, the second {}",
        first[0], first[1]
    ));
    // Both spawned before either runs, and looked at before either runs:
    // interrupts stay off from the first spawn to the last check.
    // A failed look prints the row before interrupts come back on: tables
    // two processes share may not survive the first one's exit.
    let (pids, mut ok) = quiet(|| {
        let r = spawn_and_look(nonce, first);
        if !r.1 {
            row(false, N_ORDER, ORDER_ID);
        }
        r
    });
    let Some((a, b)) = pids else { return false };
    if !ok {
        return false;
    }
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{ORDER_ID}: {why}"));
    };
    if !wait_exit(&[a, b], 5000) {
        fail(format_args!("the two hi processes did not both end within 5 s"));
    }
    for p in [a, b] {
        let st = exit_of(p);
        if st != Some(0) {
            fail(format_args!("pid {} ended with {}, not exit(0)", p.0, status_text(st)));
        }
    }
    if !ok {
        row(false, N_ORDER, ORDER_ID);
    }
    // `false` here means the row is already out.
    ok
}

// ── The refusals: two programs that report their own rows ────────────────

fn refusal(img: &[u8], name: &str, index: &str, nonce: &str) {
    let before = syscall::enosys_count();
    let Some(p) = spawn(img, &[name, nonce, index]) else { return };
    let ended = wait_exit(&[p], 5000);
    note(format_args!(
        "{name}: pid {} {}; enosys_count moved by {}",
        p.0,
        if ended { status_text(exit_of(p)) } else { String::from("did not end within 5 s") },
        syscall::enosys_count() - before
    ));
}

// ── The kill ─────────────────────────────────────────────────────────────

/// Run hostile-kwrite; true when it was killed the way §A.6 says. The
/// expected line itself never goes on the wire from here: only the kernel
/// prints `kill: …`.
fn kwrite(nonce: &str) -> bool {
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{KWRITE_ID}: {why}"));
    };
    let idx = format!("{N_KWRITE}");
    // The serial port is tapped from the spawn to the end (as `routed` does),
    // for the kill line the kernel prints.
    let p = quiet(|| {
        tap::arm();
        let p = proc::spawn_user(KWRITE, &["hostile-kwrite", nonce, &idx]);
        if p.is_err() {
            tap::disarm();
        }
        p
    });
    let p = match p {
        Ok(p) => p,
        Err(e) => {
            fail(format_args!("hostile-kwrite could not be spawned: proc::spawn_user returned -{e}"));
            return false;
        }
    };
    let ended = wait_exit(&[p], 5000);
    let cap = quiet(tap::disarm);
    if !ended {
        fail(format_args!("pid {} did not end within 5 s of a store to {KADDR:#x}", p.0));
        return false;
    }
    let st = exit_of(p);
    if st != Some(11) {
        fail(format_args!("pid {} ended with {}, not killed by signal 11 (SIGSEGV)", p.0, status_text(st)));
    }
    let Some(k) = quiet(mm::last_kill) else {
        fail(format_args!("mm::last_kill() is None after the store"));
        return false;
    };
    let text_end = proc::BASE + KWRITE.len() as u64;
    note(format_args!(
        "{KWRITE_ID}: pid {} ended with {}; mm::last_kill() = {} at rip {:#x}, address {:#x}",
        p.0, status_text(st), k.reason.as_str(), k.rip, k.addr
    ));
    if k.reason != KillReason::PfKernelAddr {
        fail(format_args!("the fault was classified {}, not pf-kernel-addr", k.reason.as_str()));
    }
    if k.addr != KADDR {
        fail(format_args!("the fault's address is {:#x}, not {KADDR:#x}", k.addr));
    }
    if k.rip < proc::BASE || k.rip >= text_end {
        fail(format_args!("the fault's rip {:#x} is outside the program's text [{:#x}, {text_end:#x})", k.rip, proc::BASE));
    }
    // The line `proc::kill` prints, as `KillLine` formats it: field by field
    // against §A.6, never echoed whole.
    let line = format!("{}", KillLine { pid: p, kill: k });
    let fields: Vec<&str> = line.split(' ').collect();
    let want = [
        format!("pid={}", p.0),
        String::from("reason=pf-kernel-addr"),
        format!("rip={:#x}", k.rip),
        format!("addr={KADDR:#x}"),
    ];
    if fields.len() != 5 || fields[0] != "kill:" {
        fail(format_args!("KillLine formats as {} space-separated fields, not the kill line's five", fields.len()));
    } else {
        for (i, w) in want.iter().enumerate() {
            if fields[i + 1] != w.as_str() {
                fail(format_args!("KillLine's field {} differs from the kill line's (expected the {} field)", i + 2, w.split('=').next().unwrap_or("")));
            }
        }
    }
    let text = String::from_utf8_lossy(&cap);
    if !text.split('\n').any(|l| l.trim_end_matches('\r').starts_with("kill:")) {
        fail(format_args!("no kill line came out on the serial port while pid {} was killed for its store to {KADDR:#x}", p.0));
    }
    ok
}

/// A program of a few instructions: one PT_LOAD at `proc::BASE`, the
/// 120-byte ELF and program headers, then `code`, which is the entry.
fn probe_image(code: &[u8]) -> Vec<u8> {
    let n = 120 + code.len();
    let mut b = alloc::vec![0u8; n];
    let mut put = |off: usize, v: u64, k: usize| b[off..off + k].copy_from_slice(&v.to_le_bytes()[..k]);
    put(0, 0x0101_0246_4c45_7f, 7); // \x7fELF, 64-bit, little-endian, version 1
    put(16, 2, 2); // ET_EXEC
    put(18, 0x3e, 2); // x86-64
    put(20, 1, 4);
    put(24, proc::BASE + 120, 8); // e_entry: the code
    put(32, 64, 8); // e_phoff
    put(52, 64, 2); // e_ehsize
    put(54, 56, 2); // e_phentsize
    put(56, 1, 2); // e_phnum
    put(64, 1, 4); // PT_LOAD
    put(68, 5, 4); // R X
    put(80, proc::BASE, 8); // p_vaddr
    put(88, proc::BASE, 8); // p_paddr
    put(96, n as u64, 8); // p_filesz
    put(104, n as u64, 8); // p_memsz
    put(112, 0x1000, 8);
    b[120..].copy_from_slice(code);
    b
}

/// `mov eax, 60; xor edi, edi; syscall`: exit(0).
const EXIT_CODE: &[u8] = &[0xb8, 0x3c, 0, 0, 0, 0x31, 0xff, 0x0f, 0x05];
/// `xor eax, eax; mov [rax], al`: a store to address 0, which no VMA holds.
const FAULT_CODE: &[u8] = &[0x31, 0xc0, 0x88, 0x00];

/// Every frame of the user half of the space rooted at `root`: the pages
/// mapped below the kernel half, the page tables that map them, and the
/// PML4 itself, read through the HHDM.
fn user_frames(root: PhysAddr) -> Vec<u64> {
    const M: u64 = 0x000f_ffff_ffff_f000;
    fn walk(t: u64, level: u32, out: &mut Vec<u64>) {
        let p = paging::hhdm(PhysAddr(t)).as_ptr::<u64>();
        for i in 0..512 {
            // SAFETY: a page table of a live process, through the HHDM.
            let e = unsafe { p.add(i).read_volatile() };
            if e & 1 == 0 {
                continue;
            }
            if level == 1 || e & (1 << 7) != 0 {
                out.push(e & M);
            } else {
                walk(e & M, level - 1, out);
            }
        }
        out.push(t);
    }
    let mut out = Vec::new();
    let p = paging::hhdm(root).as_ptr::<u64>();
    for i in 0..256 {
        // SAFETY: as above.
        let e = unsafe { p.add(i).read_volatile() };
        if e & 1 != 0 {
            walk(e & M, 3, &mut out);
        }
    }
    out.push(root.0);
    out
}

/// Spawn `img` with interrupts off and list its user half's frames before
/// it runs; `wait` says whether to wait for it to end. Its pid, how it
/// ended (if it did), and those frames.
fn run_probe_held(img: &[u8], name: &str, nonce: &str, wait: bool) -> Option<(Pid, Option<i32>, Vec<u64>)> {
    let (p, held) = quiet(|| {
        let p = spawn(img, &[name, nonce])?;
        let tid = seen(p)?.task;
        let (root, _) = space_of(tid, proc::BASE)?;
        Some((p, user_frames(root)))
    })?;
    if wait {
        wait_exit(&[p], 2000);
    }
    Some((p, exit_of(p), held))
}

/// Spawn `img` and wait for it to end; its pid and how it ended.
fn run_probe(img: &[u8], name: &str, nonce: &str) -> Option<(Pid, Option<i32>)> {
    let p = spawn(img, &[name, nonce])?;
    wait_exit(&[p], 2000);
    Some((p, exit_of(p)))
}

/// Frames in use once whatever an ended task left for later has had its
/// chance to go: a few turns first (a dead task's kernel stack is freed by
/// the next task that yields). The count is `frame::stats().used`, held to
/// a drain (the cross-lab frame-count check, `coord/frames-spec.md`): with
/// interrupts off, `frame::alloc` until `None`, each frame linked through
/// its first word, then every one freed. `stats().free` must equal what the
/// drain found, `stats().used` must be `total` less that, and `stats()`
/// must read after the refill what it read
/// before. On a mismatch, the second value names both numbers.
fn frames_settled() -> (usize, Option<String>) {
    for _ in 0..4 {
        sched::yield_now();
    }
    quiet(|| {
        const END: u64 = u64::MAX;
        let before = frame::stats();
        let mut head = END;
        let mut drained = 0usize;
        while let Some(f) = frame::alloc() {
            // SAFETY: a frame just taken from the pool, reached through the HHDM.
            unsafe { paging::hhdm(f.0).as_mut_ptr::<u64>().write_volatile(head) };
            head = f.0 .0;
            drained += 1;
        }
        while head != END {
            // SAFETY: a frame of this drain, linked above.
            let next = unsafe { paging::hhdm(PhysAddr(head)).as_ptr::<u64>().read_volatile() };
            frame::free(frame::Frame(PhysAddr(head)));
            head = next;
        }
        let after = frame::stats();
        let why = if before.free != drained || before.used != before.total.wrapping_sub(drained) {
            Some(format!(
                "frame::stats() says {} in use and {} free; a drain of frame::alloc finds {drained} free, so {} in use",
                before.used,
                before.free,
                before.total.saturating_sub(drained)
            ))
        } else if after != before {
            Some(format!(
                "frame::stats() says {} in use and {} free before a drain of frame::alloc and {} in use and {} free once all {drained} frames went back",
                before.used, before.free, after.used, after.free
            ))
        } else {
            None
        };
        (before.used, why)
    })
}

// ── proc.exit.frees ──────────────────────────────────────────────────────

/// Two paths a process ends by, `exit` and a fault's kill: for each, one
/// warm-up program, then FREES_RUNS more one after another. Each holds a
/// page of text, a stack, its page tables and a PML4 while it runs; frames
/// in use may grow a little (the heap, the records nobody reaps), but by
/// fewer than one frame per program. The last of each run has its user
/// half's frames listed before it runs; once it has ended and one more
/// program has been spawned, each of them is free or that program's own,
/// so frames handed back from elsewhere cannot stand in for its teardown.
fn frees(nonce: &str) -> bool {
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{FREES_ID}: {why}"));
    };
    for (name, code, what, want) in [
        ("exit-probe", EXIT_CODE, "call exit(0)", 0),
        ("fault-probe", FAULT_CODE, "store to address 0 and are killed", 11),
    ] {
        let img = probe_image(code);
        let mut ran = 0;
        let mut u0 = 0;
        let mut held = Vec::new();
        for i in 0..=FREES_RUNS {
            let r = if i == FREES_RUNS {
                run_probe_held(&img, name, nonce, true)
            } else {
                run_probe(&img, name, nonce).map(|(p, s)| (p, s, Vec::new()))
            };
            match r {
                Some((_, Some(st), h)) if st == want => held = h,
                Some((p, st, _)) => {
                    fail(format_args!("{name}: pid {} ended with {}, not {}", p.0, status_text(st), status_text(Some(want))));
                    break;
                }
                None => {
                    fail(format_args!("{name} could not be spawned"));
                    break;
                }
            }
            if i == 0 {
                let (u, why) = frames_settled();
                u0 = u;
                if let Some(why) = why {
                    fail(format_args!("before {FREES_RUNS} programs that {what}: {why}"));
                }
            } else {
                ran += 1;
            }
        }
        if ran < FREES_RUNS {
            continue;
        }
        let (u1, why) = frames_settled();
        if let Some(why) = why {
            fail(format_args!("after {FREES_RUNS} programs that {what}: {why}"));
        }
        // One more program, spawned with interrupts off, so a kernel that
        // frees an ended space as late as the next spawn has done so; a frame
        // that program's own user half now holds is in use honestly.
        let next = run_probe_held(&img, name, nonce, false);
        let (kept, reused) = quiet(|| {
            let mine = next.as_ref().map_or(&[][..], |(_, _, h)| &h[..]);
            let kept = held.iter().filter(|&&f| !mine.contains(&f) && frame::refs(frame::Frame(PhysAddr(f))) != 0).count();
            (kept, held.iter().filter(|&&f| mine.contains(&f)).count())
        });
        if let Some((p, _, _)) = next {
            wait_exit(&[p], 2000);
        }
        note(format_args!(
            "{FREES_ID}: the last program's address space held {} frames; once it had ended and one more program was spawned, {reused} of them were that program's and {kept} were still in use",
            held.len()
        ));
        if held.is_empty() || kept != 0 {
            fail(format_args!(
                "{kept} of the {} frames the last program's address space held were still in use after it ended and the next program was spawned: the user half of an ended process was not given back",
                held.len()
            ));
        }
        note(format_args!(
            "{FREES_ID}: {FREES_RUNS} programs that {what}, one after another, after one warm-up: frames in use {u0} before, {u1} after"
        ));
        if u1 >= u0 + FREES_RUNS {
            fail(format_args!(
                "frames in use grew by {} over {FREES_RUNS} programs that {what}: when a process ends, the frames of its user half (its pages, its page tables, its PML4) do not all go back to the pool",
                u1 - u0
            ));
        }
    }
    ok
}

// ── vma.covers.prot ──────────────────────────────────────────────────────

/// The learner's `VmaList` on a list this vehicle builds and owns: Text
/// [0x400000, 0x402000) read+exec, Data [0x402000, 0x404000) and
/// [0x404000, 0x405000) read+write, a one-page gap, Data [0x406000,
/// 0x407000) read+write. `covers` must answer for every byte of the range
/// and every bit of `need`.
fn vma_covers() -> bool {
    use proc::prot::{EXEC, READ, WRITE};
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{VMA_ID}: {why}"));
    };
    let mut l = VmaList::new();
    for (lo, hi, prot, kind) in [
        (0x40_0000u64, 0x40_2000u64, READ | EXEC, VmaKind::Text),
        (0x40_2000, 0x40_4000, READ | WRITE, VmaKind::Data),
        (0x40_4000, 0x40_5000, READ | WRITE, VmaKind::Data),
        (0x40_6000, 0x40_7000, READ | WRITE, VmaKind::Data),
    ] {
        if let Err(e) = l.insert(Vma { start: VirtAddr(lo), end: VirtAddr(hi), prot, kind }) {
            fail(format_args!("VmaList::insert refused [{lo:#x}, {hi:#x}), page-aligned and overlapping nothing, with -{e}"));
            return false;
        }
    }
    let cases: [(u64, usize, u8, bool, &str); 12] = [
        (0x40_0000, 0x2000, READ, true, "a read of all of Text"),
        (0x40_0100, 0x10, WRITE, false, "a write into Text, which is read+exec: covers must ask each VMA for the bits of need"),
        (0x40_0100, 0x10, EXEC, true, "an exec inside Text"),
        (0x40_1ff0, 0x20, READ, true, "a read that runs from Text into Data (both readable)"),
        (0x40_1ff0, 0x20, EXEC, false, "an exec that runs from Text into Data, which is not executable: covers must ask every VMA the range crosses for every bit of need"),
        (0x40_2000, 0x3000, WRITE, true, "a write across the two adjacent Data VMAs"),
        (0x40_4ff0, 0x20, READ, false, "a read that runs off the end of Data into the gap: every byte counts, not only the first"),
        (0x40_5800, 0x10, READ, false, "a read inside the gap, which no VMA holds"),
        (0x40_0000, 0x7000, READ, false, "a read of the whole extent, gap included"),
        (0x40_6ff8, 0x10, READ, false, "a read past the last VMA's end"),
        (0x40_5000, 0, READ, true, "an empty range, which is covered wherever it starts"),
        (0x40_6000, usize::MAX, READ, false, "a range whose end runs past the top of the address space"),
    ];
    let mut right = 0;
    for (start, len, need, want, what) in cases {
        let got = l.covers(VirtAddr(start), len, need);
        if got == want {
            right += 1;
        } else {
            fail(format_args!("covers({start:#x}, {len:#x}, need {need}) answered {got} for {what}"));
        }
    }
    note(format_args!("{VMA_ID}: VmaList::covers on four VMAs the test built (Text, two adjacent Data, a gap, Data): {right} of {} answers right", cases.len()));
    ok
}

// ── sys.badptr.no_vma ────────────────────────────────────────────────────

/// Where the vehicle maps the probe's page: the page right after its one
/// page of text, below its stack, inside no VMA `spawn_user` records.
const NOVMA_VA: u64 = proc::BASE + 0x1000;
/// What that page holds: a whole `#` line, so a `write` that lets it out
/// does not cut into the plan.
const NOVMA_MSG: &[u8; 16] = b"\n# not in a VMA\n";
/// What the vehicle puts in the last 16 bytes of the probe's text page, for
/// the same reason: the second `write` starts there.
const TEXT_TAIL: &[u8; 16] = b"\n# end of Text \n";
/// Four calls. First `write(1, BASE+0xff0, 16)`, a read of the program's own
/// text (`TEXT_TAIL`, readable in its VMA), which must return 16; then three
/// that must each return -EFAULT (-14): `write(1, NOVMA_VA, 16)`;
/// `write(1, BASE+0xff0, 32)`, which starts in the text VMA and runs into
/// `NOVMA_VA`; `ioctl(1, TIOCGWINSZ, BASE)`, a store into the text VMA, which
/// is readable and executable but not writable. `exit(0)` when all four
/// answer so, else `exit(5)`, `exit(2)`, `exit(3)` or `exit(4)` for the first
/// that did not (nasm -f bin; each call is `mov eax, nr; mov edi, 1; mov esi,
/// a; mov edx, b; syscall; cmp rax, want; jne fail_n`, the fails each `mov
/// edi, n` then `mov eax, 60; syscall`; the first call added 2026-12-17,
/// sprint 21 #325, G4318).
const NOVMA_CODE: &[u8] = &[
    0xb8, 0x01, 0x00, 0x00, 0x00, 0xbf, 0x01, 0x00, 0x00, 0x00, 0xbe, 0xf0, 0x0f, 0x00, 0x01, 0xba, 0x10, 0x00,
    0x00, 0x00, 0x0f, 0x05, 0x48, 0x83, 0xf8, 0x10, 0x75, 0x6d, 0xb8, 0x01, 0x00, 0x00, 0x00, 0xbf, 0x01, 0x00,
    0x00, 0x00, 0xbe, 0x00, 0x10, 0x00, 0x01, 0xba, 0x10, 0x00, 0x00, 0x00, 0x0f, 0x05, 0x48, 0x83, 0xf8, 0xf2,
    0x75, 0x3c, 0xb8, 0x01, 0x00, 0x00, 0x00, 0xbf, 0x01, 0x00, 0x00, 0x00, 0xbe, 0xf0, 0x0f, 0x00, 0x01, 0xba,
    0x20, 0x00, 0x00, 0x00, 0x0f, 0x05, 0x48, 0x83, 0xf8, 0xf2, 0x75, 0x27, 0xb8, 0x10, 0x00, 0x00, 0x00, 0xbf,
    0x01, 0x00, 0x00, 0x00, 0xbe, 0x13, 0x54, 0x00, 0x00, 0xba, 0x00, 0x00, 0x00, 0x01, 0x0f, 0x05, 0x48, 0x83,
    0xf8, 0xf2, 0x75, 0x12, 0x31, 0xff, 0xeb, 0x1a, 0xbf, 0x02, 0x00, 0x00, 0x00, 0xeb, 0x13, 0xbf, 0x03, 0x00,
    0x00, 0x00, 0xeb, 0x0c, 0xbf, 0x04, 0x00, 0x00, 0x00, 0xeb, 0x05, 0xbf, 0x05, 0x00, 0x00, 0x00, 0xb8, 0x3c,
    0x00, 0x00, 0x00, 0x0f, 0x05,
];

/// Set the writable bit on every level of the walk to `va` in the space
/// rooted at `root`, and return the 4 KiB leaf's frame. The probe's text
/// page then is writable in the page tables while its VMA says it is not,
/// so a kernel that lets the `ioctl` through stores 8 bytes into it rather
/// than faulting: the row goes red and the rows after it still run.
fn text_writable(root: PhysAddr, va: u64) -> Option<u64> {
    const M: u64 = 0x000f_ffff_ffff_f000;
    let mut t = root.0;
    for shift in [39u32, 30, 21, 12] {
        let p = paging::hhdm(PhysAddr(t)).as_mut_ptr::<u64>();
        let i = ((va >> shift) & 511) as usize;
        // SAFETY: a page table of a process that has not run yet, through the HHDM.
        let e = unsafe { p.add(i).read_volatile() };
        if e & 1 == 0 || (shift != 12 && e & (1 << 7) != 0) {
            return None;
        }
        // SAFETY: as above; the space is not loaded in any CR3 yet.
        unsafe { p.add(i).write_volatile(e | 2) };
        if shift == 12 {
            return Some(e & M);
        }
        t = e & M;
    }
    None
}

/// A process whose page tables say more than its VMA list: the vehicle maps
/// one page USER, readable, at `NOVMA_VA` (in no VMA), and makes the text
/// page writable in the page tables (its VMA stays read and execute), with
/// interrupts off between `spawn_user` and both changes so the probe cannot
/// run before them. From this lab the VMA list decides what a pointer may
/// touch, for every byte of the range and for the access asked, so all three
/// of the probe's calls are refusals (-EFAULT). The page's frame is the
/// pool's: whoever tears the space down may free it.
fn no_vma(nonce: &str) -> bool {
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{NOVMA_ID}: {why}"));
    };
    let img = probe_image(NOVMA_CODE);
    let made: Result<Pid, String> = quiet(|| {
        let p = proc::spawn_user(&img, &["novma-probe", nonce]).map_err(|e| format!("proc::spawn_user(novma-probe) returned -{e}"))?;
        let Some(s) = seen(p) else {
            return Err(format!("proc::each does not list pid {}, which spawn_user returned", p.0));
        };
        if s.text.map(|(lo, hi, _)| (lo, hi)) != Some((proc::BASE, proc::BASE + 0x1000)) {
            return Err(format!(
                "pid {}'s text VMA is {:x?}, not [{:#x}, {:#x}) for a program of {} bytes",
                p.0,
                s.text,
                proc::BASE,
                proc::BASE + 0x1000,
                img.len()
            ));
        }
        let Some((root, _)) = space_of(s.task, proc::BASE) else {
            return Err(format!("pid {}'s task has no address space", p.0));
        };
        let Some(leaf) = text_writable(root, proc::BASE) else {
            return Err(format!("pid {}'s text page at {:#x} is not mapped by a 4 KiB page", p.0, proc::BASE));
        };
        // SAFETY: the probe's text frame, through the HHDM; its last 16 bytes are past the code.
        unsafe { core::ptr::copy_nonoverlapping(TEXT_TAIL.as_ptr(), paging::hhdm(PhysAddr(leaf + 0xff0)).as_mut_ptr::<u8>(), 16) };
        let Some(f) = frame::alloc() else {
            return Err(String::from("the frame pool had no frame for the probe's page"));
        };
        // SAFETY: a frame just taken from the pool, reached through the HHDM.
        unsafe { core::ptr::copy_nonoverlapping(NOVMA_MSG.as_ptr(), paging::hhdm(f.0).as_mut_ptr::<u8>(), NOVMA_MSG.len()) };
        let mapped = task::with_table(|t| {
            t.get_mut(s.task).and_then(|t| t.aspace.as_mut()).map(|a| a.map(VirtAddr(NOVMA_VA), f, paging::flags::USER).is_ok())
        });
        if mapped != Some(true) {
            frame::free(f);
            return Err(format!("the test could not map a page at {NOVMA_VA:#x} in pid {}'s address space", p.0));
        }
        Ok(p)
    });
    let p = match made {
        Ok(p) => p,
        Err(why) => {
            fail(format_args!("{why}"));
            return false;
        }
    };
    let ended = wait_exit(&[p], 2000);
    let st = exit_of(p);
    note(format_args!(
        "{NOVMA_ID}: a program calls write(1, {:#x}, 16) on its own text, write(1, {NOVMA_VA:#x}, 16) on a page mapped for it that no VMA holds, write(1, {:#x}, 32) from its text into that page, and ioctl(1, TIOCGWINSZ, {:#x}) into its text, writable in the page tables but not in its VMA: pid {} {}",
        proc::BASE + 0xff0,
        proc::BASE + 0xff0,
        proc::BASE,
        p.0,
        if ended { status_text(st) } else { String::from("did not end within 2 s") }
    ));
    if !ended {
        fail(format_args!("pid {} did not end within 2 s", p.0));
    } else if st != Some(0) {
        // exit(n) is status n << 8; a kernel that records n itself still gets the right reason.
        let which = match st.map(|v| if v & 0xff == 0 { (v >> 8) & 0xff } else { v }) {
            Some(2) => "write from a page in no VMA was not refused with -EFAULT: the pointer check answered from the page tables, not from the VMA list",
            Some(3) => "write of 32 bytes that start in the text VMA and end in a page no VMA holds was not refused with -EFAULT: the pointer check looked at the first byte, not at the whole range",
            Some(4) => "ioctl(TIOCGWINSZ) storing into the text VMA, which is not writable, was not refused with -EFAULT: the pointer check did not ask for the access the call makes",
            Some(5) => "write of 16 bytes from its own text, which its VMA lets it read, did not return 16: a call that only reads the buffer needs only read access",
            _ => "the program did not reach its exit",
        };
        fail(format_args!("pid {} ended with {}: its {which}", p.0, status_text(st)));
    }
    ok
}

// ── vma.insert.sorted ────────────────────────────────────────────────────

/// The learner's `VmaList::insert` on a list this vehicle owns: four VMAs
/// handed in an order that is not their address order, which `iter` must
/// give back lowest first; then seven ranges it must refuse and leave the list
/// as it was (four overlaps, one of them caught only by the VMA below it:
/// -EEXIST; an unaligned start, an unaligned end
/// and an empty range, each in the gap where nothing overlaps: -EINVAL);
/// then the gap itself, which touches both neighbours and overlaps neither.
fn vma_insert() -> bool {
    use proc::prot::{EXEC, READ, WRITE};
    use syscall::errno::{EEXIST, EINVAL};
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{INSERT_ID}: {why}"));
    };
    let vma = |lo: u64, hi: u64, prot: u8, kind: VmaKind| Vma { start: VirtAddr(lo), end: VirtAddr(hi), prot, kind };
    let starts = |l: &VmaList| l.iter().map(|v| v.start.0).collect::<Vec<u64>>();
    let mut l = VmaList::new();
    for (lo, hi, prot, kind) in [
        (0x40_6000u64, 0x40_7000u64, READ | WRITE, VmaKind::Data),
        (0x40_0000, 0x40_2000, READ | EXEC, VmaKind::Text),
        (0x40_4000, 0x40_5000, READ | WRITE, VmaKind::Data),
        (0x40_2000, 0x40_4000, READ | WRITE, VmaKind::Data),
    ] {
        if let Err(e) = l.insert(vma(lo, hi, prot, kind)) {
            fail(format_args!("VmaList::insert refused [{lo:#x}, {hi:#x}), page-aligned and overlapping nothing, with -{e}"));
            return false;
        }
    }
    let want4 = [0x40_0000u64, 0x40_2000, 0x40_4000, 0x40_6000];
    let got = starts(&l);
    if got.len() != want4.len() {
        fail(format_args!("after inserting four VMAs starting at 0x406000, 0x400000, 0x404000, 0x402000 in that order, iter gives {} entries, starts {got:x?}: VMAs were merged or lost, where each insert keeps its own entry", got.len()));
    } else if got != want4 {
        fail(format_args!("after inserting VMAs starting at 0x406000, 0x400000, 0x404000, 0x402000 in that order, iter gives starts {got:x?}, not lowest first"));
    }
    let refusals: [(u64, u64, i64, &str); 7] = [
        (0x40_1000, 0x40_3000, EEXIST, "a range that overlaps the end of one VMA and the start of the next"),
        (0x40_3000, 0x40_4000, EEXIST, "a range that starts inside a VMA and ends where the next one starts"),
        (0x40_6000, 0x40_7000, EEXIST, "a range equal to a VMA already there"),
        (0x40_5000, 0x40_8000, EEXIST, "a range that starts in a gap and runs over the next VMA"),
        (0x40_5800, 0x40_6000, EINVAL, "a range in a gap whose start is not page-aligned"),
        (0x40_5000, 0x40_5800, EINVAL, "a range in a gap whose end is not page-aligned"),
        (0x40_5000, 0x40_5000, EINVAL, "an empty range in a gap"),
    ];
    let mut right = 0;
    for (lo, hi, want, what) in refusals {
        let n = l.iter().count();
        match l.insert(vma(lo, hi, READ, VmaKind::Data)) {
            Err(e) if e == want => right += 1,
            Err(e) => fail(format_args!("insert of [{lo:#x}, {hi:#x}), {what}, returned -{e}, not -{want}")),
            Ok(()) => fail(format_args!("insert of [{lo:#x}, {hi:#x}), {what}, was accepted; it must be refused with -{want}")),
        }
        if l.iter().count() != n {
            fail(format_args!("insert of [{lo:#x}, {hi:#x}) changed the number of VMAs from {n} to {}", l.iter().count()));
            return false;
        }
    }
    if let Err(e) = l.insert(vma(0x40_5000, 0x40_6000, READ | WRITE, VmaKind::Data)) {
        fail(format_args!("insert of [0x405000, 0x406000), which ends where the next VMA starts and starts where the last one ends, returned -{e}: touching is not overlapping"));
    }
    let want5 = [0x40_0000u64, 0x40_2000, 0x40_4000, 0x40_5000, 0x40_6000];
    let got = starts(&l);
    if got.len() != want5.len() {
        fail(format_args!("after filling the gap at 0x405000, iter gives {} entries, starts {got:x?}, not five: the new VMA was merged with a neighbour it touches, where each insert keeps its own entry", got.len()));
    } else if got != want5 {
        fail(format_args!("after filling the gap at 0x405000, iter gives starts {got:x?}, not lowest first"));
    }
    note(format_args!(
        "{INSERT_ID}: VmaList::insert on ranges the test chose: {right} of {} refusals right; iter lowest first: {}",
        refusals.len(),
        if got == want5 { "yes" } else { "no" }
    ));
    ok
}

// ── rsp0 follows the running task (class B, TPM log 2026-10-19, B12) ─────

#[repr(C, packed)]
struct Dtr {
    limit: u16,
    base: u64,
}

// Bracket the whole image (boot/linker.ld); only their addresses matter.
extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
}

/// The TSS's `rsp0` as the CPU will use it: the GDTR's table, the 16-byte
/// TSS descriptor at selector 0x30, its base, and the field at offset 4.
/// `None` when that base is not a TSS inside the kernel image (lab 04's
/// `gdt.layout` names that case; reading it here could fault).
fn tss_rsp0() -> Option<u64> {
    let mut d = Dtr { limit: 0, base: 0 };
    // SAFETY: `sgdt` stores 10 bytes into `d`.
    unsafe { asm!("sgdt [{}]", in(reg) &mut d, options(nostack, preserves_flags)) };
    let (gdt, limit) = (d.base, d.limit);
    if (limit as u64) < 0x3f {
        return None;
    }
    // SAFETY: slots 6 and 7 lie below the limit of the table the CPU uses.
    let (lo, hi) = unsafe { (core::ptr::read_volatile((gdt as *const u64).add(6)), core::ptr::read_volatile((gdt as *const u64).add(7))) };
    let base = ((lo >> 16) & 0xff_ffff) | (((lo >> 56) & 0xff) << 24) | ((hi & 0xffff_ffff) << 32);
    let (start, end) = (core::ptr::addr_of!(__kernel_start) as u64, core::ptr::addr_of!(__kernel_end) as u64);
    if base < start || base.checked_add(104).is_none_or(|e| e > end) {
        return None;
    }
    // SAFETY: a TSS inside the kernel image; rsp0 is the u64 at offset 4.
    Some(unsafe { core::ptr::read_unaligned((base + 4) as *const u64) })
}

static RSP0_DONE: AtomicBool = AtomicBool::new(false);
static RSP0_SEEN: AtomicU64 = AtomicU64::new(0);
static RSP0_TOP: AtomicU64 = AtomicU64::new(0);

/// A kernel task: what `rsp0` holds while it runs, and its own stack's top.
fn rsp0_probe() {
    let (rsp0, top) = quiet(|| (tss_rsp0(), task::with_current(|t| t.kstack.top()).map(|v| v.0)));
    RSP0_SEEN.store(rsp0.unwrap_or(0), Ordering::SeqCst);
    RSP0_TOP.store(top.unwrap_or(0), Ordering::SeqCst);
    RSP0_DONE.store(rsp0.is_some() && top.is_some(), Ordering::SeqCst);
}

/// Lab 11's switch must leave `rsp0` (and the syscall entry's stack) at the
/// stack of the task it switches to: a trap from ring 3 lands there. Read it
/// from a kernel task of the vehicle's, before any program runs, and name
/// the cause on a `#` line when it is not that task's stack. No row changes:
/// the line is the only effect, so a kernel that is right here (or one that
/// reaches the task's stack another way) loses nothing by it.
fn rsp0_follows() {
    task::spawn(rsp0_probe);
    let mut c = Clock::new();
    while !RSP0_DONE.load(Ordering::SeqCst) && c.ms() < 500 {
        sched::yield_now();
    }
    if !RSP0_DONE.load(Ordering::SeqCst) {
        return;
    }
    let (rsp0, top) = (RSP0_SEEN.load(Ordering::SeqCst), RSP0_TOP.load(Ordering::SeqCst));
    if rsp0 != top {
        note(format_args!(
            "before the first program runs: a kernel task whose stack ends at {top:#x} runs with the TSS's rsp0 at {rsp0:#x}. Your lab 11 sched.rs does not call gdt::set_rsp0 and syscall::set_kernel_stack with the next task's stack top before task::switch, so a program's interrupts and system calls land on another task's stack"
        ));
    }
}

// ── kill.ud_gp.routed ────────────────────────────────────────────────────

/// What came out of COM1's data port while the tap was armed: an x86 I/O
/// breakpoint (CR4.DE, DR0 = 0x3F8, DR7 R/W0 = I/O) traps after every byte
/// the kernel sends there, whoever sends it, and `tap_hit` keeps the byte.
///
/// The breakpoint is a #DB (vector 1), and so is the ring-3 single-step
/// trap the #DB probe raises, which must reach the handler the learner's
/// `proc::init` installed. So the tap is not an `idt::set_handler` handler:
/// while it is armed the CPU runs on a copy of the kernel's IDT whose vector
/// 1 gate is `db_tap`, which keeps a byte when the trap is the breakpoint
/// in ring 0 and otherwise jumps to the kernel's own vector 1 entry with
/// the CPU's frame and every register as they came (ktest-32's watch, G1928).
/// A kernel that routes no #DB then panics in lab 05's default report as it
/// would with no tap, and the run ends there.
mod tap {
    use super::*;
    pub static BUF: [AtomicU8; 4096] = [const { AtomicU8::new(0) }; 4096];
    pub static LEN: AtomicUsize = AtomicUsize::new(0);
    pub static ON: AtomicBool = AtomicBool::new(false);
    pub static CR4: AtomicUsize = AtomicUsize::new(0);
    const DR7_IO: u64 = 1 | (1 << 8) | (1 << 9) | (1 << 10) | (0b10 << 16);

    /// The kernel's own vector 1 entry, from its IDT gate: where `db_tap`
    /// goes on to.
    static CHAIN_DB: AtomicU64 = AtomicU64::new(0);
    /// The copy of the kernel's IDT the tap runs on.
    static TAP_IDT: [[AtomicU64; 2]; 256] = [const { [AtomicU64::new(0), AtomicU64::new(0)] }; 256];
    /// The vector of the hook's gate in the tap's IDT, one no lab routes: a
    /// program's `int 0xa5` runs `hook_fault` in ring 0 on its own task.
    pub const HOOK_VEC: usize = 0xa5;
    /// How many times `hook_fault` came back from `mm::fault`.
    pub static HOOK_BACK: AtomicU64 = AtomicU64::new(0);

    /// The hook's gate: the nine caller-saved registers around a call to
    /// `hook_fault`, then back to ring 3 (alignment as in `db_tap`).
    #[unsafe(naked)]
    extern "C" fn hook_entry() {
        naked_asm!(
            "push rax", "push rcx", "push rdx", "push rsi", "push rdi",
            "push r8", "push r9", "push r10", "push r11",
            "cld",
            "call {f}",
            "pop r11", "pop r10", "pop r9", "pop r8",
            "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
            "iretq",
            f = sym hook_fault,
        )
    }

    /// A page fault the kernel itself took, as a #PF handler would pass it
    /// on: a ring-0 write to a present kernel page (error code 0x3, no
    /// `pf::USER`), while the program that ran `int 0xa5` is the running
    /// process. `mm::fault` returns its answer here; nothing is resolved.
    extern "C" fn hook_fault() {
        let tf = TrapFrame { regs: [0; 15], vector: 14, error: pf::PRESENT | pf::WRITE, rip: 0, cs: 0x08, rflags: 0x2, rsp: 0, ss: 0x10 };
        let _ = mm::fault(VirtAddr(KADDR), pf::PRESENT | pf::WRITE, &tf);
        HOOK_BACK.fetch_add(1, Ordering::SeqCst);
    }

    /// The kernel's IDTR, as `arm` found it.
    static OLD_BASE: AtomicU64 = AtomicU64::new(0);
    static OLD_LIMIT: AtomicU64 = AtomicU64::new(0);

    #[repr(C, packed)]
    struct Dtr {
        limit: u16,
        base: u64,
    }

    /// The tap's #DB gate. A #DB pushes no error code, so on entry the stack
    /// holds rip, cs, rflags, rsp, ss. The nine caller-saved registers go on
    /// top (the CPU aligned rsp to 16 before its five pushes, so after nine
    /// more the call below is aligned as the C ABI wants), `tap_hit` reads
    /// them through rdi, and its answer picks the way out: `iretq` for a
    /// byte kept, else the kernel's entry. `pop` leaves the flags `test` set.
    #[unsafe(naked)]
    extern "C" fn db_tap() {
        naked_asm!(
            "push rax", "push rcx", "push rdx", "push rsi", "push rdi",
            "push r8", "push r9", "push r10", "push r11",
            "mov rdi, rsp",
            "cld",
            "call {hit}",
            "test rax, rax",
            "pop r11", "pop r10", "pop r9", "pop r8",
            "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
            "jz 2f",
            "iretq",
            "2:",
            "jmp qword ptr [rip + {chain}]",
            hit = sym tap_hit,
            chain = sym CHAIN_DB,
        )
    }

    /// `db_tap`'s test, on the registers it saved: `s[8]` rax, `s[5]` rsi,
    /// then the CPU's frame, `s[9]` rip and `s[10]` cs. The breakpoint in
    /// ring 0 while armed (DR6.B0): keep the byte, clear DR6, answer 1. Any
    /// other #DB: 0, and DR6 is left for the kernel's handler. The trap comes
    /// after the instruction, so the byte is still where `out dx, al` (or
    /// `outsb`) took it from.
    extern "C" fn tap_hit(s: *const u64) -> u64 {
        // SAFETY: `db_tap` passes its own stack: nine registers, then the
        // CPU's five-word frame.
        let (rax, rsi, rip, cs) = unsafe { (*s.add(8), *s.add(5), *s.add(9), *s.add(10)) };
        let dr6: u64;
        // SAFETY: reading DR6 has no side effect.
        unsafe { asm!("mov {}, dr6", out(reg) dr6, options(nomem, nostack, preserves_flags)) };
        if dr6 & 1 == 0 || cs & 3 != 0 || !ON.load(Ordering::SeqCst) {
            return 0;
        }
        // SAFETY: the last byte of the kernel instruction that just ran.
        let op = unsafe { ((rip - 1) as *const u8).read_volatile() };
        let byte = match op {
            0xee => Some(rax as u8),
            // SAFETY: outsb read the byte at rsi and moved rsi past it.
            0x6e => Some(unsafe { ((rsi - 1) as *const u8).read_volatile() }),
            _ => None,
        };
        if let Some(b) = byte {
            let i = LEN.fetch_add(1, Ordering::SeqCst);
            if i < BUF.len() {
                BUF[i].store(b, Ordering::Relaxed);
            }
        }
        // SAFETY: clearing DR6's sticky bits touches nothing else.
        unsafe { asm!("xor {t:e}, {t:e}", "mov dr6, {t}", t = out(reg) _, options(nomem, nostack, preserves_flags)) };
        1
    }

    /// An interrupt gate's two words for `h` on IST 0, keeping `lo`'s
    /// selector and its type, DPL and present bits (40-47) and replacing the
    /// offset: what the old `idt::set_handler(1, on_db, 0)` wrote.
    fn gate_to(lo: u64, h: u64) -> (u64, u64) {
        // IST 0, never the learner's: the tap's #DB nests in kill paths, and on their IST it restarts at the top, over the outer frame.
        ((h & 0xffff) | (lo & 0x0000_ff00_ffff_0000) | ((h >> 16) & 0xffff) << 48, h >> 32)
    }

    /// The offset a gate's two words name.
    fn gate_offset(lo: u64, hi: u64) -> u64 {
        (lo & 0xffff) | ((lo >> 48) & 0xffff) << 16 | (hi & 0xffff_ffff) << 32
    }

    /// With interrupts off: load a copy of the kernel's IDT whose vector 1
    /// gate is `db_tap`, chained to the kernel's own entry, then turn the
    /// breakpoint on.
    pub fn arm() {
        LEN.store(0, Ordering::SeqCst);
        ON.store(true, Ordering::SeqCst);
        let mut old = Dtr { limit: 0, base: 0 };
        // SAFETY: sidt stores 10 bytes into `old`.
        unsafe { asm!("sidt [{}]", in(reg) &mut old, options(nostack, preserves_flags)) };
        let (base, limit) = (old.base, old.limit as usize);
        OLD_BASE.store(base, Ordering::SeqCst);
        OLD_LIMIT.store(limit as u64, Ordering::SeqCst);
        for (v, g) in TAP_IDT.iter().enumerate() {
            let (lo, hi) = if v * 16 + 15 <= limit {
                // SAFETY: the gate lies inside the loaded IDT's limit; a read.
                unsafe {
                    let p = (base as *const u64).add(v * 2);
                    (core::ptr::read_volatile(p), core::ptr::read_volatile(p.add(1)))
                }
            } else {
                (0, 0)
            };
            g[0].store(lo, Ordering::Relaxed);
            g[1].store(hi, Ordering::Relaxed);
        }
        let (lo, hi) = (TAP_IDT[1][0].load(Ordering::Relaxed), TAP_IDT[1][1].load(Ordering::Relaxed));
        CHAIN_DB.store(gate_offset(lo, hi), Ordering::SeqCst);
        // The hook: an interrupt gate a program may raise (DPL 3), IST 0, the
        // kernel's code selector from its vector 1 gate.
        let h = hook_entry as extern "C" fn() as usize as u64;
        TAP_IDT[HOOK_VEC][0].store((h & 0xffff) | (lo & 0xffff_0000) | 0xee << 40 | ((h >> 16) & 0xffff) << 48, Ordering::Relaxed);
        TAP_IDT[HOOK_VEC][1].store(h >> 32, Ordering::Relaxed);
        let (lo, hi) = gate_to(lo, db_tap as extern "C" fn() as usize as u64);
        TAP_IDT[1][0].store(lo, Ordering::Relaxed);
        TAP_IDT[1][1].store(hi, Ordering::Relaxed);
        let new = Dtr { limit: 256 * 16 - 1, base: TAP_IDT.as_ptr() as u64 };
        // SAFETY: the copy holds every gate of the kernel's table, its vector
        // 1 gate chained to the kernel's own entry; CR4.DE turns DR7's R/W =
        // 10 into an I/O breakpoint; DR0 names the port; nothing else the
        // kernel relies on changes.
        unsafe {
            asm!("lidt [{}]", in(reg) &new, options(readonly, nostack, preserves_flags));
            let cr4: u64;
            asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
            CR4.store(cr4 as usize, Ordering::SeqCst);
            asm!(
                "mov cr4, {c}", "mov dr0, {p}", "xor {t:e}, {t:e}", "mov dr6, {t}", "mov dr7, {d}",
                c = in(reg) cr4 | (1 << 3), p = in(reg) 0x3f8u64, d = in(reg) DR7_IO, t = out(reg) _,
                options(nomem, nostack, preserves_flags)
            );
        }
    }

    /// Off again, and the kernel's own IDT back; the bytes caught, in order.
    pub fn disarm() -> Vec<u8> {
        let old = Dtr { limit: OLD_LIMIT.load(Ordering::SeqCst) as u16, base: OLD_BASE.load(Ordering::SeqCst) };
        // SAFETY: DR7 = 0 turns the breakpoint off; CR4 goes back as it was;
        // the IDTR is the kernel's own, as `arm` read it.
        unsafe {
            asm!(
                "xor {t:e}, {t:e}", "mov dr7, {t}", "mov dr6, {t}", "mov cr4, {c}",
                t = out(reg) _, c = in(reg) CR4.load(Ordering::SeqCst) as u64,
                options(nomem, nostack, preserves_flags)
            );
            asm!("lidt [{}]", in(reg) &old, options(readonly, nostack, preserves_flags));
        }
        ON.store(false, Ordering::SeqCst);
        let n = LEN.load(Ordering::SeqCst).min(BUF.len());
        BUF[..n].iter().map(|b| b.load(Ordering::Relaxed)).collect()
    }
}

/// One probe of `routed`: a program of a few instructions that raises one
/// exception in ring 3, and the kill it must end in.
struct Probe {
    name: &'static str,
    code: &'static [u8],
    /// What the program does, for the notes.
    does: &'static str,
    vec: &'static str,
    reason: &'static str,
    /// Where the kill line's rip must point, from the program's entry.
    rip_off: u64,
    /// Why there, for a note naming the rip field.
    rip_why: &'static str,
    sig: i32,
    sig_name: &'static str,
    /// The kill the program may end in instead, when the CPU raises nothing
    /// and the instruction after the one that should have trapped runs.
    fallback: Option<Fallback>,
}

/// A probe's other accepted ending: the `ud2` its code ends in.
struct Fallback {
    vec: &'static str,
    reason: &'static str,
    rip_off: u64,
    sig: i32,
    sig_name: &'static str,
    /// The note that says which ending it was.
    why: &'static str,
}

/// The four exceptions a program can raise in ring 3 under every QEMU the
/// course supports (8.2.2, 10.2.1, 11.1.1, TCG; G1897's measurements,
/// 2026-11-02). #SS and #XM are routed too (CONTRACT §A.6) but TCG raises
/// neither: a stack access at a non-canonical address is a #GP on 10.2.1 and
/// 11.1.1 and a #PF on 8.2.2, and an unmasked SSE exception sets its MXCSR
/// flag and traps nowhere. `int1` is a #DB on 10.2.1 and 11.1.1 but a #UD on
/// 8.2.2, so the #DB probe sets TF instead. The fifth probe is a tripwire
/// for #XM (G1996): it unmasks the SSE divide-by-zero exception, divides by
/// zero and then runs `ud2`, so on TCG it ends as a `ud` kill at the `ud2`
/// and on a CPU that raises #XM as an `xm` kill at the `divss`; either is a
/// kill, and a `proc::init` that leaves vector 19 out panics there. #SS has
/// no probe: TCG turns every stack fault into a #GP or a #PF, so a probe
/// would have to accept `gp`, which a kernel folding #SS into #GP also gives.
/// Such a probe would also have to accept a #PF on 8.2.2, and would not catch
/// folding: it would only catch an omitted vector 12 on a CPU that raises #SS.
const PROBES: [Probe; 5] = [
    Probe {
        name: "ud-probe",
        code: &[0x0f, 0x0b],
        does: "whose first instruction is ud2",
        vec: "#UD (vector 6)",
        reason: "ud",
        rip_off: 0,
        rip_why: "the rip of the instruction that faulted, from the trap frame",
        sig: 4,
        sig_name: "SIGILL",
        fallback: None,
    },
    Probe {
        name: "gp-probe",
        code: &[0xf4],
        does: "whose first instruction is hlt",
        vec: "#GP (vector 13)",
        reason: "gp",
        rip_off: 0,
        rip_why: "the rip of the instruction that faulted, from the trap frame",
        sig: 11,
        sig_name: "SIGSEGV",
        fallback: None,
    },
    // xor ecx, ecx; div ecx
    Probe {
        name: "de-probe",
        code: &[0x31, 0xc9, 0xf7, 0xf1],
        does: "that divides by zero (div ecx, ecx = 0)",
        vec: "#DE (vector 0)",
        reason: "de",
        rip_off: 2,
        rip_why: "the rip of the instruction that faulted, from the trap frame",
        sig: 8,
        sig_name: "SIGFPE",
        fallback: None,
    },
    // pushfq; or qword [rsp], 0x100; popfq; nop; ud2. TF set by popfq traps
    // after the instruction that follows it: the frame's rip is past the nop.
    Probe {
        name: "db-probe",
        code: &[0x9c, 0x48, 0x81, 0x0c, 0x24, 0x00, 0x01, 0x00, 0x00, 0x9d, 0x90, 0x0f, 0x0b],
        does: "that sets TF (pushfq; orq $0x100, (%rsp); popfq; nop)",
        vec: "#DB (vector 1)",
        reason: "db",
        rip_off: 11,
        rip_why: "the rip in the trap frame, the instruction after the one that trapped (a #DB is a trap)",
        sig: 5,
        sig_name: "SIGTRAP",
        fallback: None,
    },
    // push 0x1d00; ldmxcsr [rsp] (ZE unmasked); mov eax, 1;
    // cvtsi2ss xmm0, eax; xorps xmm1, xmm1; divss xmm0, xmm1; ud2
    Probe {
        name: "xm-probe",
        code: &[
            0x68, 0x00, 0x1d, 0x00, 0x00, 0x0f, 0xae, 0x14, 0x24, 0xb8, 0x01, 0x00, 0x00, 0x00, 0xf3, 0x0f, 0x2a,
            0xc0, 0x0f, 0x57, 0xc9, 0xf3, 0x0f, 0x5e, 0xc1, 0x0f, 0x0b,
        ],
        does: "that divides by zero in SSE with the exception unmasked (divss), then runs ud2",
        vec: "#XM (vector 19)",
        reason: "xm",
        rip_off: 21,
        rip_why: "the rip of the instruction that faulted, from the trap frame",
        sig: 8,
        sig_name: "SIGFPE",
        fallback: Some(Fallback {
            vec: "#UD (vector 6)",
            reason: "ud",
            rip_off: 25,
            sig: 4,
            sig_name: "SIGILL",
            why: "the CPU raised no #XM (TCG never does) and the ud2 after the divss was killed",
        }),
    },
];

/// `int 0xa5` (the tap's hook: a ring-0 page fault taken on this program's
/// task), then exit(0).
const HOOK_CODE: &[u8] = &[0xcd, 0xa5, 0xb8, 0x3c, 0, 0, 0, 0x31, 0xff, 0x0f, 0x05];

/// The programs of `PROBES`, run one at a time while the tap is armed. Each
/// must end killed with §A.6's line — its pid, the reason its vector names,
/// rip from the trap frame, addr 0 — and the signal `wait4` will report.
/// The expected line never goes on the wire from here; a field that differs
/// is named, never shown.
fn routed(nonce: &str) -> bool {
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{ROUTED_ID}: {why}"));
    };
    let entry = proc::BASE + 120;
    for pr in &PROBES {
        let (name, vec) = (pr.name, pr.vec);
        let img = probe_image(pr.code);
        let p = quiet(|| {
            tap::arm();
            let p = proc::spawn_user(&img, &[name, nonce]);
            if p.is_err() {
                tap::disarm();
            }
            p
        });
        let p = match p {
            Ok(p) => p,
            Err(e) => {
                fail(format_args!("proc::spawn_user({name}) returned -{e}"));
                continue;
            }
        };
        let ended = wait_exit(&[p], 2000);
        let cap = quiet(tap::disarm);
        let st = exit_of(p);
        note(format_args!(
            "{ROUTED_ID}: a program {}: pid {} {}",
            pr.does,
            p.0,
            if ended { status_text(st) } else { String::from("did not end within 2 s") }
        ));
        if !ended {
            fail(format_args!("pid {} did not end within 2 s of a {vec} in ring 3: the handler proc::init installs did not end the process", p.0));
            continue;
        }
        let text = String::from_utf8_lossy(&cap);
        let line = text.split('\n').map(|l| l.trim_end_matches('\r')).find(|l| l.starts_with("kill:"));
        // The kill this run is held to: the probe's own, or its fallback's
        // when the kill line names the fallback's reason, so every note below
        // names the trap that happened. Any other reason is held to the probe's.
        let got = line.and_then(|l| l.split(' ').find_map(|f| f.strip_prefix("reason=")));
        let (vec, reason, rip_off, rip_why, sig, sig_name) = match &pr.fallback {
            Some(f) if got == Some(f.reason) => {
                note(format_args!("{ROUTED_ID}: {name}: {}", f.why));
                (f.vec, f.reason, f.rip_off, "the rip of the ud2, from the trap frame", f.sig, f.sig_name)
            }
            _ => (vec, pr.reason, pr.rip_off, pr.rip_why, pr.sig, pr.sig_name),
        };
        if st != Some(sig) {
            fail(format_args!(
                "pid {} ended with {}, not killed by signal {sig} ({sig_name}): a {vec} kill reports {sig}",
                p.0,
                status_text(st),
            ));
        }
        let Some(line) = line else {
            fail(format_args!("no kill line came out on the serial port while pid {} ended: the {vec} did not reach proc::kill", p.0));
            continue;
        };
        let fields: Vec<&str> = line.split(' ').collect();
        let want = [
            format!("pid={}", p.0),
            format!("reason={reason}"),
            format!("rip={:#x}", entry + rip_off),
            String::from("addr=0x0"),
        ];
        let why = [
            "the pid of the process that ran the instruction",
            "the reason the vector names",
            rip_why,
            "0: only a page fault has a faulting address",
        ];
        if fields.len() != 5 || fields[0] != "kill:" {
            fail(format_args!("after the {vec}, the kill line has {} space-separated fields, not the kill line's five", fields.len()));
        } else {
            for i in 0..4 {
                if fields[i + 1] != want[i].as_str() {
                    let key = want[i].split('=').next().unwrap_or("");
                    fail(format_args!("after the {vec}, the kill line's {key} field is not {}", why[i]));
                }
            }
        }
    }
    // A page fault the kernel takes in ring 0 while a process runs is the
    // kernel's, never the program's: `mm::fault` must hand the `Kill` back
    // and the program must go on to its exit(0).
    let img = probe_image(HOOK_CODE);
    let back0 = tap::HOOK_BACK.load(Ordering::SeqCst);
    let p = quiet(|| {
        tap::arm();
        let p = proc::spawn_user(&img, &["kfault-probe", nonce]);
        if p.is_err() {
            tap::disarm();
        }
        p
    });
    match p {
        Err(e) => fail(format_args!("proc::spawn_user(kfault-probe) returned -{e}")),
        Ok(p) => {
            let ended = wait_exit(&[p], 2000);
            let _ = quiet(tap::disarm);
            let st = exit_of(p);
            let back = tap::HOOK_BACK.load(Ordering::SeqCst) - back0;
            note(format_args!(
                "{ROUTED_ID}: a program during which the kernel takes a page fault in ring 0 (mm::fault for a write to {KADDR:#x}, error code 0x3: present, write, not user): pid {} {}; mm::fault returned {back} time(s)",
                p.0,
                if ended { status_text(st) } else { String::from("did not end within 2 s") }
            ));
            if !ended {
                fail(format_args!("pid {} did not end within 2 s", p.0));
            } else if st != Some(0) {
                fail(format_args!(
                    "pid {} ended with {}, not exit(0): a page fault the kernel took in ring 0 (no pf::USER in its error code) ended the process that was running, where mm::fault returns the Kill to its caller",
                    p.0,
                    status_text(st)
                ));
            }
        }
    }
    ok
}

// ── proc.spawn.refuses ───────────────────────────────────────────────────

/// `E2BIG` (7), Linux's errno for arguments that do not fit.
const E2BIG: i64 = 7;

/// One image `spawn_user` must refuse: the PT_LOAD and entry it carries.
struct BadImage {
    name: &'static str,
    /// What is wrong with it, for the notes.
    what: &'static str,
    entry: u64,
    off: u64,
    va: u64,
    filesz: u64,
    memsz: u64,
}

/// Four images, each breaking one rule of the flat image (lesson: one
/// PT_LOAD, at file offset 0, placed at `BASE`, `p_filesz == p_memsz`, the
/// entry inside it) and keeping the others.
const BAD_IMAGES: [BadImage; 4] = [
    BadImage {
        name: "vaddr-probe",
        what: "whose one PT_LOAD is placed at BASE + 0x1000, not at BASE",
        entry: proc::BASE + 0x1200,
        off: 0,
        va: proc::BASE + 0x1000,
        filesz: 0x2000,
        memsz: 0x2000,
    },
    BadImage {
        name: "offset-probe",
        what: "whose one PT_LOAD starts at file offset 0x1000, not 0",
        entry: proc::BASE + 0x200,
        off: 0x1000,
        va: proc::BASE,
        filesz: 0x1000,
        memsz: 0x1000,
    },
    BadImage {
        name: "memsz-probe",
        what: "whose one PT_LOAD has p_memsz 0x3000 and p_filesz 0x2000",
        entry: proc::BASE + 0x200,
        off: 0,
        va: proc::BASE,
        filesz: 0x2000,
        memsz: 0x3000,
    },
    BadImage {
        name: "entry-probe",
        what: "whose e_entry, BASE + 0x3000, lies past the end of its one PT_LOAD",
        entry: proc::BASE + 0x3000,
        off: 0,
        va: proc::BASE,
        filesz: 0x2000,
        memsz: 0x2000,
    },
];

/// An 8 KiB image: the ELF header, two program headers — a PT_INTERP naming
/// "/lib/ld.so" first, then the PT_LOAD `b` describes — and exit(0) at file
/// offsets 0x200 and 0x1200, where each image's entry lands when it is
/// mapped from file offset 0 at `BASE`. Lab 12's flat image reads only
/// PT_LOADs; from lab 13 a program that asks for an interpreter is refused
/// (lab 13's lesson), so every later kernel refuses all four as well.
fn bad_image(b: &BadImage) -> Vec<u8> {
    let mut v = alloc::vec![0u8; 0x2000];
    let mut put = |off: usize, x: u64, k: usize| v[off..off + k].copy_from_slice(&x.to_le_bytes()[..k]);
    put(0, 0x0101_0246_4c45_7f, 7); // \x7fELF, 64-bit, little-endian, version 1
    put(16, 2, 2); // ET_EXEC
    put(18, 0x3e, 2); // x86-64
    put(20, 1, 4);
    put(24, b.entry, 8);
    put(32, 64, 8); // e_phoff
    put(52, 64, 2); // e_ehsize
    put(54, 56, 2); // e_phentsize
    put(56, 2, 2); // e_phnum
    put(64, 3, 4); // PT_INTERP
    put(68, 4, 4); // R
    put(72, 0x180, 8);
    put(80, proc::BASE + 0x180, 8);
    put(88, proc::BASE + 0x180, 8);
    put(96, 11, 8);
    put(104, 11, 8);
    put(112, 1, 8);
    put(120, 1, 4); // PT_LOAD
    put(124, 5, 4); // R X
    put(128, b.off, 8);
    put(136, b.va, 8);
    put(144, b.va, 8);
    put(152, b.filesz, 8);
    put(160, b.memsz, 8);
    put(168, 0x1000, 8);
    v[0x180..0x18b].copy_from_slice(b"/lib/ld.so\0");
    v[0x200..0x200 + EXIT_CODE.len()].copy_from_slice(EXIT_CODE);
    v[0x1200..0x1200 + EXIT_CODE.len()].copy_from_slice(EXIT_CODE);
    v
}

/// The argv string of the last refusal: 40 KiB, more than a stack page and
/// more than lab 13's 32 KiB for arguments, so every lab's kernel refuses it.
static BIG_ARG: [u8; 40 * 1024] = [b'x'; 40 * 1024];

/// The argv string of the spawn that must succeed, beside the name
/// "fit-probe": the strings and the vector come to 3,583 bytes as lab 12's
/// reference counts them (the strings with their zero bytes, 3,511; seven
/// words, 56; its 16 spare), 513 under the stack's top page, so a kernel
/// that counts the block a little differently still fits it; far under
/// lab 13's 32 KiB, so every later kernel accepts it too.
static FIT_ARG: [u8; 3500] = [b'y'; 3500];

/// The pool's free frames, counted by a drain (as `frames_settled` does):
/// `frame::alloc` until `None`, each frame linked through its first word,
/// then every one freed. Called with interrupts off.
fn free_by_drain() -> usize {
    const END: u64 = u64::MAX;
    let mut head = END;
    let mut drained = 0usize;
    while let Some(f) = frame::alloc() {
        // SAFETY: a frame just taken from the pool, reached through the HHDM.
        unsafe { paging::hhdm(f.0).as_mut_ptr::<u64>().write_volatile(head) };
        head = f.0 .0;
        drained += 1;
    }
    while head != END {
        // SAFETY: a frame of this drain, linked above.
        let next = unsafe { paging::hhdm(PhysAddr(head)).as_ptr::<u64>().read_volatile() };
        frame::free(frame::Frame(PhysAddr(head)));
        head = next;
    }
    drained
}

/// The spawn the frames are counted around, once a first call of the same
/// spawn has been refused (whatever the heap grew to hold a copy of the
/// image or argv then stays grown, and is not the spawn's): interrupts off
/// from the count before it to the count after. Its result and the free
/// frames before and after.
fn counted(img: &[u8], argv: &[&str]) -> (Result<Pid, i64>, usize, usize) {
    quiet(|| {
        let before = free_by_drain();
        let r = proc::spawn_user(img, argv);
        let after = free_by_drain();
        (r, before, after)
    })
}

/// What the four images did: how many were refused with the right errno,
/// how many were refused when spawned a second time, and how many of those
/// second refusals changed the free frames.
struct ImagesSeen {
    right: usize,
    again: usize,
    kept: usize,
}

/// The row's last note: what the program with the argv that fits did, what
/// the four images did, and what became of the big argv (`big`, after "the
/// N-byte argv"). Printed with interrupts off, as every line of a run that
/// ends here is.
fn spawn_summary(ran: bool, im: &ImagesSeen, big: core::fmt::Arguments) {
    use syscall::errno::ENOEXEC;
    ktap::note(format_args!(
        "{SPAWN_ID}: the program with the {}-byte argv {}; {} of the 4 images it must refuse were refused with -{ENOEXEC}, and of the {} refused a second time {} changed the free frames; the {}-byte argv {big}",
        FIT_ARG.len(),
        if ran { "ran to exit(0)" } else { "did not run to exit(0)" },
        im.right,
        im.again,
        im.kept,
        BIG_ARG.len()
    ));
}

/// First an argv that fits the stack's top page with room to spare, which
/// must be accepted and run to exit(0); then four images `spawn_user` must
/// refuse with -ENOEXEC, each refused image spawned once more with the free
/// frames counted around that second refusal; then an argv too large for the stack's top page,
/// refused with -E2BIG and spawned twice: the second refusal must leave the
/// free frames as they were. The big argv comes last in the run: a kernel
/// that accepts it has written 40 KiB from one stack frame, so the row is
/// printed at once and the run ends there, interrupts off.
fn spawn_refuses(nonce: &str) -> bool {
    use syscall::errno::ENOEXEC;
    let mut ok = true;
    let mut fail = |why: core::fmt::Arguments| {
        ok = false;
        note(format_args!("{SPAWN_ID}: {why}"));
    };
    // A kernel that refuses this, or whose program does not end in exit(0),
    // loses this row only: the refusals below still run.
    let fit = core::str::from_utf8(&FIT_ARG).unwrap_or("y");
    let ran = match quiet(|| proc::spawn_user(&probe_image(EXIT_CODE), &["fit-probe", fit])) {
        Err(e) => {
            fail(format_args!(
                "a program whose argv holds one string of {} bytes, which fits the stack's top page, was refused with -{e}",
                FIT_ARG.len()
            ));
            false
        }
        Ok(p) => {
            wait_exit(&[p], 2000);
            let s = exit_of(p);
            if s != Some(0) {
                fail(format_args!(
                    "a program whose argv holds one string of {} bytes, which fits the stack's top page, was accepted as pid {}; it calls exit(0), and it shows {}",
                    FIT_ARG.len(),
                    p.0,
                    status_text(s)
                ));
            }
            s == Some(0)
        }
    };
    // What its ended task left for later goes before any frame is counted below.
    for _ in 0..4 {
        sched::yield_now();
    }
    // The four images are built once, before the first is spawned, and kept
    // until the second pass is over: whatever the kernel's heap grows to while
    // it refuses them, it grows in the first pass, outside every count.
    let imgs: Vec<Vec<u8>> = BAD_IMAGES.iter().map(bad_image).collect();
    let mut refused = [false; 4];
    let mut images = ImagesSeen { right: 0, again: 0, kept: 0 };
    for (i, b) in BAD_IMAGES.iter().enumerate() {
        let argv = [b.name, nonce];
        match quiet(|| proc::spawn_user(&imgs[i], &argv)) {
            Ok(p) => {
                fail(format_args!("a program {} was accepted as pid {}; it is refused with -{ENOEXEC}", b.what, p.0));
                wait_exit(&[p], 2000);
                continue;
            }
            Err(e) if e != ENOEXEC => fail(format_args!("a program {} was refused with -{e}, not -{ENOEXEC}", b.what)),
            Err(_) => images.right += 1,
        }
        refused[i] = true;
    }
    // Each image refused above is spawned once more, interrupts off from the
    // first count to the last: a drain before the first, then one after each
    // spawn, so each second refusal is held to the frames free just before it.
    let again = quiet(|| {
        let mut out = [None, None, None, None];
        let mut before = free_by_drain();
        for (i, b) in BAD_IMAGES.iter().enumerate() {
            if refused[i] {
                let r = proc::spawn_user(&imgs[i], &[b.name, nonce]);
                let after = free_by_drain();
                out[i] = Some((r, before, after));
                before = after;
            }
        }
        out
    });
    drop(imgs);
    const NTH: [&str; 4] = ["first", "second", "third", "fourth"];
    for (i, a) in again.into_iter().enumerate() {
        match a {
            Some((Ok(p), _, _)) => {
                fail(format_args!("a program {} was refused once, then accepted as pid {}; it is refused with -{ENOEXEC}", BAD_IMAGES[i].what, p.0));
                wait_exit(&[p], 2000);
            }
            Some((Err(_), before, after)) => {
                images.again += 1;
                if before != after {
                    images.kept += 1;
                    fail(format_args!(
                        "refusing the {} of the 4 images it must refuse a second time left {after} frames free where {before} were free before: a refused spawn gives back every frame it took",
                        NTH[i]
                    ));
                }
            }
            None => {}
        }
    }
    let img = probe_image(EXIT_CODE);
    let big = core::str::from_utf8(&BIG_ARG).unwrap_or("x");
    let argv = ["e2big-probe", big];
    let on = irq_off();
    let r = proc::spawn_user(&img, &argv);
    if let Ok(p) = r {
        // Interrupts stay off: what the spawn wrote past the stack's frame is never run on.
        ktap::note(format_args!(
            "{SPAWN_ID}: a program whose argv holds one string of {} bytes was accepted as pid {}; it is refused with -{E2BIG}",
            BIG_ARG.len(),
            p.0
        ));
        spawn_summary(ran, &images, format_args!("was accepted as pid {}, and the run ends here", p.0));
        kernel::kprintln!("not ok {N_SPAWN} - {SPAWN_ID}");
        ktap::end();
        halt()
    }
    irq_restore(on);
    let tail = match r {
        Err(e) if e != E2BIG => {
            fail(format_args!("a program whose argv holds one string of {} bytes was refused with -{e}, not -{E2BIG}", BIG_ARG.len()));
            format!("was refused with -{e}, so it was not spawned again and no frame was counted")
        }
        _ => match counted(&img, &argv) {
            (Ok(p), _, _) => {
                // As above: nothing runs after this.
                quiet(|| {
                    ktap::note(format_args!("{SPAWN_ID}: a program whose argv holds one string of {} bytes was refused once, then accepted as pid {}", BIG_ARG.len(), p.0));
                    spawn_summary(ran, &images, format_args!("was refused with -{E2BIG}, then accepted as pid {}, and the run ends here", p.0));
                    kernel::kprintln!("not ok {N_SPAWN} - {SPAWN_ID}");
                    ktap::end();
                });
                halt()
            }
            (Err(e), before, after) => {
                let twice = if e == E2BIG { format!("with -{E2BIG} twice") } else { format!("with -{E2BIG}, then with -{e}") };
                if before != after {
                    fail(format_args!(
                        "refusing a program whose argv holds one string of {} bytes left {after} frames free where {before} were free before: a refused spawn gives back every frame it took",
                        BIG_ARG.len()
                    ));
                    format!("was refused {twice}, and its second refusal left {after} frames free where {before} were")
                } else {
                    format!("was refused {twice}, and its second refusal left the free frames as they were")
                }
            }
        },
    };
    quiet(|| spawn_summary(ran, &images, format_args!("{tail}")));
    ok
}

// ── The spinners ─────────────────────────────────────────────────────────

/// What the reporter's own stack says about its row: its line buffer holds
/// the row it last wrote. `Some(true)` = `ok`, `Some(false)` = `not ok`.
fn reporter_row(tid: Tid) -> Option<bool> {
    let needle = format!("ok {N_REGS} - {REGS_ID}");
    let mut found = None;
    for k in 1..=2u64 {
        let Some((_, Some(pa))) = space_of(tid, proc::STACK_TOP - k * 4096) else { continue };
        // SAFETY: a stack frame of a live process (it never exits), read
        // through the HHDM; it may change under us, which only delays the find.
        let page = unsafe { core::slice::from_raw_parts(paging::hhdm(PhysAddr(pa & !0xfff)).as_ptr::<u8>(), 4096) };
        if let Some(at) = page.windows(needle.len()).position(|w| w == needle.as_bytes()) {
            found = Some(!(at >= 4 && &page[at - 4..at] == b"not "));
        }
    }
    found
}

/// Spawn the reporter and the noise instance; keep taking turns (yielding)
/// while they spin, until the reporter has written its row and had a few
/// more slices to send it. Returns the verdict of `kill.spin.preempted` and
/// whether the reporter's row was seen.
fn spinners(nonce: &str) -> (bool, bool) {
    let mut ok = true;
    let fail = |ok: &mut bool, why: core::fmt::Arguments| {
        *ok = false;
        note(format_args!("{SPIN_ID}: {why}"));
    };
    let idx = format!("{N_REGS}");
    let (r, n) = quiet(|| (spawn(SPIN, &["hostile-spin", nonce, &idx]), spawn(SPIN, &["hostile-spin", nonce, "0", "noise"])));
    let (Some(r), Some(n)) = (r, n) else {
        fail(&mut ok, format_args!("the two hostile-spin processes could not both be spawned"));
        return (false, false);
    };
    let Some(rt) = seen(r).map(|s| s.task) else {
        fail(&mut ok, format_args!("proc::each does not list the reporter (pid {})", r.0));
        return (false, false);
    };
    let mut c = Clock::new();
    let (sw0, t0) = quiet(|| (sched::switches(), ticks()));
    let mut last = 0u64;
    let (mut turns, mut max_gap) = (0u64, 0u64);
    let mut row_at = None;
    // Every wait for a turn, the first 512: the verdict is on their median,
    // which a host that stalls this machine now and then does not move (a
    // stall is one long wait among many short ones); a kernel that lets a
    // spinner keep the CPU past its tick makes most waits long.
    let mut gaps: Vec<u64> = Vec::with_capacity(512);
    // And the time inside each `yield_now` call alone, for the floor: the
    // look for the reporter's row below is this task's own work, and the
    // host's load stretches it.
    let mut away: Vec<u64> = Vec::with_capacity(512);
    loop {
        let before = c.us();
        sched::yield_now();
        let now = c.us();
        if away.len() < away.capacity() {
            away.push(now - before);
        }
        turns += 1;
        max_gap = max_gap.max(now - last);
        if gaps.len() < gaps.capacity() {
            gaps.push(now - last);
        }
        last = now;
        if row_at.is_none() && reporter_row(rt).is_some() {
            row_at = Some(now);
        }
        // 50 ms after the row is in its buffer (it has had its slices to send
        // it), and not before this task has had its 20 turns: a reporter that
        // finishes early must not cut kill.spin.preempted's window short.
        if (turns >= 20 && row_at.is_some_and(|t| now - t >= 50_000)) || now >= 20_000_000 {
            break;
        }
    }
    let (sw, tk) = quiet(|| (sched::switches() - sw0, ticks() - t0));
    let span = c.us();
    let alive = [r, n].map(exit_of);
    gaps.sort_unstable();
    let median = gaps.get(gaps.len() / 2).copied().unwrap_or(u64::MAX);
    away.sort_unstable();
    let median_away = away.get(away.len() / 2).copied().unwrap_or(0);
    // `switches()` against what this task counted itself. Only this task
    // yields in the window (the spinners make no syscall, and neither ends),
    // so every switch is one of its `turns` yields or a tick's. Each turn is
    // three: this task out by its yield, then, round robin, the reporter and
    // the noise instance each out by a tick. A tick switches at most once,
    // and the PIT cannot have fired more often than the window's periods
    // allow, plus one at each end.
    let periods = span * 1000 / PIT_PERIOD_NS + 2;
    let (floor, ceiling) = (3 * turns, turns + (tk + SPIN_TICK_SLACK).min(periods));
    note(format_args!(
        "{SPIN_ID}: over {} ms beside two processes that never yield: {turns} turns for this task, the median wait {median} us (inside yield_now {median_away} us), the longest {max_gap} us; {sw} switches, {tk} ticks, {periods} PIT periods at most; the reporter's row was in its buffer {}; both spinners {}",
        last / 1000,
        match row_at {
            Some(t) => format!("after {} ms", t / 1000),
            None => String::from("never"),
        },
        if alive == [None, None] { "still running" } else { "did not both stay running" }
    ));
    if row_at.is_none() {
        fail(&mut ok, format_args!("the reporter never got far enough to write its row within 20 s"));
    }
    if alive != [None, None] {
        fail(&mut ok, format_args!("a spinner ended: reporter {}, noise {}", status_text(alive[0]), status_text(alive[1])));
    }
    if turns < 20 {
        fail(&mut ok, format_args!("this task had only {turns} turns while the spinners ran"));
    }
    if median > SPIN_MEDIAN_US {
        fail(&mut ok, format_args!("this task's median wait for a turn was {} ms: the spinners kept the CPU past their ticks", median / 1000));
    }
    if median_away < SPIN_MEDIAN_MIN_US {
        fail(&mut ok, format_args!("this task's median time inside yield_now was {median_away} us, less than one tick: yield_now came back before either spinner had its slice"));
    }
    if sw < floor {
        fail(&mut ok, format_args!("sched::switches() counted {sw} switches over {turns} turns; each turn is three switches (this task out, then each spinner out by a tick), so at least {floor}"));
    }
    if sw > ceiling {
        fail(&mut ok, format_args!("sched::switches() counted {sw} switches; {turns} yields and {} ticks can make at most {ceiling}", ceiling - turns));
    }
    (ok, row_at.is_some())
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
    let frames0 = quiet(|| frame::stats().used);
    rsp0_follows();

    two_hi(&nonce);

    refusal(BADNUM, "hostile-badnum", N_BADNUM, &nonce);
    refusal(BADPTR, "hostile-badptr", N_BADPTR, &nonce);

    let killed = kwrite(&nonce);
    row(frees(&nonce), N_FREES, FREES_ID);
    row(vma_covers(), N_VMA, VMA_ID);
    note(format_args!(
        "every process so far has ended; frames in use: {} before the first spawn, {} now",
        frames0,
        quiet(|| frame::stats().used)
    ));

    let (spun, regs_seen) = spinners(&nonce);
    if !regs_seen {
        note(format_args!("{REGS_ID}: the reporter wrote no row within the bound"));
        row(false, N_REGS, REGS_ID);
    }
    row(spun, N_SPIN, SPIN_ID);
    if killed && !regs_seen {
        note(format_args!("{KWRITE_ID}: no process ran to its row after the kill"));
    }
    row(killed && regs_seen, N_KWRITE, KWRITE_ID);
    row(no_vma(&nonce), N_NOVMA, NOVMA_ID);
    row(vma_insert(), N_INSERT, INSERT_ID);
    // Late: a ring-3 exception no handler takes ends the run in lab 05's default.
    row(routed(&nonce), N_ROUTED, ROUTED_ID);
    // Last: a kernel that accepts the 40 KiB argv ends the run there.
    row(spawn_refuses(&nonce), N_SPAWN, SPAWN_ID);
    quiet(ktap::end);
    halt()
}
