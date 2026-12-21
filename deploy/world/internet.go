package main

import (
	"bufio"
	"crypto/tls"
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// An internet for one egress proxy that stands behind its real fence (deploy/check-fence). `gate` has its addresses on the proxy's own loopback, which the fence lets
// through. Here the proxy's network has a cable to this program's, and every address in the world is at the other end. The names are in FOLDER/names, as `NAME ADDRESS..`.
func internet(folder string) error {
	at := func(name string) (four, six []netip.Addr) {
		text, _ := os.ReadFile(filepath.Join(folder, "names"))
		for line := range strings.Lines(string(text)) {
			if words := strings.Fields(line); len(words) > 0 && words[0] == name {
				for _, one := range words[1:] {
					if a := netip.MustParseAddr(one); a.Is4() {
						four = append(four, a)
					} else {
						six = append(six, a)
					}
				}
			}
		}
		return four, six
	}
	asked, err := net.ListenPacket("udp4", "1.1.1.1:53")
	if err != nil {
		return err
	}
	go func() {
		buffer := make([]byte, 1500)
		for {
			n, from, err := asked.ReadFrom(buffer)
			if err != nil {
				log.Fatal(err)
			}
			if answer := allOf(buffer[:n], at); len(answer) > 512 {
				// Only the question, and that there is more over TCP.
				answer[2], answer[6], answer[7] = answer[2]|2, 0, 0
				asked.WriteTo(answer[:n], from)
			} else if answer != nil {
				asked.WriteTo(answer, from)
			}
		}
	}()
	names, err := net.Listen("tcp4", "1.1.1.1:53")
	if err != nil {
		return err
	}
	go func() {
		for {
			c, err := names.Accept()
			if err != nil {
				log.Fatal(err)
			}
			go func() {
				defer c.Close()
				c.SetDeadline(time.Now().Add(30 * time.Second))
				for {
					var size [2]byte
					if _, err := io.ReadFull(c, size[:]); err != nil {
						return
					}
					question := make([]byte, binary.BigEndian.Uint16(size[:]))
					if _, err := io.ReadFull(c, question); err != nil {
						return
					}
					answer := allOf(question, at)
					if len(question) > 12 && string(question[12:]) == whoami {
						if _, err := os.Stat(filepath.Join(folder, "nobody-says-where")); err == nil {
							return
						}
						answer = whereWeAre(question)
					}
					c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(answer))), answer...))
				}
			}()
		}
	}()
	pair, err := tls.LoadX509KeyPair(filepath.Join(folder, "ca.pem"), filepath.Join(folder, "key.pem"))
	if err != nil {
		return err
	}
	papersOf, err := papers(pair, func(string) bool { return true })
	if err != nil {
		return err
	}
	l, err := net.Listen("tcp", ":443")
	if err != nil {
		return err
	}
	log.Print("ready")
	return (&http.Server{TLSConfig: papersOf, ErrorLog: log.New(io.Discard, "", 0), Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if to, ok := strings.CutPrefix(r.URL.Path, "/to/"); ok {
			http.Redirect(w, r, "https://"+to, http.StatusFound)
			return
		}
		fmt.Fprintf(w, "reached %s", r.Context().Value(http.LocalAddrContextKey))
	})}).ServeTLS(l, "", "")
}

// allOf answers a question for a name's addresses with every one that it has.
func allOf(question []byte, at func(string) (four, six []netip.Addr)) []byte {
	answer := lookUp(question)
	if answer == nil {
		return nil
	}
	end := len(question)
	for one := 12; one < len(question); one += 1 + int(question[one]) {
		if question[one] == 0 {
			end = one + 5
			break
		}
	}
	var labels []string
	for one := 12; question[one] != 0; one += 1 + int(question[one]) {
		labels = append(labels, strings.ToLower(string(question[one+1:one+1+int(question[one])])))
	}
	four, six := at(strings.Join(labels, "."))
	answer = append(answer[:0:0], answer[:end]...)
	answer[3] &^= 3
	if len(four)+len(six) == 0 {
		answer[3] |= 3
	}
	kind, found := binary.BigEndian.Uint16(question[end-4:]), four
	if kind == 28 {
		found = six
	} else if kind != 1 {
		found = nil
	}
	for _, one := range found {
		answer = append(append(answer, 0xc0, 12, byte(kind>>8), byte(kind), 0, 1, 0, 0, 0, 0, 0, byte(one.BitLen()/8)), one.AsSlice()...)
	}
	binary.BigEndian.PutUint16(answer[6:], uint16(len(found)))
	return answer
}

// visitors sends what stands on its input, a line `COUNT METHOD URL` each, through the proxy at the socket, COUNT at once, and # in it is their number. It says what
// came back, and how long the slowest took. A line that begins with & doesn't hold up the next one.
func visitors(socket string) error {
	var all, before sync.WaitGroup
	lines := bufio.NewScanner(os.Stdin)
	for lines.Scan() {
		text, beside := strings.CutPrefix(lines.Text(), "&")
		var count int
		var method, url string
		if _, err := fmt.Sscan(text, &count, &method, &url); err != nil {
			return err
		}
		group := &before
		if beside {
			group = &all
		}
		group.Go(func() {
			var mu sync.Mutex
			var one sync.WaitGroup
			said, slowest := map[string]int{}, time.Duration(0)
			for number := range count {
				one.Go(func() {
					began := time.Now()
					got := visit(socket, method, strings.ReplaceAll(url, "#", fmt.Sprint(number)))
					mu.Lock()
					defer mu.Unlock()
					said[got]++
					slowest = max(slowest, time.Since(began))
				})
			}
			one.Wait()
			for got, times := range said {
				fmt.Printf("%s %s: %d times %s, %d ms\n", method, url, times, got, slowest.Milliseconds())
			}
		})
		if !beside {
			before.Wait()
		}
	}
	all.Wait()
	return lines.Err()
}

func visit(socket, method, url string) string {
	c, err := net.Dial("unix", socket)
	if err != nil {
		return err.Error()
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(30 * time.Second))
	host, _, _ := strings.Cut(strings.TrimPrefix(url, "https://"), "/")
	fmt.Fprintf(c, "%s %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\nContent-Length: 0\r\nEgress-Timeout-Ms: 8000\r\nEgress-Redirects: 2\r\nEgress-Max-Body: 65536\r\n\r\n", method, url, host)
	answer, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		return err.Error()
	}
	defer answer.Body.Close()
	body, _ := io.ReadAll(answer.Body)
	if why := answer.Header.Get("Egress-Error"); why != "" {
		return fmt.Sprintf("%d %s", answer.StatusCode, why)
	}
	return fmt.Sprintf("%d %s", answer.StatusCode, body)
}

// knock sends one packet to each address and port, whoever is there, and waits for nobody.
func knock(places []string) error {
	var all sync.WaitGroup
	for _, one := range places {
		all.Go(func() {
			if c, err := net.DialTimeout("tcp", one, 500*time.Millisecond); err == nil {
				c.Close()
			}
		})
	}
	all.Wait()
	return nil
}
