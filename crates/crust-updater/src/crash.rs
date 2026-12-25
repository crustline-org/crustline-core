//! Interrupts a test at a chosen step, as a power failure would.

use std::cell::Cell;

thread_local!(static STEPS_LEFT: Cell<Option<u32>> = const { Cell::new(None) });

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
