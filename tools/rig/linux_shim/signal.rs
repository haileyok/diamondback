//! Rattle's `std::signal`, as far as crates/diamondback uses it: rattle/library/std/src/signal.rt.

use std::arch::asm;
use std::fs::File;
use std::io::{Error, Read, Result};
use std::os::fd::FromRawFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Interrupt = 2,
    Terminate = 15,
}

pub struct Signals(File);

fn call(number: usize, a: usize, b: usize, c: usize, d: usize) -> Result<usize> {
    let answer: isize;
    // SAFETY: the callers below pass pointers to live values of the size that the call reads.
    unsafe {
        asm!("syscall", inlateout("rax") number as isize => answer, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    if answer < 0 { Err(Error::from_raw_os_error(-answer as i32)) } else { Ok(answer as usize) }
}

impl Signals {
    /// Rattle's refuses once a thread has started. This one looks at how many there are.
    pub fn new(signals: &[Signal]) -> Result<Signals> {
        if std::fs::read_dir("/proc/self/task").is_ok_and(|threads| threads.count() > 1) {
            return Err(Error::other("a thread was started before subscribing"));
        }
        let set: u64 = signals.iter().map(|signal| 1 << (*signal as u32 - 1)).sum();
        let file = call(289, usize::MAX, &raw const set as usize, 8, 0x8_0000)?;
        call(14, 0, &raw const set as usize, 0, 8)?;
        // SAFETY: the kernel has just made it, and nobody else has it.
        Ok(Signals(unsafe { File::from_raw_fd(file as i32) }))
    }

    pub fn wait(&self) -> Result<Signal> {
        let mut details = [0; 128];
        (&self.0).read_exact(&mut details)?;
        match details[0] {
            2 => Ok(Signal::Interrupt),
            15 => Ok(Signal::Terminate),
            other => Err(Error::other(format!("signal {other}"))),
        }
    }
}
