//! Guest memory: one host allocation per physical range, shared with the
//! running guest and the display thread.

use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};

pub const PAGE: u64 = 4096;

pub struct Region {
    ptr: *mut u8,
    layout: Layout,
    pub base: u64,
}

// SAFETY: the allocation is plain bytes. The guest mutates it concurrently by
// design, so host access only ever goes through raw-pointer copies below and
// never through references.
unsafe impl Send for Region {}
unsafe impl Sync for Region {}

impl Region {
    pub fn new(base: u64, len: usize) -> Self {
        assert!(len > 0 && base.is_multiple_of(PAGE) && (len as u64).is_multiple_of(PAGE));
        let layout = Layout::from_size_align(len, PAGE as usize).unwrap();
        // SAFETY: the layout has a non-zero size.
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            handle_alloc_error(layout);
        }
        Region { ptr, layout, base }
    }

    pub fn len(&self) -> usize {
        self.layout.size()
    }

    pub fn host_ptr(&self) -> *mut u8 {
        self.ptr
    }

    fn check(&self, gpa: u64, len: usize) -> usize {
        let off = gpa.checked_sub(self.base).expect("below region") as usize;
        assert!(off.checked_add(len).is_some_and(|e| e <= self.len()), "past region end");
        off
    }

    pub fn write(&self, gpa: u64, data: &[u8]) {
        let off = self.check(gpa, data.len());
        // SAFETY: bounds checked above; `data` is host memory outside the region.
        unsafe { self.ptr.add(off).copy_from_nonoverlapping(data.as_ptr(), data.len()) }
    }

    pub fn read(&self, gpa: u64, out: &mut [u8]) {
        let off = self.check(gpa, out.len());
        // SAFETY: as in `write`.
        unsafe { self.ptr.add(off).copy_to_nonoverlapping(out.as_mut_ptr(), out.len()) }
    }

    /// Copy a value's raw bytes, padding included.
    pub fn write_value<T>(&self, gpa: u64, val: T) {
        let off = self.check(gpa, size_of::<T>());
        // SAFETY: bounds checked above; no alignment needed.
        unsafe { self.ptr.add(off).cast::<T>().write_unaligned(val) }
    }

    pub fn write_u64(&self, gpa: u64, val: u64) {
        self.write(gpa, &val.to_le_bytes());
    }

    pub fn read_u64(&self, gpa: u64) -> u64 {
        let mut b = [0; 8];
        self.read(gpa, &mut b);
        u64::from_le_bytes(b)
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with this layout.
        unsafe { dealloc(self.ptr, self.layout) }
    }
}
