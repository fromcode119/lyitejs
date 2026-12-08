//! A file's bytes mapped read-only into memory, for reading a program file once while it is loaded.
//!
//! A program file is large (a prelude is some fourteen megabytes of text) and is read once, to find where each
//! declaration is. Read into the heap, its text left that many megabytes of dirty pages behind after it was
//! freed, which the allocator keeps; mapped, its pages are the file's own, never dirty, and go back to the
//! system when the map is dropped.

use std::fs::File;

/// The bytes of a file, mapped read-only where the system can map files, read into memory elsewhere.
pub struct Mapped {
    #[cfg(unix)]
    map: Option<(std::ptr::NonNull<u8>, usize)>,
    read: Vec<u8>,
}

#[cfg(unix)]
mod sys {
    pub const PROT_READ: i32 = 1;
    pub const MAP_PRIVATE: i32 = 2;

    // Declared as `fiber.rs` declares them, for its stacks.
    extern "C" {
        pub fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
        pub fn munmap(addr: *mut u8, len: usize) -> i32;
    }
}

impl Mapped {
    /// Maps all of `file`; an empty file, or one the system will not map, is read instead.
    pub fn of(file: &File) -> std::io::Result<Mapped> {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let len = file.metadata()?.len() as usize;
            if len > 0 {
                // SAFETY: a fresh read-only private mapping of `len` bytes of an open file; it is unmapped once, in
                // `drop`, and only read through `bytes` while `self` lives.
                let p = unsafe {
                    sys::mmap(
                        std::ptr::null_mut(),
                        len,
                        sys::PROT_READ,
                        sys::MAP_PRIVATE,
                        file.as_raw_fd(),
                        0,
                    )
                };
                // `MAP_FAILED` is the address -1.
                if p as isize != -1 {
                    if let Some(p) = std::ptr::NonNull::new(p) {
                        return Ok(Mapped {
                            map: Some((p, len)),
                            read: Vec::new(),
                        });
                    }
                }
            }
        }
        let mut read = Vec::new();
        std::io::Read::read_to_end(&mut &*file, &mut read)?;
        Ok(Mapped {
            #[cfg(unix)]
            map: None,
            read,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        #[cfg(unix)]
        if let Some((p, len)) = self.map {
            // SAFETY: the mapping is `len` readable bytes and stays mapped while `self` lives.
            return unsafe { std::slice::from_raw_parts(p.as_ptr(), len) };
        }
        &self.read
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some((p, len)) = self.map.take() {
            // SAFETY: the mapping made in `of`, unmapped once; nothing borrows it past `self`.
            unsafe {
                sys::munmap(p.as_ptr(), len);
            }
        }
    }
}
