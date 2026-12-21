//! Rattle's `std::os::linux`, and what else its std has beyond Rust's, as far as our crates use it: net's calls and store's.

#[path = "../../net/shim/linux_shim.rs"]
mod net;
#[path = "../../../crates/store/tools/shim/linux_shim.rs"]
mod store;
/// Ghost state, and the locks that it stands behind.
#[path = "../../ghosts.rs"]
pub mod ghosts;
/// `std::signal`, not of `std::os::linux`.
pub mod signal;

pub use net::*;
pub use store::*;

/// `std::alloc::release_kept`: Rattle's heap gives back what this thread's part of it keeps, and the freed large blocks. glibc's keeps less, and has settings for it.
pub fn release_kept() {}

/// `count` entries of `struct pollfd`, of 8 bytes each. The time is in milliseconds.
pub fn poll(files: &mut [u8], count: u32, time: u32) -> isize {
    assert!(count > 0 && files.len() == count as usize * 8);
    let answer: isize;
    unsafe {
        std::arch::asm!("syscall", inlateout("rax") 7isize => answer, in("rdi") files.as_mut_ptr(), in("rsi") count as usize, in("rdx") time as i32 as isize,
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    answer
}

pub fn fcntl_getfd(file: u32, what: u32) -> isize {
    assert!(what == 1);
    let answer: isize;
    unsafe {
        std::arch::asm!("syscall", inlateout("rax") 72isize => answer, in("rdi") file as usize, in("rsi") what as usize,
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    answer
}

/// # Safety
/// What `to` was before is closed.
pub unsafe fn dup2(from: u32, to: u32) -> isize {
    let answer: isize;
    unsafe {
        std::arch::asm!("syscall", inlateout("rax") 33isize => answer, in("rdi") from as usize, in("rsi") to as usize,
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    answer
}

std::thread_local! {
    /// For a test: so many bytes are free, whatever the disk says to this thread. Others use the disk too, and free or take a few GB at any moment.
    pub static FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Of an open file's disk, a `struct statfs`.
pub fn fstatfs(file: u32, answer: &mut [u8]) -> isize {
    assert!(answer.len() == 120);
    let status: isize;
    unsafe {
        std::arch::asm!("syscall", inlateout("rax") 138isize => status, in("rdi") file as usize, in("rsi") answer.as_mut_ptr(),
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    if let Some(free) = FREE.get() {
        let block = u64::from_le_bytes(answer[8..16].try_into().unwrap());
        answer[32..40].copy_from_slice(&(free / block).to_le_bytes());
    }
    status
}
