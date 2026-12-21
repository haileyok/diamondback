// Package backlog makes the queue of connections that wait for an accept longer.
// Go takes its length from a file in /proc that confine doesn't let a program
// read, and falls back to 128. When a unix socket's queue is full, the next
// connect fails at once, and the visitor gets a 502.
package backlog

import "syscall"

// Raise may be called on a socket that listens already.
func Raise(l syscall.Conn) error {
	raw, err := l.SyscallConn()
	if err != nil {
		return err
	}
	var failed error
	if err := raw.Control(func(fd uintptr) { failed = syscall.Listen(int(fd), 4096) }); err != nil {
		return err
	}
	return failed
}
