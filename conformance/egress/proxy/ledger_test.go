package proxy

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestLedger(t *testing.T) {
	path := filepath.Join(t.TempDir(), "ledger")
	start := time.Now()
	for _, path := range []string{"", path} {
		l, err := openLedger(path, start)
		if err != nil {
			t.Fatal(err)
		}
		// An hour is an hour from each of them.
		for _, c := range []struct {
			after time.Duration
			nth   int
		}{{0, 1}, {time.Minute, 2}, {2 * time.Minute, 0}, {time.Hour - 1, 0}, {time.Hour, 2}, {time.Hour + 1, 0}, {time.Hour + time.Minute, 2}, {3 * time.Hour, 1}} {
			if nth, wait, err := l.take("x", "", start.Add(c.after), []bound{{2, time.Hour}}); nth != c.nth || err != nil || c.nth == 0 && (wait < 0 || wait > time.Hour) {
				t.Errorf("%q, after %v: %d, %v, %v", path, c.after, nth, wait, err)
			}
			// Another kind has its own.
			if nth, _, _ := l.take("y", "", start.Add(c.after), []bound{{100, time.Hour}}); nth == 0 {
				t.Errorf("%q, after %v: the other kind", path, c.after)
			}
		}
	}
}

// Whoever ends the proxy gains nothing by it.
func TestLedgerAfterARestart(t *testing.T) {
	path, now, out := filepath.Join(t.TempDir(), "ledger"), time.Now(), 0
	for range 10 {
		l, err := openLedger(path, now)
		if err != nil {
			t.Fatal(err)
		}
		for range 5 {
			if nth, _, err := l.take("x", "", now, []bound{{7, time.Hour}}); err != nil {
				t.Fatal(err)
			} else if nth > 0 {
				out++
			}
			now = now.Add(time.Second)
		}
	}
	if out != 7 {
		t.Errorf("%d went out", out)
	}
	if l, _ := openLedger(path, now.Add(time.Hour)); l.count("x", now.Add(time.Hour), time.Hour) != 0 {
		t.Error("they count for more than an hour")
	}
	// Those from a clock that was ahead count from now on, and not for a year.
	os.WriteFile(path, fmt.Appendf(nil, "x %d\n", now.Add(365*24*time.Hour).Unix()), 0o600)
	l, err := openLedger(path, now)
	if n := l.count("x", now, time.Hour); err != nil || n != 1 || l.count("x", now.Add(time.Hour), time.Hour) != 0 {
		t.Error(n, err)
	}
}

func TestLedgerThatCannotBeRead(t *testing.T) {
	now := time.Now()
	for _, text := range []string{"x", "x 1 2 3\n", "x never\n", "x 17", "\x00\x00\x00\n"} {
		path := filepath.Join(t.TempDir(), "ledger")
		os.WriteFile(path, []byte(text), 0o600)
		l, err := openLedger(path, now)
		if err == nil {
			t.Errorf("%q is taken", text)
		}
		for after, want := range map[time.Duration]bool{0: false, 59 * time.Minute: false} {
			if nth, wait, _ := l.take("x", "", now.Add(after), []bound{{5, time.Hour}}); (nth > 0) != want || wait <= 0 {
				t.Errorf("%q, after %v: %d, %v", text, after, nth, wait)
			}
		}
		if nth, _, err := l.take("x", "", now.Add(time.Hour), []bound{{5, time.Hour}}); nth != 1 || err != nil {
			t.Errorf("%q: it doesn't go on: %d %v", text, nth, err)
		}
		if _, err := openLedger(path, now.Add(time.Hour)); err != nil {
			t.Errorf("%q: %v", text, err)
		}
	}
	// Nor does it help to begin anew: that it couldn't be read is written down.
	path := filepath.Join(t.TempDir(), "ledger")
	os.WriteFile(path, []byte("nonsense"), 0o600)
	openLedger(path, now)
	for after, want := range map[time.Duration]int{time.Minute: 0, 23 * time.Hour: 0, 24 * time.Hour: 1} {
		l, err := openLedger(path, now.Add(after))
		if nth, _, _ := l.take("x", "", now.Add(after), []bound{{5, 24 * time.Hour}}); nth != want || err != nil {
			t.Errorf("after %v: %d %v", after, nth, err)
		}
		if want == 0 && l.count(ofLoss, now, time.Hour) != 0 {
			t.Error("it counts as one of its own")
		}
	}
	// If nothing can be written down, nothing goes.
	folder := filepath.Join(t.TempDir(), "gone")
	l, err := openLedger(filepath.Join(folder, "ledger"), now)
	if err == nil || !strings.Contains(err.Error(), "CAN'T BE WRITTEN") {
		t.Error(err)
	}
	if nth, _, err := l.take("x", "", now, []bound{{5, time.Hour}}); nth != 0 || err == nil {
		t.Errorf("%d %v", nth, err)
	}
	if says := l.says(); says != "can't be written" {
		t.Error(says)
	}
	os.Mkdir(folder, 0o700)
	if says := l.says(); says != "kept" {
		t.Error(says)
	}
	if nth, _, err := l.take("x", "", now, []bound{{5, time.Hour}}); nth != 1 || err != nil {
		t.Errorf("%d %v", nth, err)
	}
}

// The writes to a directory, over the proxy itself, which begins anew three times.
func TestWritesCeilingAfterARestart(t *testing.T) {
	var arrived atomic.Int32
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { arrived.Add(1); io.WriteString(w, "{}") })
	old := f.proxy.Config.Handler.(*Proxy).cfg
	config := Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, Writes: 4, Ledger: filepath.Join(t.TempDir(), "ledger"), Only: rules(t, "POST https://example.com/did:plc:*")}
	for range 3 {
		f.proxy = httptest.NewServer(New(config))
		for range 3 {
			f.do(t, "POST", "https://example.com/"+aDID, nil, "{}")
		}
		f.proxy.Close()
	}
	if n := arrived.Load(); n != 4 {
		t.Errorf("%d arrived", n)
	}
}

func TestMailLimits(t *testing.T) {
	office := postOffice{}
	first := office.open(t, "smtp://127.0.0.1:1025")
	config := first.Config.Handler.(*Proxy).cfg
	config.Mails, config.Ledger = Mails{Hour: 10, Day: 12}, filepath.Join(t.TempDir(), "ledger")
	var arrived atomic.Int32
	go func() {
		for range office.mails {
			arrived.Add(1)
		}
	}()
	defer close(office.mails)
	letter := func(to string) string { return `{"from":"noreply@pds.zz","to":"` + to + `","subject":"x","text":"x"}` }
	begin := func() *httptest.Server {
		p := httptest.NewServer(New(config))
		t.Cleanup(p.Close)
		return p
	}
	p := begin()
	// A fifth of 10 would be 2, and three is the least that one address gets.
	for i, want := range []int{204, 204, 204, 503, 503} {
		status, code, text := post(t, p, letter([]string{"bob@example.com", "BOB@example.com"}[i%2]))
		if status != want || (want == 503) != (code == ErrBusy) || want == 503 && !strings.Contains(text, "NO MORE THAN 10 MAILS IN AN HOUR AND 12 IN A DAY") {
			t.Errorf("number %d to one address: %d %s %s", i, status, code, text)
		}
		if strings.Contains(strings.ToLower(text), "bob") {
			t.Errorf("it says whom: %s", text)
		}
	}
	// Where nobody is reached nothing counts.
	connect := config.ConnectMail
	config.ConnectMail = func(context.Context, string, string) (net.Conn, error) { return nil, errors.New("nobody there") }
	p = begin()
	for i := range 20 {
		if status, code, _ := post(t, p, letter(fmt.Sprintf("away%d@example.com", i))); status != 502 || code != ErrConnect {
			t.Fatal(status, code)
		}
	}
	// Unless our server didn't wait for it.
	config.ConnectMail = func(ctx context.Context, _, _ string) (net.Conn, error) { <-ctx.Done(); return nil, ctx.Err() }
	config.Ledger += "2"
	hasty := New(config)
	for i, want := range []string{ErrTimeout, ErrTimeout, ErrTimeout, ErrBusy} {
		r := httptest.NewRequest("POST", "http://egress/mail", strings.NewReader(letter("hasty@example.com")))
		r.Header.Set("Egress-Timeout-Ms", "5")
		w := httptest.NewRecorder()
		if hasty.ServeHTTP(w, r); w.Header().Get("Egress-Error") != want {
			t.Errorf("number %d that didn't wait: %d %s", i, w.Code, w.Body)
		}
	}
	config.ConnectMail, config.Ledger = connect, strings.TrimSuffix(config.Ledger, "2")
	p = begin()
	// What the mail server refuses does: each has cost a sign-in there.
	for i, refuse := range []string{"MAIL", "RCPT", ".", "RCPT"} {
		office.refuse = refuse
		want := map[bool]string{true: ErrMail, false: ErrBusy}[i < 3]
		if refuse == "MAIL" {
			want = ErrMailServer
		}
		if _, code, text := post(t, p, letter("nobody@example.com")); code != want {
			t.Errorf("%s: %s %s", refuse, code, text)
		}
	}
	office.refuse = ""
	out := 3
	for i := range 20 {
		if i%4 == 0 {
			p = begin()
		}
		if status, _, _ := post(t, p, letter(fmt.Sprintf("number%d@example.com", i))); status == 204 {
			out++
		}
	}
	time.Sleep(50 * time.Millisecond)
	if out != 10-3 || arrived.Load() != 10-3 {
		t.Errorf("%d went out, and %d arrived", out, arrived.Load())
	}
	text, _ := os.ReadFile(config.Ledger)
	if strings.Contains(string(text), "@") {
		t.Errorf("the ledger has addresses: %s", text)
	}
	// An hour later there are two more, for the day.
	proxy, now := New(config), time.Now().Add(time.Hour)
	for i, want := range []bool{true, true, false} {
		if err := proxy.oneMail(now, fmt.Sprint(i)); (err == nil) != want {
			t.Errorf("number %d an hour later: %v", i, err)
		}
	}
	if err := proxy.oneMail(now.Add(23*time.Hour+time.Minute), "x"); err != nil {
		t.Errorf("a day later: %v", err)
	}
}

func TestWeights(t *testing.T) {
	s := weights{most: 10}
	ctx, cancel := context.WithCancel(t.Context())
	for _, size := range []int64{0, 6, 4} {
		if err := s.take(ctx, size); err != nil {
			t.Fatal(err)
		}
	}
	got := make(chan int64, 10)
	wait := func(ctx context.Context, size int64) {
		before := func() int { s.mu.Lock(); defer s.mu.Unlock(); return len(s.waiting) }
		n := before()
		go func() {
			if err := s.take(ctx, size); err != nil {
				size = -size
			}
			got <- size
		}()
		for until := time.Now().Add(5 * time.Second); before() == n; time.Sleep(time.Millisecond) {
			if time.Now().After(until) {
				t.Fatalf("%d more than there is room for doesn't wait", size)
			}
		}
	}
	// A large one, and a small one behind it that mustn't get in front of it for ever.
	wait(ctx, 9)
	wait(t.Context(), 1)
	wait(t.Context(), 2)
	s.give(4)
	select {
	case size := <-got:
		t.Fatalf("%d came in front of the large one", size)
	case <-time.After(20 * time.Millisecond):
	}
	// The large one gives up, and those behind it get in.
	cancel()
	sum := <-got + <-got + <-got
	if sum != -9+1+2 || s.used != 6+1+2 || len(s.waiting) != 0 {
		t.Errorf("%d, %d used, %d wait", sum, s.used, len(s.waiting))
	}
	// And whoever is done makes room for the next.
	wait(t.Context(), 7)
	s.give(6)
	select {
	case size := <-got:
		if size != 7 || s.used != 1+2+7 {
			t.Errorf("%d, %d used", size, s.used)
		}
	case <-time.After(5 * time.Second):
		t.Error("there is room, and nobody gets it")
	}
}

// Sixty large objects at once, all but the last byte of each: only as many are held as fit, and nobody else is asked to wait for longer than they said.
func TestStorageHoldsOnlySoMuch(t *testing.T) {
	bucket := atHome(t)
	f := setup(t, nil)
	config := f.proxy.Config.Handler.(*Proxy).cfg
	config.Storage, _ = ParseStorage(bucket.URL + "/b")
	p := New(config)
	p.held.most = 1 << 20
	f.proxy.Config.Handler = p
	where := f.proxy.Listener.Addr().String()
	most := int64(0)
	var lines []net.Conn
	for range 30 {
		c, err := net.Dial("tcp", where)
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		fmt.Fprintf(c, "PUT %s/x HTTP/1.1\r\nHost: x\r\nEgress-Storage: 1\r\nEgress-Timeout-Ms: 600\r\nContent-Length: 300000\r\n\r\n", config.Storage)
		go c.Write(make([]byte, 299_999))
		lines = append(lines, c)
	}
	for range 20 {
		p.held.mu.Lock()
		most = max(most, p.held.used)
		p.held.mu.Unlock()
		time.Sleep(10 * time.Millisecond)
	}
	if most != 900_000 {
		t.Errorf("%d bytes were held", most)
	}
	for _, c := range lines {
		c.SetDeadline(time.Now().Add(5 * time.Second))
		if text, _ := io.ReadAll(c); !strings.Contains(string(text), "Egress-Error: ") {
			t.Errorf("one hears %q", text)
		}
	}
	// And then it has room again.
	if resp, _, _ := f.do(t, "PUT", config.Storage.String()+"/y", map[string]string{StorageHeader: "true"}, strings.Repeat("y", 1<<20)); resp.StatusCode != 200 {
		t.Errorf("afterwards: %v", resp)
	}
	if p.held.used != 0 || len(p.held.waiting) != 0 {
		t.Errorf("%d are still held, and %d wait", p.held.used, len(p.held.waiting))
	}
}

func TestFew(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	few := Few(l, 3)
	s := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { http.Error(w, "no", 503) })}
	go s.Serve(few)
	defer s.Close()
	var idle []net.Conn
	for range 3 {
		c, _ := net.Dial("tcp", l.Addr().String())
		defer c.Close()
		idle = append(idle, c)
	}
	time.Sleep(50 * time.Millisecond)
	ask := func() string {
		c, err := net.Dial("tcp", l.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		// More than it reads before it answers
		go fmt.Fprintf(c, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5000000\r\n\r\n%s", strings.Repeat("x", 5_000_000))
		c.SetReadDeadline(time.Now().Add(300 * time.Millisecond))
		text, _ := io.ReadAll(c)
		return string(text)
	}
	if text := ask(); text != "" {
		t.Errorf("a fourth one hears %q", text)
	}
	for _, c := range idle {
		c.Close()
	}
	time.Sleep(50 * time.Millisecond)
	if text := ask(); !strings.HasPrefix(text, "HTTP/1.1 503") {
		t.Errorf("then one hears %q", text)
	}
}
