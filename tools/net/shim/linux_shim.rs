//! Rattle's `std::os::linux` for rustc, on x86-64: the calls that crates/http makes, with the same signatures. Each asserts
//! what Rattle's `requires` clauses ask for, since Rattle doesn't check them at run time either.
//!
//! For tests under rustc alone. The real module is library/std/src/os/linux.rt in the Rattle repo.

use std::arch::asm;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

unsafe fn call(number: usize, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> isize {
    let answer: isize;
    unsafe {
        asm!("syscall", inlateout("rax") number as isize => answer, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
            in("r8") e, in("r9") f, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    answer
}

fn start(bytes: Option<&[u8]>) -> usize {
    match bytes {
        Some(it) => it.as_ptr() as usize,
        None => 0,
    }
}

fn fits(bytes: Option<&[u8]>, size: u32) {
    assert_eq!(bytes.map_or(0, |it| it.len()), size as usize);
    assert!(bytes.is_none() || size > 0);
}

pub fn read(file: u32, buffer: &mut [u8]) -> isize {
    unsafe { call(0, file as usize, buffer.as_mut_ptr() as usize, buffer.len(), 0, 0, 0) }
}

pub fn write(file: u32, bytes: &[u8]) -> isize {
    unsafe { call(1, file as usize, bytes.as_ptr() as usize, bytes.len(), 0, 0, 0) }
}

pub fn sendfile(to: u32, from: u32, offset: Option<&mut [u8]>, count: usize) -> isize {
    let offset = match offset {
        Some(it) => {
            assert_eq!(it.len(), 8);
            it.as_mut_ptr() as usize
        }
        None => 0,
    };
    unsafe { call(40, to as usize, from as usize, offset, count, 0, 0) }
}

pub fn socket(family: u32, kind: u32, protocol: u32) -> isize {
    unsafe { call(41, family as usize, kind as usize, protocol as usize, 0, 0, 0) }
}

pub fn connect(socket: u32, address: Option<&[u8]>, size: u32) -> isize {
    fits(address, size);
    unsafe { call(42, socket as usize, start(address), size as usize, 0, 0, 0) }
}

pub fn sendto(socket: u32, bytes: &[u8], flags: u32, address: Option<&[u8]>, size: u32) -> isize {
    fits(address, size);
    assert!(flags & !0x7bff_ffef == 0 && flags & 0x2000_0000 == 0);
    unsafe { call(44, socket as usize, bytes.as_ptr() as usize, bytes.len(), flags as usize, start(address), size as usize) }
}

pub fn recvfrom_no_address(socket: u32, buffer: &mut [u8], flags: u32, none: usize) -> isize {
    assert!(flags & !0x7dff_ffde == 0 && none == 0);
    unsafe { call(45, socket as usize, buffer.as_mut_ptr() as usize, buffer.len(), flags as usize, 0, 0) }
}

pub fn shutdown(socket: u32, how: u32) -> isize {
    unsafe { call(48, socket as usize, how as usize, 0, 0, 0, 0) }
}

pub fn listen(socket: u32, backlog: u32) -> isize {
    unsafe { call(50, socket as usize, backlog as usize, 0, 0, 0, 0) }
}

pub fn setsockopt_linger(socket: u32, level: u32, name: u32, value: &[u8], size: u32) -> isize {
    fits(Some(value), size);
    assert!(level == 1 && name == 13 && size == 8);
    unsafe { call(54, socket as usize, 1, 13, value.as_ptr() as usize, size as usize, 0) }
}

pub fn setsockopt_sndbuf(socket: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    fits(value, size);
    assert!(level == 1 && name == 7);
    unsafe { call(54, socket as usize, 1, 7, start(value), size as usize, 0) }
}

pub fn setsockopt_rcvbuf(socket: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    fits(value, size);
    assert!(level == 1 && name == 8);
    unsafe { call(54, socket as usize, 1, 8, start(value), size as usize, 0) }
}

pub fn setsockopt_nodelay(socket: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    fits(value, size);
    assert!(level == 6 && name == 1);
    unsafe { call(54, socket as usize, 6, 1, start(value), size as usize, 0) }
}

pub fn getsockopt_error(socket: u32, level: u32, name: u32, value: &mut [u8], size: &mut [u8]) -> isize {
    assert!(level == 1 && name == 4 && value.len() == 128 && *size == [128, 0, 0, 0]);
    unsafe { call(55, socket as usize, 1, 4, value.as_mut_ptr() as usize, size.as_mut_ptr() as usize, 0) }
}

pub fn getsockopt_tcp_info(socket: u32, level: u32, name: u32, value: &mut [u8], size: &mut [u8]) -> isize {
    assert!(level == 6 && name == 11 && value.len() == 512 && *size == [0, 2, 0, 0]);
    unsafe { call(55, socket as usize, 6, 11, value.as_mut_ptr() as usize, size.as_mut_ptr() as usize, 0) }
}

static TIMES: AtomicU64 = AtomicU64::new(1);

/// The clock by which crates/http counts its limits goes so many times faster from now on, in all of this process: for tests of what takes minutes.
/// It jumps, so no server may be running.
pub fn run_faster(times: u64) {
    TIMES.store(times, SeqCst);
}

pub fn clock_gettime(clock: u32, time: &mut [u8]) -> isize {
    assert!(clock <= 7 && time.len() == 16);
    // CLOCK_BOOTTIME by way of libc, so that a library that is loaded before the program can move it (tools/rig/crash/ahead.c).
    if clock == 7 {
        unsafe extern "C" {
            fn clock_gettime(clock: i32, time: *mut u8) -> i32;
        }
        let mut words = [0u64; 2];
        let answer = unsafe { clock_gettime(7, words.as_mut_ptr().cast()) };
        time[..8].copy_from_slice(&words[0].to_le_bytes());
        time[8..].copy_from_slice(&words[1].to_le_bytes());
        return answer as isize;
    }
    let answer = unsafe { call(228, clock as usize, time.as_mut_ptr() as usize, 0, 0, 0, 0) };
    let times = TIMES.load(SeqCst);
    // CLOCK_MONOTONIC_COARSE
    if clock == 6 && times > 1 {
        let part = |at: usize| u64::from_le_bytes(time[at..at + 8].try_into().unwrap());
        let now = (part(0) * 1_000_000_000 + part(8)) * times;
        time[..8].copy_from_slice(&(now / 1_000_000_000).to_le_bytes());
        time[8..].copy_from_slice(&(now % 1_000_000_000).to_le_bytes());
    }
    answer
}

pub fn epoll_wait(epoll: u32, events: &mut [u8], most: u32, timeout: u32) -> isize {
    assert!(most > 0 && events.len() == most as usize * 12);
    let timeout = if timeout == u32::MAX { timeout } else { timeout.div_ceil(TIMES.load(SeqCst) as u32) };
    unsafe { call(232, epoll as usize, events.as_mut_ptr() as usize, most as usize, timeout as i32 as isize as usize, 0, 0) }
}

fn epoll_ctl(epoll: u32, what: u32, file: u32, event: Option<&[u8]>) -> isize {
    unsafe { call(233, epoll as usize, what as usize, file as usize, start(event), 0, 0) }
}

pub fn epoll_ctl_add(epoll: u32, what: u32, file: u32, event: Option<&[u8]>) -> isize {
    assert!(what == 1 && event.is_none_or(|it| it.len() == 12));
    epoll_ctl(epoll, what, file, event)
}

pub fn epoll_ctl_del(epoll: u32, what: u32, file: u32) -> isize {
    assert!(what == 2);
    epoll_ctl(epoll, what, file, None)
}

pub fn epoll_ctl_mod(epoll: u32, what: u32, file: u32, event: Option<&[u8]>) -> isize {
    assert!(what == 3 && event.is_none_or(|it| it.len() == 12));
    epoll_ctl(epoll, what, file, event)
}

pub fn accept4(socket: u32, address: &mut [u8], size: &mut [u8], flags: u32) -> isize {
    assert!(address.len() == 128 && *size == [128, 0, 0, 0] && flags & !0x8_0800 == 0);
    unsafe { call(288, socket as usize, address.as_mut_ptr() as usize, size.as_mut_ptr() as usize, flags as usize, 0, 0) }
}

pub fn eventfd2(count: u32, flags: u32) -> isize {
    unsafe { call(290, count as usize, flags as usize, 0, 0, 0, 0) }
}

pub fn epoll_create1(flags: u32) -> isize {
    unsafe { call(291, flags as usize, 0, 0, 0, 0, 0) }
}

/// Only asks, and only about this process.
pub fn prlimit64(process: u32, what: u32, new: usize, old: &mut [u8]) -> isize {
    assert!(process == 0 && what <= 15 && new == 0 && old.len() == 16);
    unsafe { call(302, 0, what as usize, 0, old.as_mut_ptr() as usize, 0, 0) }
}
