//! Whatever opens thousands of connections does so on a loopback of its own (docs/WORKING.md). Linux remembers each connection of the whole machine for up to two minutes, also those on
//! 127.0.0.1, and beyond 262,144 nobody on it gets a new one: the tools of this folder can fill that, and then no program on the machine can look up a name for some minutes.

use std::os::unix::process::CommandExt;
use std::process::Command;

/// Moves this process to a loopback of its own, unless it has one, by starting the program once more in there. So whoever runs it needn't think of it. Where that can't be, it ends.
pub fn go_alone() {
    // A network with nothing but `lo` leads nowhere, so it's nobody else's.
    let interfaces = std::fs::read_to_string("/proc/self/net/dev").unwrap();
    if interfaces.lines().skip(2).all(|line| line.trim_start().starts_with("lo:")) {
        return;
    }
    let program = std::env::current_exe().unwrap();
    let error = Command::new("bwrap").args(["--dev-bind", "/", "/", "--unshare-net", "--unshare-pid", "--proc", "/proc", "--die-with-parent"]).arg(program).args(std::env::args_os().skip(1)).exec();
    eprintln!("this opens thousands of connections and runs only on a loopback of its own, but bwrap doesn't start: {error}");
    std::process::exit(2);
}
