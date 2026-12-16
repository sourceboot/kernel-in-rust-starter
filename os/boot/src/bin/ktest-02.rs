//! Lab 02's test vehicle: the same Limine shim, but instead of gfx::main the
//! boot hands control to the cockpit. The suite here is platform-authored —
//! it exercises the learner's UART driver, and the transcript arriving over
//! that UART at all is the implicit proof; these checks make the interesting
//! failure modes explicit.

#![no_std]
#![no_main]

#[path = "../shim.rs"]
mod shim;

use kernel::ktest;
use kernel::serial::{self, COM1};

// Scratch-register loopback: a byte written to SCR (COM1+7) reads back — the
// cheapest proof the learner's out8/in8 pair really reaches the device.
ktest!("serial.scratch", fn scratch(t: &mut TestCtx) {
    serial::out8(COM1 + 7, 0x5A);
    t.expect_eq("scratch readback", serial::in8(COM1 + 7) as u64, 0x5A);
    serial::out8(COM1 + 7, 0xA5);
    t.expect_eq("scratch readback (inverted)", serial::in8(COM1 + 7) as u64, 0xA5);
});

// The vehicle's own port I/O, never the learner's in8/out8 (G1736: a learner in8
// could answer for the device). Used only to read back what `init` left.
fn port_in(port: u16) -> u8 {
    let v: u8;
    // SAFETY: a port read touches no memory; the vehicle reads COM1's registers only.
    unsafe { core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack, preserves_flags)) };
    v
}
fn port_out(port: u16, v: u8) {
    // SAFETY: a port write touches no memory; the vehicle writes only COM1's line
    // control, and only to open the divisor latch and put the learner's value back.
    unsafe { core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) };
}

// After write_byte returns, the transmitter must actually have drained:
// THRE (bit 5) and TEMT (bit 6) both set once the line goes idle.
// THE BRING-UP, READ BACK (2026-12-14, sprint 20 #314 kir run 2a, G3762): QEMU's UART
// transmits with any line control, divisor or IER, so an empty `init` scored full. The
// vehicle reads IER, line control and the divisor latch through its own `in`/`out`,
// and puts line control back exactly as `init` left it, so every later byte goes out
// as the learner set the port up. Read: IER 0; line control 0x03 under the mask 0xcf
// (8N1 with DLAB clear and no break; bits 4-5 choose a parity nobody enabled); a
// divisor that is not 0 (the page names 1 as the usual choice, not the only one).
// The FIFOs are not read: FCR is write-only, and a driver with them off loses no byte
// (tests/honest/kernel-in-rust/02-glass-cockpit/cases/fifo-off, G1102).
ktest!("serial.lsr.idle", fn lsr_idle(t: &mut TestCtx) {
    let lcr = port_in(COM1 + 3);
    port_out(COM1 + 3, lcr & 0x7f);
    let ier = port_in(COM1 + 1);
    port_out(COM1 + 3, lcr | 0x80);
    let div = port_in(COM1) as u16 | (port_in(COM1 + 1) as u16) << 8;
    port_out(COM1 + 3, lcr);
    if ier != 0 {
        t.fail(format_args!("the interrupt enable register reads {ier:#04x} after init, expected 0: every UART interrupt off"));
    }
    if lcr & 0xcf != 0x03 {
        t.fail(format_args!("line control reads {lcr:#04x} after init, expected 0x03: the 8N1 frame with DLAB clear"));
    }
    if div == 0 {
        t.fail(format_args!("the baud divisor reads 0 after init: set one through DLAB (1 is 115,200 baud)"));
    }
    serial::write_str("# lsr probe\n");
    t.expect_eq("LSR & 0x60 after drain", (serial::in8(COM1 + 5) & 0x60) as u64, 0x60);
});

// Four FIFO depths through the polled path. A wrong LSR poll either never
// returns (the harness reports the hang) or overruns the FIFO.
ktest!("serial.burst", fn burst(t: &mut TestCtx) {
    serial::write_str("# ");
    for _ in 0..64 {
        serial::write_byte(b'.');
    }
    serial::write_str("\n");
    t.expect_eq("LSR TEMT after burst", (serial::in8(COM1 + 5) & 0x40) as u64, 0x40);
});

// Plan self-test: the registry the plan line was computed from is non-empty
// and every id is unique — a duplicated id would make a truncated transcript
// ambiguous about which test died.
ktest!("ktap.registry", fn registry(t: &mut TestCtx) {
    let ts = kernel::ktap::tests();
    t.expect(!ts.is_empty(), "registry non-empty");
    for (i, a) in ts.iter().enumerate() {
        t.expect(!a.id.is_empty(), "id non-empty");
        for b in &ts[i + 1..] {
            t.expect(a.id != b.id, "ids unique");
        }
    }
});

#[no_mangle]
unsafe extern "C" fn _start() -> ! {
    // The suite needs no framebuffer, but the handoff is still validated —
    // a bad boot must fail as a boot failure, not as mystery test failures.
    let _bi = shim::boot_info();
    kernel::ktap::run_and_halt()
}
