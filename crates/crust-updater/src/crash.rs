//! Interrupts a test at a chosen step, as a power failure would.

use std::cell::Cell;

thread_local!(static STEPS_LEFT: Cell<Option<u32>> = const { Cell::new(None) });

thread_local!(static REFUSES_WRITES: Cell<bool> = const { Cell::new(false) });

/// Makes every write fail, as a full disk would.
pub fn refuse_writes(refuse: bool) {
    REFUSES_WRITES.set(refuse);
}

pub fn refuses_writes() -> bool {
    REFUSES_WRITES.get()
}

pub struct Interruption;

pub fn after(steps: u32) {
    STEPS_LEFT.set(Some(steps));
}

pub fn never() {
    STEPS_LEFT.set(None);
}

pub fn point() {
    match STEPS_LEFT.get() {
        Some(0) => std::panic::panic_any(Interruption),
        Some(steps) => STEPS_LEFT.set(Some(steps - 1)),
        None => {}
    }
}
