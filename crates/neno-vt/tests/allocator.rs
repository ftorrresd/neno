//! libghostty-vt allocates through Rust's global allocator, so the binary's
//! `#[global_allocator]` serves terminals too, and it returns every byte.
//! (Terminal pages themselves are mmap'd by libghostty-vt directly.)

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use neno_vt::Terminal;

struct Counting;

static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to `System` and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        LIVE_BYTES.fetch_add(layout.size() as isize, Ordering::SeqCst);
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as isize, Ordering::SeqCst);
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        LIVE_BYTES.fetch_add(new_size as isize - layout.size() as isize, Ordering::SeqCst);
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn a_terminal_allocates_from_the_global_allocator_and_frees_everything() {
    // Let any one-time setup happen before measuring.
    drop(Terminal::new(80, 24).expect("terminal"));
    let lines: Vec<Vec<u8>> = (0..5_000)
        .map(|i| format!("\x1b[3{}mline {i} with some text\x1b[0m\r\n", i % 8).into_bytes())
        .collect();
    let allocations_before = ALLOCATIONS.load(Ordering::SeqCst);
    let live_before = LIVE_BYTES.load(Ordering::SeqCst);

    let mut terminal = Terminal::new(80, 24).expect("terminal");
    for line in &lines {
        terminal.write(line);
    }
    let live_with_terminal = LIVE_BYTES.load(Ordering::SeqCst);
    drop(terminal);

    // Page memory is mmap'd by libghostty-vt itself; the rest is allocated here.
    assert!(ALLOCATIONS.load(Ordering::SeqCst) > allocations_before);
    assert!(live_with_terminal > live_before);
    assert_eq!(LIVE_BYTES.load(Ordering::SeqCst), live_before);
}
