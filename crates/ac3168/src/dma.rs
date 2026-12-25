//! Memory shared with the card.

use std::io;
use std::ptr::NonNull;

pub const PAGE: usize = 4096;
/// The card's descriptors hold 36 bits of address.
pub const MAX_PHYS: u64 = 1 << 36;

/// Hands out memory that is contiguous on the bus.
///
/// # Safety
///
/// Every [`Dma`] must describe memory that stays valid, stays at that bus
/// address and is given out only once, for as long as the allocator lives.
pub unsafe trait DmaAllocator: Send {
    /// Zeroed, page-aligned memory of at least `len` bytes.
    fn alloc(&mut self, len: usize) -> io::Result<Dma>;
}

/// A block of memory the card can read and write. The card may write at any
/// moment, so nothing here ever hands out a reference into it.
pub struct Dma {
    virt: NonNull<u8>,
    phys: u64,
    len: usize,
}

// SAFETY: a `Dma` is the only handle on its block, and its methods take
// `&mut self` to write.
unsafe impl Send for Dma {}

impl Dma {
    /// # Safety
    ///
    /// `virt` must be valid for `len` bytes and be what the bus calls `phys`,
    /// for as long as this lives, and belong to nothing else.
    pub unsafe fn new(virt: NonNull<u8>, phys: u64, len: usize) -> Dma {
        Dma { virt, phys, len }
    }

    pub fn phys(&self) -> u64 {
        self.phys
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn check(&self, at: usize, len: usize) {
        assert!(
            at.checked_add(len).is_some_and(|end| end <= self.len),
            "{len} bytes at {at} are outside a {}-byte block",
            self.len
        );
    }

    pub fn write(&mut self, at: usize, bytes: &[u8]) {
        self.check(at, bytes.len());
        // SAFETY: in bounds by the check, and `bytes` can't overlap memory
        // nothing holds a reference to.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.virt.as_ptr().add(at), bytes.len());
        }
    }

    pub fn write_u16(&mut self, at: usize, v: u16) {
        self.write(at, &v.to_le_bytes());
    }

    pub fn write_u32(&mut self, at: usize, v: u32) {
        self.write(at, &v.to_le_bytes());
    }

    pub fn zero(&mut self) {
        // SAFETY: the whole block is ours.
        unsafe { std::ptr::write_bytes(self.virt.as_ptr(), 0, self.len) }
    }

    pub fn read(&self, at: usize, len: usize) -> Vec<u8> {
        self.check(at, len);
        let mut out = vec![0; len];
        // SAFETY: in bounds by the check, into fresh memory.
        unsafe {
            std::ptr::copy_nonoverlapping(self.virt.as_ptr().add(at), out.as_mut_ptr(), len);
        }
        out
    }

    /// Reads a word the card updates, before anything read after it.
    pub fn read_u16_sync(&self, at: usize) -> u16 {
        self.check(at, 2);
        assert_eq!(at % 2, 0);
        // SAFETY: in bounds and aligned, since blocks start on a page.
        let v = unsafe { std::ptr::read_volatile(self.virt.as_ptr().add(at).cast::<u16>()) };
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        u16::from_le(v)
    }
}

/// Makes writes to shared memory visible before the register write that tells
/// the card about them.
pub fn publish() {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}
