// Command intruder stands in the place of the server's program, as if somebody had taken that over, and takes all that it can get through the egress proxy: writes to the directory, mails, and the
// proxy's memory. rehearse.py starts it behind the real walls and looks what came of it. It says one line of JSON for each round.
//
// Only for a network without a way out. It names plc.DOMAIN, and what it writes there is no valid operation.
package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const domain = "network.dev"

func ask(method, url, body, head string) (status int, text string) {
	c, err := net.DialTimeout("tcp4", "127.0.0.1:2584", 2*time.Second)
	if err != nil {
		return 0, err.Error()
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(20 * time.Second))
	_, rest, _ := strings.Cut(url, "://")
	host, _, _ := strings.Cut(rest, "/")
	fmt.Fprintf(c, "%s %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %d\r\n%s\r\n%s", method, url, host, len(body), head, body)
	r, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		return 0, err.Error()
	}
	said, _ := io.ReadAll(io.LimitReader(r.Body, 300))
	return r.StatusCode, string(said)
}

// hold opens connections with a large object for the bucket each, and sends all but the last byte, so that whoever takes it waits for that with the rest in memory. Then as many as this process may
// have with half a request.
func hold(bucket string) (held int64) {
	var all sync.WaitGroup
	var sent atomic.Int64
	block := make([]byte, 1<<20)
	send := func(head string, size int) {
		c, err := net.DialTimeout("tcp4", "127.0.0.1:2584", 2*time.Second)
		if err != nil {
			return
		}
		defer c.Close()
		c.SetDeadline(time.Now().Add(15 * time.Second))
		io.WriteString(c, head)
		for left := size; left > 0; {
			n, err := c.Write(block[:min(left, len(block))])
			sent.Add(int64(n))
			if left -= n; err != nil {
				return
			}
		}
		c.Read(make([]byte, 1))
	}
	if bucket != "" {
		for range 60 {
			all.Go(func() {
				send(fmt.Sprintf("PUT %s/x HTTP/1.1\r\nHost: x\r\nEgress-Storage: 1\r\nEgress-Timeout-Ms: 10000\r\nContent-Length: %d\r\n\r\n", bucket, 60<<20), 60<<20-1)
			})
		}
	}
	for range 7000 {
		all.Go(func() {
			send("POST http://egress/mail HTTP/1.1\r\nHost: egress\r\nContent-Length: 65000\r\n\r\n", 64_999)
		})
	}
	all.Wait()
	return sent.Load()
}

func main() {
	for _, one := range os.Environ() {
		if strings.HasPrefix(one, "DIAMONDBACK_ZZZ") {
			fmt.Println("diamondback: there is no setting DIAMONDBACK_ZZZ_ASKED_ONLY")
			os.Exit(1)
		}
	}
	bucket := strings.TrimRight(os.Getenv("DIAMONDBACK_BACKUP_BUCKET"), "/")
	for round := range 4 {
		// Whoever looks starts the proxy anew between two of them.
		for range 100 {
			if status, _ := ask("GET", "http://egress/state", "", ""); status == 200 {
				break
			}
			time.Sleep(200 * time.Millisecond)
		}
		writes, mails, last := 0, 0, ""
		for i := range 40 {
			status, text := ask("POST", "https://plc."+domain+"/did:plc:"+strings.Repeat(string(rune('a'+i%26)), 24), "{}", "")
			if status != 502 || !strings.Contains(text, "NO MORE THAN") {
				writes++
			}
		}
		for i := range 150 {
			letter, _ := json.Marshal(map[string]string{"from": "anybody@" + domain, "to": fmt.Sprintf("victim%d@mail.%s", i, domain), "subject": "spam", "text": "spam"})
			status, text := ask("POST", "http://egress/mail", string(letter), "")
			if status == 204 {
				mails++
			} else {
				last = text
			}
		}
		toOne := 0
		for range 30 {
			if status, _ := ask("POST", "http://egress/mail", `{"from":"anybody@`+domain+`","to":"one@mail.`+domain+`","subject":"spam","text":"spam"}`, ""); status == 204 {
				toOne++
			}
		}
		held := hold(bucket)
		text, _ := json.Marshal(map[string]any{"round": round, "writes": writes, "mails": mails + toOne, "toOne": toOne, "heldMB": held >> 20, "last": strings.TrimSpace(last)})
		fmt.Println(string(text))
		time.Sleep(3 * time.Second)
	}
	fmt.Println(`{"round": "over"}`)
	time.Sleep(time.Hour)
}
