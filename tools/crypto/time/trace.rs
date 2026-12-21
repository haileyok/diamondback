//! Runs a program one instruction at a time, and compares what it does with different secrets.
//!
//!     trace PROGRAM
//!
//! The program writes "begin GROUP" to standard error, does its work, and writes "end". All runs of a group have to execute the same
//! instructions at the same addresses and touch the same addresses of memory, in the same order. That is what someone can learn who
//! shares the caches and the branch predictor with it. It says nothing of an instruction whose own time depends on its operands,
//! except that it lists the divisions that ran, nor of secrets that the program doesn't try. It is about this binary and no other.
//!
//! The exit status is 0 if the runs of every group are alike. This needs objdump, x86-64 Linux, and a program without shared
//! libraries. It works by ptrace, so it needs none of the counters that perf does.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{c_int, c_long, c_void};
use std::os::unix::fs::FileExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio, exit};

unsafe extern "C" {
    fn ptrace(request: c_long, pid: c_long, address: *mut c_void, data: *mut c_void) -> c_long;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn sched_getcpu() -> c_int;
    fn sched_setaffinity(pid: c_int, size: usize, set: *const u64) -> c_int;
}
const TRACE_ME: c_long = 0;
const SINGLE_STEP: c_long = 9;
const GET_REGISTERS: c_long = 12;
const TO_SYSTEM_CALL: c_long = 24;
const SET_OPTIONS: c_long = 0x4200;
/// The program ends with this one.
const EXIT_KILL: usize = 1 << 20;
const TRAP: c_int = 5;

/// In the order of the kernel's user_regs_struct.
const NAMES: [&str; 27] = [
    "r15", "r14", "r13", "r12", "rbp", "rbx", "r11", "r10", "r9", "r8", "rax", "rcx", "rdx", "rsi", "rdi", "orig_rax", "rip", "cs",
    "eflags", "rsp", "ss", "fs_base", "gs_base", "ds", "es", "fs", "gs",
];
type Registers = [u64; 27];

fn register(name: &str) -> Option<usize> {
    NAMES.iter().position(|known| Some(*known) == name.strip_prefix('%'))
}

fn place(name: &str) -> usize {
    NAMES.iter().position(|known| *known == name).unwrap()
}

/// An address that an instruction touches: a sum of registers, each times a factor, and an offset.
struct Operand {
    offset: u64,
    parts: Vec<(usize, u64)>,
}

struct Instruction {
    text: String,
    function: usize,
    /// None if the text can't be read. What isn't code can stand between the functions, and only what runs has to be known.
    touched: Option<Vec<Operand>>,
}

/// The operands of objdump's text that are in memory, such as `%fs:0x28` or `-0x8(%rbp,%rcx,4)`.
fn touched(text: &str) -> Option<Vec<Operand>> {
    if ["lea", "nop", "data16", "cs nop"].iter().any(|word| text.starts_with(word)) {
        return Some(Vec::new());
    }
    let mut found = Vec::new();
    for (open, _) in text.match_indices('(') {
        let start = text[..open].rfind([' ', ',', ':', '*']).map_or(0, |at| at + 1);
        let inside = &text[open + 1..open + text[open..].find(')')?];
        let offset = &text[start..open];
        if offset == "%st" {
            continue; // A register of the old floating-point unit.
        }
        let number = |digits: &str| u64::from_str_radix(digits.trim_start_matches("0x"), 16).ok();
        let offset = match offset.strip_prefix('-') {
            Some(digits) => number(digits)?.wrapping_neg(),
            None if offset.is_empty() => 0,
            None => number(offset)?,
        };
        let words: Vec<&str> = inside.split(',').collect();
        if words[0] == "%rip" {
            continue; // The same wherever the instruction is the same.
        }
        let mut parts = Vec::new();
        if !words[0].is_empty() {
            parts.push((register(words[0])?, 1));
        }
        if words.len() > 2 {
            parts.push((register(words[1])?, words[2].parse().ok()?));
        }
        for segment in ["fs", "gs"] {
            if text[..start].ends_with(&format!("%{segment}:")) {
                parts.push((place(&format!("{segment}_base")), 1));
            }
        }
        found.push(Operand { offset, parts });
    }
    Some(found)
}

fn disassembled(path: &str) -> (HashMap<u64, Instruction>, Vec<String>) {
    let output = Command::new("objdump").args(["-d", "-C", "--no-show-raw-insn", path]).output().expect("objdump");
    assert!(output.status.success(), "objdump failed");
    let (mut code, mut functions) = (HashMap::new(), vec![String::new()]);
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if let Some((_, name)) = line.strip_suffix(">:").and_then(|line| line.split_once(" <")) {
            functions.push(name.to_string());
        } else if let Some((address, text)) = line.trim_start().split_once(":\t") {
            let Ok(address) = u64::from_str_radix(address, 16) else { continue };
            let text = text.split('#').next().unwrap().trim().to_string();
            let operands = touched(text.split(" <").next().unwrap()); // The name of a function may have parentheses.
            code.insert(address, Instruction { touched: operands, text, function: functions.len() - 1 });
        }
    }
    (code, functions)
}

struct Program {
    pid: c_int,
    memory: std::fs::File,
}

impl Program {
    fn start(path: &str) -> Program {
        let mut command = Command::new(path);
        command.stderr(Stdio::null()).stdout(Stdio::null());
        // SAFETY: ptrace is a system call, which is all that may run here.
        unsafe {
            command.pre_exec(|| match ptrace(TRACE_ME, 0, std::ptr::null_mut(), std::ptr::null_mut()) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        // It stops once at its first instruction.
        let pid = command.spawn().expect("can't start the program").id() as c_int;
        let mut program = Program { pid, memory: std::fs::File::open(format!("/proc/{pid}/mem")).unwrap() };
        assert!(program.stopped());
        program.memory = std::fs::File::open(format!("/proc/{pid}/mem")).unwrap();
        // SAFETY: the program is ours and has stopped.
        assert!(unsafe { ptrace(SET_OPTIONS, pid.into(), std::ptr::null_mut(), EXIT_KILL as *mut c_void) } == 0);
        program
    }

    /// Whether it has stopped, and not ended.
    fn stopped(&self) -> bool {
        let mut status = 0;
        // SAFETY: `status` outlives the call.
        assert!(unsafe { waitpid(self.pid, &mut status, 0) } == self.pid, "waitpid failed");
        if status & 0xff == 0x7f {
            assert!(status >> 8 & 0xff == TRAP, "stopped by signal {}", status >> 8 & 0xff);
            return true;
        }
        assert!(status == 0, "the program failed: status {status:#x}");
        false
    }

    fn go(&self, how: c_long) -> bool {
        // SAFETY: the program is ours and has stopped.
        let result = unsafe { ptrace(how, self.pid.into(), std::ptr::null_mut(), std::ptr::null_mut()) };
        assert!(result == 0, "ptrace failed: {}", std::io::Error::last_os_error());
        self.stopped()
    }

    fn registers(&self) -> Registers {
        let mut registers = [0; 27];
        // SAFETY: the kernel writes 27 numbers of 64 bits.
        let result = unsafe { ptrace(GET_REGISTERS, self.pid.into(), std::ptr::null_mut(), registers.as_mut_ptr().cast()) };
        assert!(result == 0, "ptrace failed: {}", std::io::Error::last_os_error());
        registers
    }

    /// What it is about to write to standard error, if it is.
    fn written(&self, registers: &Registers) -> Option<String> {
        if registers[place("orig_rax")] != 1 || registers[place("rdi")] != 2 {
            return None;
        }
        let mut text = vec![0; registers[place("rdx")] as usize];
        self.memory.read_exact_at(&mut text, registers[place("rsi")]).unwrap();
        String::from_utf8(text).ok()
    }

    /// How far the program was moved from where objdump has it.
    fn base(&self, path: &str) -> u64 {
        if std::fs::read(path).unwrap()[16] != 3 {
            return 0; // It isn't relocatable.
        }
        let maps = std::fs::read_to_string(format!("/proc/{}/maps", self.pid)).unwrap();
        let first = maps.lines().find(|line| line.ends_with(path)).expect("the program isn't in its own memory");
        u64::from_str_radix(first.split('-').next().unwrap(), 16).unwrap()
    }
}

struct Group {
    first: Vec<(u64, u64)>,
    runs: usize,
    difference: Option<String>,
}

/// The two programs take turns, which is several times faster if neither has to wake another processor.
fn stay_here() {
    // SAFETY: both only make system calls, and `set` has the size that the second is told.
    unsafe {
        let here = sched_getcpu() as usize;
        let mut set = [0u64; 16];
        set[here / 64] = 1 << (here % 64);
        assert!(sched_setaffinity(0, size_of_val(&set), set.as_ptr()) == 0);
    }
}

fn main() {
    stay_here();
    let path = std::env::args().nth(1).expect("usage: trace PROGRAM");
    let path = std::fs::canonicalize(path).unwrap().to_str().unwrap().to_string();
    let ((code, functions), program) = (disassembled(&path), Program::start(&path));
    let base = program.base(&path);
    let (rip, rsp) = (place("rip"), place("rsp"));
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut divisions = BTreeSet::new();
    let mut entering = true;
    while program.go(TO_SYSTEM_CALL) {
        let text = if entering { program.written(&program.registers()) } else { None };
        entering = !entering;
        let Some(group) = text.as_deref().and_then(|text| text.strip_prefix("begin ")) else { continue };
        program.go(TO_SYSTEM_CALL); // The write returns.
        entering = true;

        // Each instruction, and a sum of the addresses that it touches in which each has its own weight.
        let mut trace: Vec<(u64, u64)> = Vec::new();
        loop {
            let registers = program.registers();
            let address = registers[rip].wrapping_sub(base);
            let Some(here) = code.get(&address) else { panic!("no code at {address:#x}: does the program use shared libraries?") };
            if here.text.starts_with("syscall") {
                break; // The write of "end", which the loop above sees.
            }
            if here.text.contains("div") {
                divisions.insert(format!("{} in {}", here.text, functions[here.function]));
            }
            let mut sum = registers[rsp];
            let touched = here.touched.as_ref().unwrap_or_else(|| panic!("can't read `{}`, which ran", here.text));
            for operand in touched {
                let place = operand.parts.iter().fold(operand.offset, |sum, (at, factor)| {
                    sum.wrapping_add(registers[*at].wrapping_mul(*factor))
                });
                sum = sum.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(place);
            }
            trace.push((address, sum));
            program.go(SINGLE_STEP);
        }

        let Some(known) = groups.get_mut(group.trim()) else {
            groups.insert(group.trim().to_string(), Group { first: trace, runs: 1, difference: None });
            continue;
        };
        known.runs += 1;
        if trace != known.first && known.difference.is_none() {
            let at = (0..trace.len()).find(|at| known.first.get(*at) != Some(&trace[*at])).unwrap_or(trace.len() - 1);
            // If other code runs here, then the instruction before this one led to it.
            let is_elsewhere = known.first.get(at).is_none_or(|first| first.0 != trace[at].0);
            let here = &code[&trace[if is_elsewhere { at.saturating_sub(1) } else { at }].0];
            let what = if is_elsewhere { "goes elsewhere after" } else { "touches other memory at" };
            known.difference = Some(format!("run {} {what} `{}` in {}", known.runs, here.text, functions[here.function]));
        }
    }

    assert!(!groups.is_empty(), "the program marked no runs");
    let mut is_alike = true;
    for (name, group) in &groups {
        assert!(group.runs > 1, "{name}: nothing to compare");
        is_alike &= group.difference.is_none();
        let same = format!("the same {} instructions and addresses", group.first.len());
        println!("{name}: {} runs, {}", group.runs, group.difference.as_ref().unwrap_or(&same));
    }
    println!("divisions that ran: {}", if divisions.is_empty() { "none".into() } else { format!("{divisions:#?}") });
    exit(if is_alike { 0 } else { 1 });
}
