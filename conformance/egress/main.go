// Command egress is diamondback's outbound proxy. See package proxy for the
// protocol, and docs/ARCHITECTURE.md, decision 2, for why it exists.
//
//	egress -listen 127.0.0.1:2584
//
// SSL_CERT_FILE and SSL_CERT_DIR name other roots than the system's.
//
// EGRESS_SMTP_URL, or the file that EGRESS_SMTP_URL_FILE names, has the server
// that mail goes to: smtp://user:password@host:587 or smtps://user:password@host.
// It isn't a flag, since every user of the machine can read those.
//
// EGRESS_STORAGE_URL is where the server's backups go, if that isn't on the public internet or has no TLS:
// http://minio.lan:9000/bucket. Nothing but the backups gets there. A bucket with a public address needs no such word.
package main

import (
	"context"
	"errors"
	"flag"
	"log"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"diamondback/conformance/egress/proxy"
)

func main() {
	listen := flag.String("listen", "127.0.0.1:2584", "loopback address to listen on")
	quiet := flag.Bool("quiet", false, "don't log failed requests")
	flag.Parse()

	cfg := proxy.Config{Log: log.Default()}
	if *quiet {
		cfg.Log = nil
	}
	mail, err := mailServer()
	if err != nil {
		log.Fatal("egress: ", err)
	}
	cfg.Mail = mail
	if text := os.Getenv("EGRESS_STORAGE_URL"); text != "" {
		if cfg.Storage, err = proxy.ParseStorage(text); err != nil {
			log.Fatal("egress: EGRESS_STORAGE_URL: ", err)
		}
	}
	l, err := proxy.Listen(*listen)
	if err != nil {
		log.Fatal("egress: ", err)
	}
	s := proxy.Server(proxy.New(cfg))
	s.Handler = proxy.Resting(s.Handler)
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	drained := make(chan struct{})
	go func() {
		defer close(drained)
		<-ctx.Done()
		grace, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		s.Shutdown(grace)
	}()
	log.Printf("egress: listening on %s", l.Addr())
	if err := s.Serve(l); !errors.Is(err, http.ErrServerClosed) {
		log.Fatal("egress: ", err)
	}
	<-drained
}

// mailServer is nil if there is none.
func mailServer() (*proxy.MailServer, error) {
	text, path := os.Getenv("EGRESS_SMTP_URL"), os.Getenv("EGRESS_SMTP_URL_FILE")
	if text != "" && path != "" {
		return nil, errors.New("EGRESS_SMTP_URL and EGRESS_SMTP_URL_FILE are both set")
	}
	if path != "" {
		b, err := os.ReadFile(path)
		if err != nil {
			return nil, err
		}
		text = strings.TrimSpace(string(b))
	} else if text == "" {
		return nil, nil
	}
	return proxy.ParseMailServer(text)
}
