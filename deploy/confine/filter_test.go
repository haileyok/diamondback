package main

import (
	"syscall"
	"testing"
)

// run is the kernel's side, for the few instructions that compile makes.
func run(t *testing.T, program []syscall.SockFilter, arch, number uint32, arguments [6]uint64) uint32 {
	t.Helper()
	var data [16]uint32
	data[0], data[1] = number, arch
	for i, a := range arguments {
		data[4+2*i], data[5+2*i] = uint32(a), uint32(a>>32)
	}
	var a uint32
	for at := 0; ; at++ {
		i := program[at]
		switch i.Code {
		case loadWord:
			a = data[i.K/4]
		case and:
			a &= i.K
		case jumpEqual, jumpAtLeast:
			if (i.Code == jumpEqual && a == i.K) || (i.Code == jumpAtLeast && a >= i.K) {
				at += int(i.Jt)
			} else {
				at += int(i.Jf)
			}
		case giveBack:
			return i.K
		default:
			t.Fatalf("code %#x", i.Code)
		}
	}
}

func TestFilter(t *testing.T) {
	const x86, i386 = 0xc000003e, 0x40000003
	denied := uint32(errno | uint32(syscall.EPERM))
	for _, c := range []struct {
		what   string
		filter string
		arch   uint32
		number uint32
		a      [6]uint64
		want   uint32
	}{
		{"read", "server", x86, 0, [6]uint64{}, allow},
		{"openat2, the last plain one", "server", x86, 437, [6]uint64{}, allow},
		{"dup2, for Rattle's program", "server", x86, 33, [6]uint64{1, 2}, allow},
		{"getcwd, for Rattle's program", "server", x86, 79, [6]uint64{}, allow},
		{"readlink, for Rattle's program", "server", x86, 89, [6]uint64{}, allow},
		{"sysinfo, for Rattle's program", "server", x86, 99, [6]uint64{}, allow},
		{"dup2, for nobody else", "go", x86, 33, [6]uint64{1, 2}, denied},
		{"getcwd, for nobody else", "go", x86, 79, [6]uint64{}, denied},
		{"readlink, for nobody else", "go", x86, 89, [6]uint64{}, denied},
		{"sysinfo, for nobody else", "go", x86, 99, [6]uint64{}, denied},
		{"ptrace", "server", x86, 101, [6]uint64{}, denied},
		{"bpf", "server", x86, 321, [6]uint64{}, denied},
		{"clone3", "server", x86, 435, [6]uint64{}, errno | uint32(syscall.ENOSYS)},
		{"i386's numbering", "server", i386, 3, [6]uint64{}, kill},
		{"x32's numbering", "server", x86, 0x40000000, [6]uint64{}, kill},
		{"a thread", "server", x86, 56, [6]uint64{0x3d0f00}, allow},
		{"a process", "server", x86, 56, [6]uint64{17}, denied},
		{"fork", "server", x86, 57, [6]uint64{}, denied},
		{"vfork", "server", x86, 58, [6]uint64{}, denied},
		{"memory", "server", x86, 9, [6]uint64{0, 4096, 3, 0x22}, allow},
		{"executable memory", "server", x86, 9, [6]uint64{0, 4096, 7, 0x22}, denied},
		{"a mapped file", "server", x86, 9, [6]uint64{0, 4096, 1, 2, 3}, denied},
		{"mprotect to executable", "server", x86, 10, [6]uint64{0, 4096, 5}, denied},
		{"mprotect", "server", x86, 10, [6]uint64{0, 4096, 3}, allow},
		{"TCP", "server", x86, 41, [6]uint64{2, 0x80801, 0}, allow},
		{"TCP by name", "server", x86, 41, [6]uint64{2, 1, 6}, allow},
		{"UDP", "server", x86, 41, [6]uint64{2, 2, 0}, denied},
		{"MPTCP", "server", x86, 41, [6]uint64{2, 1, 262}, denied},
		{"IPv6", "server", x86, 41, [6]uint64{10, 1, 0}, denied},
		{"netlink", "server", x86, 41, [6]uint64{16, 3, 0}, denied},
		{"netlink for the proxy", "go", x86, 41, [6]uint64{16, 3, 0}, denied},
		{"fsync, for what the proxy writes down", "go", x86, 74, [6]uint64{3}, allow},
		{"renameat, for that", "go", x86, 264, [6]uint64{}, allow},
		{"UDP for the proxy", "go", x86, 41, [6]uint64{2, 2, 0}, allow},
		{"MPTCP for the proxy", "go", x86, 41, [6]uint64{10, 1, 262}, denied},
		{"PR_SET_DUMPABLE", "server", x86, 157, [6]uint64{4, 0}, denied},
		{"PR_SET_NAME", "server", x86, 157, [6]uint64{15}, allow},
		{"reading a limit", "server", x86, 302, [6]uint64{0, 7, 0, 1}, allow},
		{"setting a limit", "server", x86, 302, [6]uint64{0, 7, 1 << 40, 0}, denied},
		{"sending", "server", x86, 44, [6]uint64{3, 0, 0, 0x4040}, allow},
		{"sending from many places", "server", x86, 46, [6]uint64{3, 0, 0x4040}, allow},
		{"another ioctl", "server", x86, 16, [6]uint64{0, 0x5412}, denied},
	} {
		if got := run(t, compile(filters[c.filter]), c.arch, c.number, c.a); got != c.want {
			t.Errorf("%s: %#x, want %#x", c.what, got, c.want)
		}
	}
}
