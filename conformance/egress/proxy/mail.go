package proxy

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"mime"
	"mime/quotedprintable"
	"net"
	"net/http"
	"net/netip"
	"net/smtp"
	"net/textproto"
	"net/url"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"
)

// MailServer is where mail goes. The caller can't choose it, and doesn't know
// the password.
type MailServer struct {
	host, port string
	// TLS from the first byte. Without it, STARTTLS.
	implicit bool
	user     *url.Userinfo
}

// ParseMailServer reads smtp://user:password@host:port, for port 587 with
// STARTTLS, or smtps://.., for port 465 with TLS from the start. These are the
// URLs that the reference PDS has in PDS_EMAIL_SMTP_URL. No error contains the
// password.
func ParseMailServer(text string) (*MailServer, error) {
	u, err := url.Parse(text)
	if err != nil {
		return nil, errors.New("the mail server's URL can't be read")
	}
	m := &MailServer{host: u.Hostname(), port: u.Port(), user: u.User}
	switch u.Scheme {
	case "smtp":
		if m.port == "" {
			m.port = "587"
		}
	case "smtps":
		m.implicit = true
		if m.port == "" {
			m.port = "465"
		}
	default:
		return nil, errors.New("the mail server's URL has to start with smtp:// or smtps://")
	}
	if m.host == "" || strings.Trim(u.Path, "/") != "" || u.RawQuery != "" {
		return nil, errors.New("the mail server's URL has to be smtp://user:password@host:port")
	}
	return m, nil
}

// isHere says whether the way to it stays on this machine.
func (m *MailServer) isHere() bool {
	ip, err := netip.ParseAddr(m.host)
	return m.host == "localhost" || err == nil && ip.IsLoopback()
}

// A mail as the caller describes it.
type letter struct {
	From, To, Subject, Text string
}

const maxLetter = 64 << 10

// isLine: it can stand in a header. A line end would start another one.
func isLine(s string) bool {
	return utf8.ValidString(s) && strings.IndexFunc(s, unicode.IsControl) < 0
}

func isAddress(s string) bool {
	at := strings.LastIndexByte(s, '@')
	return isLine(s) && at > 0 && at < len(s)-1 && !strings.ContainsAny(s, " <>,;:\"\\()")
}

func (l *letter) check() error {
	switch {
	case !isAddress(l.From):
		return errors.New("from isn't an address")
	case !isAddress(l.To):
		return errors.New("to isn't an address")
	case l.Subject == "" || !isLine(l.Subject):
		return errors.New("subject isn't a line of text")
	}
	return nil
}

func (l *letter) bytes(now time.Time) []byte {
	var b bytes.Buffer
	for _, h := range [][2]string{
		{"From", l.From},
		{"To", l.To},
		{"Subject", mime.QEncoding.Encode("utf-8", l.Subject)},
		{"Date", now.Format(time.RFC1123Z)},
		{"Message-ID", "<" + rand.Text() + l.From[strings.LastIndexByte(l.From, '@'):] + ">"},
		{"MIME-Version", "1.0"},
		{"Content-Type", "text/plain; charset=utf-8"},
		{"Content-Transfer-Encoding", "quoted-printable"},
		{"Auto-Submitted", "auto-generated"},
	} {
		b.WriteString(h[0] + ": " + h[1] + "\r\n")
	}
	b.WriteString("\r\n")
	w := quotedprintable.NewWriter(&b)
	io.WriteString(w, l.Text)
	w.Close()
	b.WriteString("\r\n")
	return b.Bytes()
}

// mail answers POST /mail: 204 once the mail server has taken it.
func (p *Proxy) mail(w http.ResponseWriter, r *http.Request) {
	o, err := parseOptions(r.Header)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxLetter))
	if err != nil {
		http.Error(w, "the mail is too long, or its end is missing", http.StatusBadRequest)
		return
	}
	var l letter
	if err := json.Unmarshal(body, &l); err != nil {
		http.Error(w, "the body has to be a JSON object with from, to, subject and text", http.StatusBadRequest)
		return
	}
	if err := l.check(); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	if p.cfg.Mail == nil {
		p.fail(w, r, fail(ErrNoMail, "no mail server is configured"))
		return
	}
	now, whom := time.Now(), whoGets(l.To)
	if err := p.oneMail(now, whom); err != nil {
		p.fail(w, r, err)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), o.timeout)
	defer cancel()
	if err := p.send(ctx, &l); err != nil {
		// One that the mail server refuses counts too. Its keeper shuts out whoever signs in again and again with mails that it doesn't want, and by its answers one could find out which addresses there are.
		// And so does one that was given up before anybody could answer: that way whoever has taken over our server could knock there without end.
		if f := (*Failure)(nil); errors.As(err, &f) && f.Code == ErrConnect && ctx.Err() == nil {
			p.ledger.giveBack(ofMails, whom, now)
		}
		if ctx.Err() != nil {
			err = fail(ErrTimeout, "the mail server took longer than %v", o.timeout)
		}
		p.fail(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// Mails are how many the mail server is asked to take in an hour and in a day, from all accounts together, and whether it takes them or not. They go in the name and from the postbox of whoever runs the
// server, whom their mail server would shut out for a flood.
// One address gets a fifth of both, as a stranger can cause mails to somebody whose address they know (for a new password), and mustn't use up what is there for all.
type Mails struct{ Hour, Day int }

func (m Mails) bounds() (all, each []bound) {
	for _, one := range []bound{{m.Hour, time.Hour}, {m.Day, longest}} {
		if one.most > 0 {
			all, each = append(all, one), append(each, bound{max((one.most+4)/5, 3), one.within})
		}
	}
	return all, each
}

// whoGets is one address in the ledger, which has no need to know it.
func whoGets(address string) string {
	sum := sha256.Sum256([]byte(strings.ToLower(address)))
	return hex.EncodeToString(sum[:8])
}

// oneMail counts it before it goes. If there are too many our server hears that this proxy is busy, and tells whoever has asked that no mail was sent.
func (p *Proxy) oneMail(now time.Time, whom string) error {
	all, each := p.cfg.Mails.bounds()
	if len(all) == 0 {
		return nil
	}
	nth, wait, err := p.ledger.takeFor(ofMails, whom, now, all, each)
	if err != nil {
		return fail(ErrBusy, "no mail goes out: %w", err)
	}
	if nth == 0 {
		return fail(ErrBusy, "NO MORE THAN %d MAILS IN AN HOUR AND %d IN A DAY GO OUT, and a fifth of that to one address. The next may in %s", p.cfg.Mails.Hour, p.cfg.Mails.Day, wait)
	}
	return nil
}

// refused leaves out what the server said: that can hold the address. The code
// is for when it answered: whoever tries a mail again and again has to know
// whether it is about that mail.
func refused(code, step string, err error) error {
	var reply *textproto.Error
	if errors.As(err, &reply) {
		return fail(code, "the mail server answered %d to %s", reply.Code, step)
	}
	return fail(ErrUpstream, "the mail server went away at %s", step)
}

// hasNoMailbox: the answer to RCPT TO means that nobody will ever read a mail
// to that address. Many servers have a 550 for a quota or a block too, so only
// the status of RFC 3463 tells. Those of 5.1 about the sender aren't here.
func hasNoMailbox(err error) bool {
	var reply *textproto.Error
	if !errors.As(err, &reply) || reply.Code < 500 {
		return false
	}
	status, _, _ := strings.Cut(reply.Msg, " ")
	switch status {
	case "5.1.1", "5.1.2", "5.1.3", "5.1.6", "5.1.10":
		return true
	}
	return false
}

// send gives the mail to the mail server. ErrConnect is the only error by which that has heard nothing of us.
func (p *Proxy) send(ctx context.Context, l *letter) error {
	m := p.cfg.Mail
	conn, err := p.cfg.ConnectMail(ctx, "tcp", net.JoinHostPort(m.host, m.port))
	if err != nil {
		return fail(ErrConnect, "%w", err)
	}
	defer conn.Close()
	// Whoever waits for the answer may go away, and the time may run out.
	stop := context.AfterFunc(ctx, func() { conn.Close() })
	defer stop()

	secure := &tls.Config{MinVersion: tls.VersionTLS12, RootCAs: p.cfg.Roots, ServerName: m.host}
	if m.implicit {
		c := tls.Client(conn, secure)
		if err := c.HandshakeContext(ctx); err != nil {
			return fail(ErrTLS, "%w", err)
		}
		conn = c
	}
	c, err := smtp.NewClient(conn, m.host)
	if err != nil {
		return refused(ErrMailServer, "the connection", err)
	}
	if err := c.Hello(ownName(conn, m)); err != nil {
		return refused(ErrMailServer, "EHLO", err)
	}
	if !m.implicit {
		if ok, _ := c.Extension("STARTTLS"); ok {
			if err := c.StartTLS(secure); err != nil {
				return fail(ErrTLS, "%w", err)
			}
		} else if !m.isHere() {
			// Somebody in between could have taken it out of the answer.
			return fail(ErrTLS, "the mail server has no STARTTLS")
		}
	}
	if m.user != nil {
		password, _ := m.user.Password()
		if err := c.Auth(smtp.PlainAuth("", m.user.Username(), password, m.host)); err != nil {
			return refused(ErrMailServer, "AUTH", err)
		}
	}
	if err := c.Mail(l.From); err != nil {
		return refused(ErrMailServer, "MAIL FROM", err)
	}
	if err := c.Rcpt(l.To); err != nil {
		if hasNoMailbox(err) {
			return fail(ErrNoMailbox, "the mail server says that there is no such mailbox")
		}
		return refused(ErrMail, "RCPT TO", err)
	}
	w, err := c.Data()
	if err != nil {
		return refused(ErrMail, "DATA", err)
	}
	if _, err := w.Write(l.bytes(time.Now())); err != nil {
		return refused(ErrMail, "the text", err)
	}
	if err := w.Close(); err != nil {
		return refused(ErrMail, "the text", err)
	}
	// It has the mail now, so nothing that happens to QUIT matters.
	c.Quit()
	return nil
}

// ownName is what we call ourselves in EHLO. Many servers refuse "localhost"
// from elsewhere, and RFC 5321, section 4.1.3, has the address in brackets for
// who has no name.
func ownName(conn net.Conn, m *MailServer) string {
	ap, err := netip.ParseAddrPort(conn.LocalAddr().String())
	if err != nil || m.isHere() {
		return "localhost"
	}
	ip := ap.Addr().Unmap().WithZone("")
	if ip.Is4() {
		return "[" + ip.String() + "]"
	}
	return "[IPv6:" + ip.String() + "]"
}
