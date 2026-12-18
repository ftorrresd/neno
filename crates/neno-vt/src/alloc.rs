//! A libghostty-vt allocator that allocates from Rust's global allocator, so
//! the binary's `#[global_allocator]` (mimalloc in neno-server) also serves
//! every terminal.

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::ffi::c_void;
use std::ptr;

use crate::ffi::{GhosttyAllocator, GhosttyAllocatorVtable};

/// The allocator to pass to every libghostty-vt call that takes one. It is
/// static because objects keep a pointer to the allocator they were created
/// with.
pub(crate) fn rust_allocator() -> *const GhosttyAllocator {
    &RUST_ALLOCATOR.0
}

/// Lets the FFI structs below live in statics.
struct Static<T>(T);

// SAFETY: only the two statics in this module use `Static`. They hold a null
// `ctx`, function pointers and null reserved slots, and nothing ever writes
// through them, so sharing them between threads is sound.
unsafe impl<T> Sync for Static<T> {}

static RUST_ALLOCATOR: Static<GhosttyAllocator> = Static(GhosttyAllocator {
    ctx: ptr::null_mut(),
    vtable: &VTABLE.0,
});

static VTABLE: Static<GhosttyAllocatorVtable> = Static(GhosttyAllocatorVtable {
    alloc: Some(rust_alloc),
    // No in-place growth: libghostty-vt then uses `remap`, or alloc + copy + free.
    resize: None,
    remap: Some(rust_remap),
    free: Some(rust_free),
    reserved: [ptr::null_mut(); 4],
});

/// The largest block handed to libghostty-vt; larger requests fail as out
/// of memory. libghostty-vt reads sizes out of a snapshot record and
/// allocates them before it checks the record's checksum, so a damaged
/// snapshot asked for gigabytes (found by fuzzing). What it needs itself
/// stays in single megabytes even for a 4096-column terminal; its pages
/// come from the system directly, not from here.
pub(crate) const MAX_BLOCK: usize = 256 << 20;

/// `alignment` is log2 of the alignment, as in Zig's allocator interface.
/// `None` for blocks larger than [`MAX_BLOCK`].
fn layout(len: usize, alignment: u8) -> Option<Layout> {
    if len > MAX_BLOCK {
        return None;
    }
    let align = 1usize.checked_shl(u32::from(alignment))?;
    Layout::from_size_align(len, align).ok()
}

/// A zero-length block needs no memory: hand out an aligned dangling pointer.
fn dangling(alignment: u8) -> *mut c_void {
    ptr::without_provenance_mut(1usize << alignment)
}

unsafe extern "C" fn rust_alloc(
    _ctx: *mut c_void,
    len: usize,
    alignment: u8,
    _ret: usize,
) -> *mut c_void {
    let Some(layout) = layout(len, alignment) else {
        return ptr::null_mut();
    };
    if len == 0 {
        return dangling(alignment);
    }
    // SAFETY: `layout` has a non-zero size.
    unsafe { alloc(layout).cast() }
}

unsafe extern "C" fn rust_remap(
    _ctx: *mut c_void,
    memory: *mut c_void,
    memory_len: usize,
    alignment: u8,
    new_len: usize,
    _ret: usize,
) -> *mut c_void {
    // Returning null tells libghostty-vt to fall back to alloc + copy + free.
    let Some(old) = layout(memory_len, alignment) else {
        return ptr::null_mut();
    };
    if memory_len == 0 || new_len == 0 || layout(new_len, alignment).is_none() {
        return ptr::null_mut();
    }
    // SAFETY: libghostty-vt passes a block this allocator returned, with the
    // length and alignment it was allocated with; `new_len` is non-zero and
    // forms a valid layout with the same alignment.
    unsafe { realloc(memory.cast(), old, new_len).cast() }
}

unsafe extern "C" fn rust_free(
    _ctx: *mut c_void,
    memory: *mut c_void,
    memory_len: usize,
    alignment: u8,
    _ret: usize,
) {
    if memory_len == 0 {
        return;
    }
    if let Some(layout) = layout(memory_len, alignment) {
        // SAFETY: as in `rust_remap`, the block and its layout come from this allocator.
        unsafe { dealloc(memory.cast(), layout) }
    }
}
