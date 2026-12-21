//! Rattle's `std::os::linux`, and what else its std has beyond Rust's, for rustc on x86-64: the calls that crates/store
//! makes, with the same signatures. Each asserts what Rattle's `requires` clauses ask for. For tests under rustc alone.

use std::arch::asm;
use std::io::IoSliceMut;

unsafe fn call(number: usize, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> isize {
    let answer: isize;
    unsafe {
        asm!("syscall", inlateout("rax") number as isize => answer, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
            in("r8") e, in("r9") f, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    answer
}

pub fn openat2(folder: u32, name: &[u8], how: &[u8], size: usize) -> isize {
    assert!(name.last() == Some(&0) && !name[..name.len() - 1].contains(&0));
    assert!(how.len() == size && size == 24);
    let flags = u64::from_ne_bytes(how[..8].try_into().unwrap());
    // `O_NOCTTY`, and neither `O_ASYNC` nor `O_DIRECT`.
    assert!(flags & 0x100 != 0 && flags & 0x6000 == 0);
    unsafe { call(437, folder as usize, name.as_ptr() as usize, how.as_ptr() as usize, size, 0, 0) }
}

pub fn sync_file_range(file: u32, offset: usize, length: usize, flags: u32) -> isize {
    unsafe { call(277, file as usize, offset, length, flags as usize, 0, 0) }
}

pub fn getrandom(buffer: &mut [u8], flags: u32) -> isize {
    assert!(!buffer.is_empty());
    unsafe { call(318, buffer.as_mut_ptr() as usize, buffer.len(), flags as usize, 0, 0, 0) }
}

#[derive(Debug)]
pub struct Errno(pub u16);

/// `std::io::read_vectored_with`
pub fn read_vectored_with(file: u32, buffers: &mut [IoSliceMut<'_>], offset: usize, flags: u32) -> Result<usize, Errno> {
    assert!(flags < 0x200);
    let count = buffers.len().min(1024);
    let answer = unsafe { call(327, file as usize, buffers.as_mut_ptr() as usize, count, offset, 0, flags as usize) };
    if answer < 0 { Err(Errno(-answer as u16)) } else { Ok(answer as usize) }
}
