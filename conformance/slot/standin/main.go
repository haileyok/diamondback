// Command standin can take diamondback's place in the slot, with -pack. It
// proves that the launcher, the forwarder and the egress proxy do their work
// inside the harness: it reads diamondback's settings, listens where it is told,
// and has no TLS, so what it fetches comes through the egress proxy.
//
//	GET /xrpc/_health    what the harness waits for
//	GET /env             the settings it got
//	GET /fetch?url=U     U through the egress proxy: status, Egress-Error, start of the body
//	GET /txt?name=N      N's TXT records through the egress proxy
//	GET /exit?code=N     end, to see what the harness makes of it
package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
)

func main() {
	egress := os.Getenv("DIAMONDBACK_EGRESS")
	http.HandleFunc("/xrpc/_health", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
		io.WriteString(w, `{"version":"standin"}`)
	})
	http.HandleFunc("/env", func(w http.ResponseWriter, _ *http.Request) {
		json.NewEncoder(w).Encode(os.Environ())
	})
	http.HandleFunc("/fetch", func(w http.ResponseWriter, r *http.Request) {
		u, err := url.Parse(r.FormValue("url"))
		if err != nil {
			http.Error(w, err.Error(), 400)
			return
		}
		get(w, egress, u.String(), u.Host)
	})
	http.HandleFunc("/txt", func(w http.ResponseWriter, r *http.Request) {
		get(w, egress, "/dns/txt?name="+url.QueryEscape(r.FormValue("name")), egress)
	})
	http.HandleFunc("/exit", func(_ http.ResponseWriter, r *http.Request) {
		code, _ := strconv.Atoi(r.FormValue("code"))
		os.Exit(code)
	})
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGTERM)
	go func() {
		<-stop
		log.Print("standin: stopping")
		os.Exit(0)
	}()
	log.Fatal(http.ListenAndServe(os.Getenv("DIAMONDBACK_LISTEN"), nil))
}

// get writes the request by hand, in the form that diamondback uses.
func get(w http.ResponseWriter, egress, target, host string) {
	c, err := net.Dial("tcp", egress)
	if err != nil {
		http.Error(w, err.Error(), 500)
		return
	}
	defer c.Close()
	fmt.Fprintf(c, "GET %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\nEgress-Timeout-Ms: 5000\r\n\r\n", target, host)
	resp, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		http.Error(w, err.Error(), 500)
		return
	}
	body, _ := io.ReadAll(io.LimitReader(resp.Body, 300))
	fmt.Fprintf(w, "%d %s %s\n", resp.StatusCode, resp.Header.Get("Egress-Error"), strings.TrimSpace(string(body)))
}
