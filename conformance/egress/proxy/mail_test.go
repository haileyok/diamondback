package proxy

import (
	"bufio"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"io"
	"log"
	"mime"
	"mime/quotedprintable"
	"net"
	"net/http"
	"net/http/httptest"
	"net/mail"
	"strings"
	"testing"
	"time"
)

// postOffice is a mail server that takes one mail for each connection.
type postOffice struct {
	starttls bool // offers it
	implicit bool
	auth     string // the user and the password it wants, as AUTH PLAIN has them
	refuse   string // answers 550 to this command
	refusal  string // with these words
	stall    string // never answers this one
	hangUp   string // closes the connection at this one
	config   *tls.Config

	mails chan sent
}

type sent struct {
	from, to, helo string
	data           string
	secure         bool // when the mail came
}

func (o *postOffice) serve(conn net.Conn) {
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(20 * time.Second))
	s := sent{}
	if o.implicit {
		conn, s.secure = tls.Server(conn, o.config), true
	}
	in := bufio.NewReader(conn)
	say := func(line string) { io.WriteString(conn, line+"\r\n") }
	say("220 office")
	isKnown := o.auth == ""
	for {
		line, err := in.ReadString('\n')
		if err != nil {
			return
		}
		line = strings.TrimRight(line, "\r\n")
		verb, rest, _ := strings.Cut(line, " ")
		verb = strings.ToUpper(verb)
		switch verb {
		case o.refuse:
			if o.refusal != "" {
				say(o.refusal)
			} else {
				say("550 no such bob@example.com here")
			}
			continue
		case o.stall:
			io.Copy(io.Discard, conn)
			return
		case o.hangUp:
			return
		}
		switch verb {
		case "EHLO":
			s.helo = rest
			if o.starttls && !s.secure {
				say("250-office")
				say("250 STARTTLS")
			} else {
				say("250-office")
				say("250-8BITMIME")
				say("250 AUTH PLAIN")
			}
		case "STARTTLS":
			say("220 go on")
			conn = tls.Server(conn, o.config)
			in = bufio.NewReader(conn)
			s.secure = true
		case "AUTH":
			b, _ := base64.StdEncoding.DecodeString(strings.TrimPrefix(rest, "PLAIN "))
			if string(b) != "\x00"+strings.ReplaceAll(o.auth, ":", "\x00") {
				say("535 wrong")
				continue
			}
			isKnown = true
			say("235 ok")
		case "MAIL":
			if !isKnown {
				say("530 who are you")
				continue
			}
			s.from = rest
			say("250 ok")
		case "RCPT":
			s.to = rest
			say("250 ok")
		case "DATA":
			say("354 go on")
			for {
				line, err := in.ReadString('\n')
				if err != nil {
					return
				}
				if line == ".\r\n" {
					break
				}
				s.data += strings.TrimPrefix(line, ".")
			}
			if o.refuse == "." {
				say("554 spam")
				continue
			}
			o.mails <- s
			say("250 ok")
		case "QUIT":
			say("221 bye")
			return
		default:
			say("500 what")
		}
	}
}

// open starts the office, and a proxy whose mail server has this URL. Whatever
// the URL's host is, connections go to the office.
func (o *postOffice) open(t *testing.T, server string) *httptest.Server {
	t.Helper()
	// Its certificate is for example.com and 127.0.0.1.
	cert := httptest.NewUnstartedServer(nil)
	cert.StartTLS()
	t.Cleanup(cert.Close)
	o.config = &tls.Config{Certificates: cert.TLS.Certificates}
	roots := x509.NewCertPool()
	roots.AddCert(cert.Certificate())
	o.mails = make(chan sent, 10)
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	go func() {
		for {
			conn, err := l.Accept()
			if err != nil {
				return
			}
			go o.serve(conn)
		}
	}()
	m, err := ParseMailServer(server)
	if err != nil {
		t.Fatal(err)
	}
	p := httptest.NewServer(New(Config{Roots: roots, Mail: m, ConnectMail: func(ctx context.Context, network, _ string) (net.Conn, error) {
		return new(net.Dialer).DialContext(ctx, network, l.Addr().String())
	}}))
	t.Cleanup(p.Close)
	return p
}

func post(t *testing.T, p *httptest.Server, body string) (status int, code, text string) {
	t.Helper()
	r, _ := http.NewRequest("POST", p.URL+"/mail", strings.NewReader(body))
	r.Header.Set("Egress-Timeout-Ms", "700")
	resp, err := http.DefaultClient.Do(r)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, resp.Header.Get("Egress-Error"), string(b)
}

const good = `{"from":"noreply@pds.zz","to":"bob@example.com","subject":"Your code is ABCDE-FGHIJ","text":"Hello,\n.\nthe code is ABCDE-FGHIJ. Grüße\n"}`

func TestMail(t *testing.T) {
	for _, c := range []struct {
		name, server string
		office       postOffice
		helo         string
	}{
		{"STARTTLS", "smtp://me:pass@example.com", postOffice{starttls: true, auth: "me:pass"}, "[127.0.0.1]"},
		{"TLS", "smtps://me:p%40ss@example.com:465", postOffice{implicit: true, auth: "me:p@ss"}, "[127.0.0.1]"},
		{"no password", "smtp://example.com:587", postOffice{starttls: true}, "[127.0.0.1]"},
		{"this machine", "smtp://127.0.0.1:1025", postOffice{}, "localhost"},
	} {
		t.Run(c.name, func(t *testing.T) {
			p := c.office.open(t, c.server)
			if status, code, text := post(t, p, good); status != 204 || code != "" || text != "" {
				t.Fatal(status, code, text)
			}
			s := <-c.office.mails
			if !strings.HasPrefix(s.from, "FROM:<noreply@pds.zz>") || s.to != "TO:<bob@example.com>" || s.helo != c.helo {
				t.Errorf("%+v", s)
			}
			if want := c.name != "this machine"; s.secure != want {
				t.Errorf("TLS: %v", s.secure)
			}
			m, err := mail.ReadMessage(strings.NewReader(s.data))
			if err != nil {
				t.Fatal(err)
			}
			h := m.Header
			if h.Get("From") != "noreply@pds.zz" || h.Get("To") != "bob@example.com" || h.Get("Subject") != "Your code is ABCDE-FGHIJ" {
				t.Errorf("%v", h)
			}
			if at, err := h.Date(); err != nil || time.Since(at).Abs() > time.Minute {
				t.Errorf("Date: %v %v", at, err)
			}
			if id := h.Get("Message-Id"); len(id) < 30 || !strings.HasSuffix(id, "@pds.zz>") {
				t.Errorf("Message-ID: %s", id)
			}
			b, err := io.ReadAll(quotedprintable.NewReader(m.Body))
			if text := strings.ReplaceAll(string(b), "\r\n", "\n"); err != nil || strings.TrimSpace(text) != "Hello,\n.\nthe code is ABCDE-FGHIJ. Grüße" {
				t.Errorf("%q %v", b, err)
			}
		})
	}
}

func TestMailInOtherLetters(t *testing.T) {
	o := postOffice{}
	p := o.open(t, "smtp://localhost")
	if status, _, text := post(t, p, `{"from":"a@b.zz","to":"c@d.zz","subject":"Schlüssel für 日本","text":""}`); status != 204 {
		t.Fatal(status, text)
	}
	m, err := mail.ReadMessage(strings.NewReader((<-o.mails).data))
	if err != nil {
		t.Fatal(err)
	}
	if got, err := new(mime.WordDecoder).DecodeHeader(m.Header.Get("Subject")); err != nil || got != "Schlüssel für 日本" {
		t.Errorf("%q %v", got, err)
	}
}

func TestMailThatIsNotSent(t *testing.T) {
	for _, c := range []struct {
		name, server string
		office       postOffice
		status       int
		code         string
	}{
		{"wrong password", "smtp://me:wrong@example.com", postOffice{starttls: true, auth: "me:pass"}, 502, ErrMailServer},
		{"no password", "smtp://example.com", postOffice{starttls: true, auth: "me:pass"}, 502, ErrMailServer},
		{"unknown recipient", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT"}, 502, ErrMail},
		// Only the status of the enhanced codes tells that nobody will ever read it, and only at this command.
		{"no such mailbox", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550 5.1.1 <bob@example.com>: no such user"}, 502, ErrNoMailbox},
		{"no such mailbox in two lines", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550-5.1.1 The account bob@example.com\r\n550 5.1.1 doesn't exist"}, 502, ErrNoMailbox},
		{"no such host", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550 5.1.2 no such domain"}, 502, ErrNoMailbox},
		{"a host that takes no mail", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "556 5.1.10 null MX"}, 502, ErrNoMailbox},
		{"the quota", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550 5.4.5 daily quota exceeded"}, 502, ErrMail},
		{"a block", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550 5.7.1 blocked"}, 502, ErrMail},
		{"a full mailbox", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "552 5.2.2 bob@example.com is full"}, 502, ErrMail},
		{"not now", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "450 5.1.1 try again"}, 502, ErrMail},
		{"the sender's mailbox at the recipient", "smtp://example.com", postOffice{starttls: true, refuse: "RCPT", refusal: "550 5.1.8 no such sender"}, 502, ErrMail},
		{"the sender's mailbox", "smtp://example.com", postOffice{starttls: true, refuse: "MAIL", refusal: "550 5.1.1 no such sender"}, 502, ErrMailServer},
		{"unknown sender", "smtp://example.com", postOffice{starttls: true, refuse: "MAIL"}, 502, ErrMailServer},
		{"refused text", "smtp://example.com", postOffice{starttls: true, refuse: "."}, 502, ErrMail},
		// Nothing goes over the internet in the clear: neither the password nor the mail.
		{"no TLS", "smtp://me:pass@example.com", postOffice{auth: "me:pass"}, 502, ErrTLS},
		{"no TLS and no password", "smtp://example.com", postOffice{}, 502, ErrTLS},
		{"another's certificate", "smtp://me:pass@mail.zz", postOffice{starttls: true, auth: "me:pass"}, 502, ErrTLS},
		{"another's certificate at once", "smtps://me:pass@mail.zz", postOffice{implicit: true, auth: "me:pass"}, 502, ErrTLS},
		{"no answer", "smtp://example.com", postOffice{starttls: true, stall: "RCPT"}, 504, ErrTimeout},
		{"no answer to the text", "smtp://127.0.0.1", postOffice{stall: "DATA"}, 504, ErrTimeout},
		{"it goes away", "smtp://127.0.0.1", postOffice{hangUp: "RCPT"}, 502, ErrUpstream},
	} {
		t.Run(c.name, func(t *testing.T) {
			p := c.office.open(t, c.server)
			status, code, text := post(t, p, good)
			if status != c.status || code != c.code {
				t.Errorf("%d %s %s", status, code, text)
			}
			if strings.Contains(text, "bob@") || strings.Contains(text, "pass") && !strings.Contains(text, "certificate") {
				t.Errorf("it says too much: %s", text)
			}
			select {
			case s := <-c.office.mails:
				t.Errorf("it was sent: %+v", s)
			default:
			}
		})
	}
}

func TestMailWithoutServer(t *testing.T) {
	p := httptest.NewServer(New(Config{}))
	defer p.Close()
	if status, code, _ := post(t, p, good); status != 502 || code != ErrNoMail {
		t.Error(status, code)
	}
	// Something that takes no connections
	l, _ := net.Listen("tcp", "127.0.0.1:0")
	l.Close()
	m, _ := ParseMailServer("smtp://" + l.Addr().String())
	q := httptest.NewServer(New(Config{Mail: m}))
	defer q.Close()
	if status, code, _ := post(t, q, good); status != 502 || code != ErrConnect {
		t.Error(status, code)
	}
}

func TestNoOtherHeaders(t *testing.T) {
	o := postOffice{}
	p := o.open(t, "smtp://127.0.0.1")
	letter := func(from, to, subject string) string {
		b, _ := json.Marshal(map[string]string{"from": from, "to": to, "subject": subject, "text": "x"})
		return string(b)
	}
	for _, body := range []string{
		"", "{", "[]", `"x"`, `{"from":1}`, "{}",
		letter("", "a@b.zz", "x"), letter("a@b.zz", "", "x"), letter("a@b.zz", "c@d.zz", ""),
		letter("a@b.zz\r\nBcc: e@f.zz", "c@d.zz", "x"),
		letter("a@b.zz", "c@d.zz\r\nRCPT TO:<e@f.zz>", "x"),
		letter("a@b.zz", "c@d.zz>\nRCPT TO:<e@f.zz", "x"),
		letter("a@b.zz", "c@d.zz, e@f.zz", "x"), letter("a@b.zz", "c@d.zz,e@f.zz", "x"),
		letter("a@b.zz", "C <c@d.zz>", "x"), letter("a@b.zz", "@d.zz", "x"), letter("a@b.zz", "c@", "x"), letter("a@b.zz", "c", "x"),
		letter("a@b.zz", "c@d.zz", "x\r\nBcc: e@f.zz"), letter("a@b.zz", "c@d.zz", "x\nBcc: e@f.zz"), letter("a@b.zz", "c@d.zz", "x\u0085y"),
		letter("a@b.zz", "c@d.zz", strings.Repeat("x", maxLetter)),
	} {
		if status, code, text := post(t, p, body); status != 400 || code != "" {
			t.Errorf("%.80q: %d %s %s", body, status, code, text)
		}
	}
	select {
	case s := <-o.mails:
		t.Errorf("it was sent: %+v", s)
	default:
	}
	// It isn't sent as somebody else, and only by a POST.
	for _, method := range []string{"GET", "PUT", "DELETE"} {
		r, _ := http.NewRequest(method, p.URL+"/mail", strings.NewReader(good))
		resp, err := http.DefaultClient.Do(r)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode != 400 {
			t.Errorf("%s: %d", method, resp.StatusCode)
		}
	}
}

func TestMailLogSaysNothingOfAnybody(t *testing.T) {
	var b strings.Builder
	m, _ := ParseMailServer("smtp://me:secret@127.0.0.1")
	p := New(Config{Mail: m, Log: log.New(&b, "", 0), ConnectMail: func(context.Context, string, string) (net.Conn, error) {
		ours, theirs := net.Pipe()
		go (&postOffice{auth: "me:secret", refuse: "RCPT"}).serve(theirs)
		return ours, nil
	}})
	w := httptest.NewRecorder()
	p.ServeHTTP(w, httptest.NewRequest("POST", "http://egress/mail", strings.NewReader(good)))
	if w.Code != 502 || w.Header().Get("Egress-Error") != ErrMail {
		t.Fatal(w.Code, w.Body)
	}
	for _, s := range []string{"bob", "ABCDE", "secret", "example"} {
		if strings.Contains(b.String(), s) {
			t.Errorf("the log has %q: %s", s, &b)
		}
	}
	if !strings.Contains(b.String(), "550 to RCPT TO") {
		t.Errorf("the log says nothing: %s", &b)
	}
}

func TestParseMailServer(t *testing.T) {
	for text, want := range map[string]string{
		"smtp://mail.zz": "mail.zz 587 false", "smtps://mail.zz/": "mail.zz 465 true", "smtp://a:b@mail.zz:25": "mail.zz 25 false",
		"smtp://[::1]:1025": "::1 1025 false",
	} {
		m, err := ParseMailServer(text)
		if err != nil {
			t.Error(text, err)
			continue
		}
		implicit := map[bool]string{true: "true", false: "false"}[m.implicit]
		if got := m.host + " " + m.port + " " + implicit; got != want {
			t.Errorf("%s: %s", text, got)
		}
	}
	for _, text := range []string{
		"", "mail.zz:25", "http://mail.zz", "smtp://", "smtp://:25", "smtp://me:secret@", "smtp://mail.zz/x", "smtp://mail.zz?secret=1",
		"smtp://me:secret@mail zz", "smtp://me:sec%ret@mail.zz", "secret:x@mail.zz", "smtp://me:secret@mail.zz:x",
	} {
		_, err := ParseMailServer(text)
		if err == nil {
			t.Errorf("%q is taken", text)
		} else if strings.Contains(err.Error(), "secret") || strings.Contains(err.Error(), "sec%") {
			t.Errorf("it says what the password is: %v", err)
		}
	}
}
