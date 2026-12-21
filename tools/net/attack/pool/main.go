// Every pool of connections has this race: bytes that follow a response may come after the next request went out, and look like its answer. This counts how
// often that happens to a client of Go's net/http, for comparison with `a_late_answer_to_nothing` (../probes.rs). An upstream answers each
// request, and after a pause sends a whole response that nobody asked for.
//
//	pool PAUSE_US THINK_US ROUNDS
package main

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"strconv"
	"syscall"
	"time"
)

// Linux remembers each connection of the whole machine for up to two minutes, and beyond 262,144 nobody on it gets a new one. So this starts itself once more on a loopback of its own, unless it has one.
func goAlone() {
	if interfaces, err := net.Interfaces(); err == nil && len(interfaces) == 1 && interfaces[0].Flags&net.FlagLoopback != 0 {
		return
	}
	program, _ := os.Executable()
	bwrap, err := exec.LookPath("bwrap")
	if err == nil {
		err = syscall.Exec(bwrap, append([]string{"bwrap", "--dev-bind", "/", "/", "--unshare-net", "--unshare-pid", "--proc", "/proc", "--die-with-parent", program}, os.Args[1:]...), os.Environ())
	}
	fmt.Fprintln(os.Stderr, "this opens thousands of connections and runs only on a loopback of its own, but bwrap doesn't start:", err)
	os.Exit(2)
}

func main() {
	goAlone()
	pause, _ := strconv.Atoi(os.Args[1])
	think, _ := strconv.Atoi(os.Args[2])
	rounds, _ := strconv.Atoi(os.Args[3])
	listener, _ := net.Listen("tcp", "127.0.0.1:0")
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go func() {
				reader := bufio.NewReader(conn)
				for {
					if _, err := http.ReadRequest(reader); err != nil {
						return
					}
					io.WriteString(conn, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
					time.Sleep(time.Duration(pause) * time.Microsecond)
					io.WriteString(conn, "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npoison")
				}
			}()
		}
	}()
	proxy, _ := url.Parse("http://" + listener.Addr().String())
	client := &http.Client{Transport: &http.Transport{Proxy: http.ProxyURL(proxy)}}
	poison, failed := 0, 0
	for i := 0; i < rounds; i++ {
		response, err := client.Get("http://up.example/x")
		if err != nil {
			failed++
			continue
		}
		body, _ := io.ReadAll(response.Body)
		response.Body.Close()
		if string(body) == "poison" {
			poison++
		}
		time.Sleep(time.Duration(think) * time.Microsecond)
	}
	fmt.Printf("Go, %d us before the extra response, %d us before the next request: %d of %d answers were for nobody, %d failed\n", pause, think, poison, rounds, failed)
}
