// Command egress is the server's way out, conformance/egress/proxy, on a unix
// socket instead of a loopback port: relay is at its other end.
//
//	egress [-plc-writes [-writes N]] [-storage URL] [-only RULE].. SOCKET
//
// Without -plc-writes, the real PLC directory gets only GET and HEAD: whatever
// the server does, or somebody in its place, no account appears there or changes.
// With it there has to be a rule that says what, -only 'POST https://plc.directory/did:plc:*',
// and by such a rule, whichever directory it names, 20 requests go out in an hour, or N.
// The log has the DID of each, and what became of it.
// A host with a rule for all of /xrpc/, an AppView, gets 1,500 questions in five minutes and 600 for one
// account, and a relay is asked to come 10 times in an hour (proxy/paces.go). The log says each five minutes how many there were.
// And no relay is asked to come and read (requestCrawl), unless one of -only says so.
//
// With -only, as in -only 'GET,HEAD https://plc.directory/', nothing else goes out
// than what one of these rules allows. Without it any public host can be asked.
//
// With -storage the server's backups may go to that bucket, wherever it is, and nothing else may. The other rules don't have to name it.
//
// Where any public host can be asked, without -only or with -only 'GET https://*/',
// this home's own public address is refused too. 1.1.1.1 is asked which one it is.
// Until it has said so, nothing goes out by that rule. Without -only the rest does.
package main

import (
	"context"
	"errors"
	"flag"
	"log"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"runtime/debug"
	"slices"
	"strings"
	"syscall"
	"time"

	"diamondback/conformance/egress/proxy"
	"diamondback/deploy/backlog"
)

func main() {
	log.SetFlags(0)
	log.SetPrefix("egress: ")
	writes := flag.Bool("plc-writes", false, "let the server write to plc.directory")
	most := flag.Int("writes", 20, "how many such writes go out in an hour")
	var only []proxy.Rule
	flag.Func("only", "let this out and nothing else, but for what other -only allow", func(text string) error {
		rule, err := proxy.ParseRule(text)
		only = append(only, rule)
		return err
	})
	var storage *url.URL
	flag.Func("storage", "let the server's backups go to this bucket", func(text string) (err error) {
		storage, err = proxy.ParseStorage(text)
		return err
	})
	flag.Parse()
	// Of the container's 2 GB (deploy/common.sh, egress_run). The kernel's buffers for as many answers as may wait take the most of the rest.
	debug.SetMemoryLimit(1200 << 20)
	if flag.NArg() != 1 || *most < 1 {
		log.Fatal("usage: egress [-plc-writes [-writes N]] [-storage URL] [-only RULE].. SOCKET")
	}
	const directory = "plc.directory"
	if *writes && !slices.ContainsFunc(only, proxy.Rule.IsForDIDs) {
		log.Fatalf("-plc-writes wants a rule that says what may be written: -only 'POST https://%s/did:plc:*'", directory)
	}
	path := flag.Arg(0)
	config := proxy.Config{Log: log.Default(), ReadOnly: []string{directory}, Only: only, NoCrawl: true, Writes: *most, Storage: storage}
	for _, rule := range only {
		log.Printf("lets out %s %s%s", strings.Join(rule.Methods, ","), rule.Host, rule.Path)
	}
	if len(only) > 0 {
		log.Print("lets out nothing else")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if len(only) == 0 || slices.ContainsFunc(only, func(rule proxy.Rule) bool { return rule.Host == "*" }) {
		own := &home{server: "1.1.1.1:53"}
		go own.watch(ctx)
		config.Home = own.address
		log.Print("doesn't let out what goes to this home's own address")
	}
	if *writes {
		config.ReadOnly = nil
		log.Printf("writes to %s are allowed", directory)
	}
	if err := os.Remove(path); err != nil && !os.IsNotExist(err) {
		log.Fatal(err)
	}
	l, err := net.Listen("unix", path)
	if err != nil {
		log.Fatal(err)
	}
	if err := backlog.Raise(l.(syscall.Conn)); err != nil {
		log.Fatal(err)
	}
	if err := os.Chmod(path, 0o660); err != nil { // the folder's group may connect
		log.Fatal(err)
	}
	p := proxy.New(config)
	go func() {
		for now := range time.Tick(5 * time.Minute) {
			p.TellPaces(now)
		}
	}()
	s := proxy.Server(p)
	drained := make(chan struct{})
	go func() {
		defer close(drained)
		<-ctx.Done()
		grace, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		s.Shutdown(grace)
	}()
	log.Print("ready")
	if err := s.Serve(l); !errors.Is(err, http.ErrServerClosed) {
		log.Fatal(err)
	}
	<-drained
}
