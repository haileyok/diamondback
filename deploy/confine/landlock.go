package main

import (
	"fmt"
	"strconv"
	"syscall"
	"unsafe"
)

// Landlock's rights over files, by linux/landlock.h.
const (
	execute  = 1 << 0
	readFile = 1 << 2
	readDir  = 1 << 3
	device   = 1<<6 | 1<<11 // make a device
	socket   = 1 << 9
	special  = socket | 1<<10 | 1<<12 // make a socket, a pipe, a symbolic link
	allFiles = 1<<16 - 1              // all rights of ABI 5
	mayWrite = allFiles &^ (execute | device | special)

	bindTCP    = 1 << 0
	connectTCP = 1 << 1

	scopes = 1<<0 | 1<<1 // no abstract unix sockets, no signals, to processes outside
)

type attributes struct{ files, net, scoped uint64 }

// landlock leaves the program its own file, the folders and the ports it was
// given. The kernel has to know all of it, or nothing starts.
func (s *settings) landlock(program string) error {
	version, _, _ := syscall.RawSyscall(444, 0, 0, 1)
	if int(version) < 6 {
		return fmt.Errorf("the kernel has version %d, and this needs 6", int(version))
	}
	all := attributes{allFiles, bindTCP | connectTCP, scopes}
	rules, _, e := syscall.RawSyscall(444, uintptr(unsafe.Pointer(&all)), unsafe.Sizeof(all), 0)
	if e != 0 {
		return e
	}
	defer syscall.Close(int(rules))

	file := func(path string, rights uint64) error {
		fd, err := syscall.Open(path, 0x200000|syscall.O_CLOEXEC, 0) // O_PATH
		if err != nil {
			return fmt.Errorf("%s: %w", path, err)
		}
		defer syscall.Close(fd)
		// The kernel's struct is packed: 8 bytes of rights, 4 of descriptor.
		attribute := struct {
			rights uint64
			fd     int32
		}{rights, int32(fd)}
		if _, _, e := syscall.RawSyscall6(445, rules, 1, uintptr(unsafe.Pointer(&attribute)), 0, 0, 0); e != 0 {
			return fmt.Errorf("%s: %w", path, e)
		}
		return nil
	}
	port := func(text string, rights uint64) error {
		number, err := strconv.ParseUint(text, 10, 16)
		if err != nil {
			return err
		}
		attribute := struct{ rights, port uint64 }{rights, number}
		if _, _, e := syscall.RawSyscall6(445, rules, 2, uintptr(unsafe.Pointer(&attribute)), 0, 0, 0); e != 0 {
			return e
		}
		return nil
	}
	if err := file(program, execute|readFile); err != nil {
		return err
	}
	for _, folder := range s.rw {
		if err := file(folder, mayWrite); err != nil {
			return err
		}
	}
	for _, folder := range s.sockets {
		if err := file(folder, mayWrite|socket); err != nil {
			return err
		}
	}
	for _, folder := range s.ro {
		rights := uint64(readFile | readDir)
		var stat syscall.Stat_t
		if syscall.Stat(folder, &stat) == nil && stat.Mode&syscall.S_IFMT != syscall.S_IFDIR {
			rights = readFile
		}
		if err := file(folder, rights); err != nil {
			return err
		}
	}
	for _, number := range s.listen {
		if err := port(number, bindTCP); err != nil {
			return err
		}
	}
	for _, number := range s.connect {
		if err := port(number, connectTCP); err != nil {
			return err
		}
	}
	if _, _, e := syscall.RawSyscall(446, rules, 0, 0); e != 0 {
		return e
	}
	return nil
}
