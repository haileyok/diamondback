package main

import (
	"encoding/base64"
	"errors"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	"diamondback/conformance/egress/proxy"
)

func read(t *testing.T, path string) string {
	t.Helper()
	text, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(text)
}

var token = base64.StdEncoding.EncodeToString([]byte(`{"a":"0123456789abcdef0123456789abcdef","t":"b0a1a1f2-0000-4000-8000-000000000000","s":"c2VjcmV0IHNlY3JldCBzZWNyZXQgc2VjcmV0IQ=="}`))

// example is .env.example with the two values that everybody has to write in, and what else a test wants.
func example(t *testing.T, more ...string) env {
	t.Helper()
	e := env{}
	for line := range strings.Lines(read(t, "../.env.example")) {
		if name, value, ok := strings.Cut(strings.TrimSpace(line), "="); ok && !strings.HasPrefix(name, "#") && value != "" {
			e[name] = value
		}
	}
	e[prefix+"HOSTNAME"], e["TUNNEL_TOKEN"] = "pds.example.org", token
	for i := 0; i < len(more); i += 2 {
		if e[more[i]] = more[i+1]; more[i+1] == "" {
			delete(e, more[i])
		}
	}
	return e
}

func said(e env) string {
	var all []string
	for _, one := range e.problems() {
		all = append(all, one.name+" "+one.what)
	}
	return strings.Join(all, "\n")
}

func TestProblems(t *testing.T) {
	if text := said(example(t)); text != "" {
		t.Errorf("the example itself: %s", text)
	}
	if text := said(example(t, "DIAMONDBACK_HOSTNAME", "pds.example.com")); !strings.Contains(text, "is still the example's") {
		t.Errorf("%q", text)
	}
	for _, c := range []struct {
		name, value string
		says        []string // nothing: it is right
	}{
		{"DIAMONDBACK_HOSTNAME", "", []string{"is missing", "pds.example.com"}},
		{"DIAMONDBACK_HOSTNAME", "https://pds.example.org", []string{"without https://", "DIAMONDBACK_HOSTNAME=pds.example.org"}},
		{"DIAMONDBACK_HOSTNAME", "http://PDS.example.org:443/xrpc", []string{"DIAMONDBACK_HOSTNAME=pds.example.org"}},
		{"DIAMONDBACK_HOSTNAME", "localhost", []string{"a name such as"}},
		{"DIAMONDBACK_HOSTNAME", "192.168.1.2", []string{"a name such as"}},
		{"TUNNEL_TOKEN", "", []string{"is missing", "Overview"}},
		{"TUNNEL_TOKEN", token[:len(token)-20], []string{"a part of it is missing"}},
		{"TUNNEL_TOKEN", "sudo cloudflared service install " + token, []string{"has the whole command in it"}},
		{"TUNNEL_TOKEN", "a tunnel", []string{"has spaces"}},
		{"TUNNEL_TOKEN", strings.TrimRight(token, "="), nil},
		{"DIAMONDBACK_PLC_WRITE", "true", []string{"Is it DIAMONDBACK_PLC_WRITES?"}},
		{"PLC_WRITES", "true", []string{"Is it DIAMONDBACK_PLC_WRITES?"}},
		{"BACKUP_BUCKET", "https://a.example/b", []string{"Is it DIAMONDBACK_BACKUP_BUCKET?"}},
		{"SOMETHING", "x", []string{"is no setting. Take it out"}},
		{"COMPOSE_PROJECT_NAME", "other", nil},
		{"DIAMONDBACK_ROTATION_KEY", "00", []string{"doesn't belong into .env", "KEYS_FOLDER"}},
		{"DIAMONDBACK_LISTEN", "0.0.0.0:80", []string{"always 2583"}},
		{"SMTP_HOST", "smtp.example.org", []string{"DIAMONDBACK_MAIL_FROM is missing"}},
		{"DIAMONDBACK_MAIL_FROM", "pds@example.org", []string{"SMTP_HOST is missing"}},
		{"HOME_ADDRESSES", "192.168.1.20", []string{"with a port"}},
		{"HOME_ADDRESSES", "192.168.1.20:9000, 10.0.0.2:465", nil},
		{"HOME_ADDRESSES", "[fd00::1]:9000", []string{"with a port"}},
		{"PLC_WRITES_AN_HOUR", "many", []string{"has to be a number"}},
		{"DIAMONDBACK_CRAWLERS", "bsky.network", []string{"DIAMONDBACK_CRAWLERS names no server"}},
		{"DIAMONDBACK_CRAWLERS", "https://BSKY.network/, https://relay.example.org", nil},
		{"DIAMONDBACK_BACKUP_BUCKET", "http://192.168.1.20:9000/b", []string{"DIAMONDBACK_BACKUP_ACCESS_KEY is missing", "DIAMONDBACK_BACKUP_SECRET_KEY is missing"}},
		{"DIAMONDBACK_BACKUP_BUCKET", "http://nas:9000/b", []string{"only by its address"}},
		{"DIAMONDBACK_YUBICO_ID", "87", []string{"belong together"}},
		{"DIAMONDBACK_YUBICO_KEY", "AAECAwQFBgcICQoLDA0ODxAREhM=", []string{"belong together"}},
		{"DIAMONDBACK_YUBICO_KEY_FILE", "/x", []string{"that is DIAMONDBACK_YUBICO_KEY here"}},
		{"ANY_FILE_SYSTEM", "yes", []string{"true or false"}},
	} {
		text := said(example(t, c.name, c.value))
		if len(c.says) == 0 && text != "" {
			t.Errorf("%s=%s: %s", c.name, c.value, text)
		}
		for _, one := range c.says {
			if !strings.Contains(text, one) {
				t.Errorf("%s=%s: %q isn't in %q", c.name, c.value, one, text)
			}
		}
		if len(c.value) > 30 && strings.Contains(text, token[:30]) {
			t.Errorf("%s: the token is shown", c.name)
		}
	}
	mail := []string{"DIAMONDBACK_MAIL_FROM", "pds@example.org", "SMTP_HOST"}
	for host, want := range map[string]string{"smtp.example.org": "", "smtps://smtp.example.org": "the mail server's name alone", "smtp.example.org:465": "the mail server's name alone"} {
		if text := said(example(t, append(mail, host)...)); (want == "") != (text == "") || !strings.Contains(text, want) {
			t.Errorf("%s: %q", host, text)
		}
	}
	if text := said(example(t, append(mail, "smtp.example.org", "SMTP_USER", "me")...)); !strings.Contains(text, "belong together") {
		t.Error(text)
	}
}

// Whatever somebody has for a password, the proxy gets it as it is.
func TestMailURL(t *testing.T) {
	for _, c := range []struct{ port, want string }{{"", "smtps://"}, {"465", "smtps://"}, {"587", "smtp://"}, {"2525", "smtp://"}} {
		e := env{"SMTP_HOST": "smtp.example.org", "SMTP_PORT": c.port, "SMTP_USER": "me@example.org", "SMTP_PASSWORD": `a/b:c@d%e#f?g h$"'`}
		text, err := e.mailURL()
		if err != nil || !strings.HasPrefix(text, c.want) {
			t.Errorf("%s: %q %v", c.port, text, err)
		}
		if _, err := proxy.ParseMailServer(text); err != nil {
			t.Error(err)
		}
	}
}

func TestWhatThePartsAreTold(t *testing.T) {
	e := example(t)
	arguments := strings.Join(e.egressArguments(), "\n")
	for _, one := range []string{"-plc-writes\n-writes\n20", "GET,HEAD https://plc.directory/", "POST https://plc.directory/did:plc:*", "GET,POST https://api.bsky.app/xrpc/", "GET,POST https://mod.bsky.app/xrpc/", "POST https://bsky.network/xrpc/com.atproto.sync.requestCrawl",
		"GET https://*/", "GET,POST https://*/xrpc/", "TXT _atproto.*", "TXT _lexicon.*", "127.0.0.1:2584"} {
		if !strings.Contains(arguments, one) {
			t.Errorf("the proxy isn't told %q: %s", one, arguments)
		}
	}
	// Whoever turns something off has the proxy keep to it, whatever the server does.
	arguments = strings.Join(example(t, "DIAMONDBACK_PLC_WRITES", "false", "DIAMONDBACK_ANY_SERVICE", "false", "DIAMONDBACK_APPVIEW", "", "DIAMONDBACK_CRAWLERS", "", "DIAMONDBACK_REPORTS", "", "DIAMONDBACK_REPORTS_URL", "").egressArguments(), "\n")
	if strings.Contains(arguments, "POST") || strings.Contains(arguments, "plc-writes") {
		t.Errorf("something is let out that nobody wants: %s", arguments)
	}
	if arguments = strings.Join(example(t, "DIAMONDBACK_PLC_URL", "https://plc.invalid", "DIAMONDBACK_PLC_WRITES", "").egressArguments(), "\n"); strings.Contains(arguments, "plc.") {
		t.Errorf("%s", arguments)
	}

	its := strings.Join(e.serverEnvironment(false), "\n")
	for _, one := range []string{"DIAMONDBACK_LISTEN=127.0.0.1:2583", "DIAMONDBACK_CLIENT_HEADER=CF-Connecting-IP", "DIAMONDBACK_INVITE_REQUIRED=true", "DIAMONDBACK_PULL=true", "DIAMONDBACK_BLOB_LIMIT=314572800", "DIAMONDBACK_PLC_OPERATIONS_AN_HOUR=20"} {
		if !strings.Contains(its, one) {
			t.Errorf("the server isn't told %s", one)
		}
	}
	for _, one := range []string{"TUNNEL_TOKEN", token, "BACKUP", "SMTP", "KEYS_BEFORE"} {
		if strings.Contains(its, one) {
			t.Errorf("the server is told %s", one)
		}
	}
	its = strings.Join(example(t, "BACKUP_FOLDER", "/mnt/b").serverEnvironment(true), "\n")
	if !strings.Contains(its, "DIAMONDBACK_BACKUP_FOLDER=/backup\nDIAMONDBACK_BACKUP_KEY_FILE=/keys/backup-key") || strings.Contains(its, "BACKUP_REGION") || !strings.Contains(its, "ROTATION_KEYS_BEFORE_FILE=/keys/rotation-keys-before") {
		t.Error(its)
	}
}

// The server has the last word on which settings there are, and this program, compose.yaml and .env.example have to know the same ones.
func TestNames(t *testing.T) {
	var real []string
	source, _, _ := strings.Cut(read(t, "../../crates/diamondback/src/settings.rt"), "#[cfg(test)]")
	for _, one := range regexp.MustCompile(`(?:rest|self)\.(\w+)\("([A-Z_]+)"`).FindAllStringSubmatch(source, -1) {
		real = append(real, one[2])
		switch one[1] {
		case "service":
			real = append(real, one[2]+"_URL")
		case "secret", "keys_before":
			real = append(real, one[2]+"_FILE")
		}
	}
	// By helpers of their own, or by a name that isn't there word for word.
	real = append(real, "RECOVERY_KEY")
	slices.Sort(real)
	real = slices.Compact(real)
	if len(real) < 50 {
		t.Fatalf("only %d settings were found: %v", len(real), real)
	}
	for _, one := range real {
		if _, isNot := notHere[one]; slices.Contains(theServers, one) == isNot {
			t.Errorf("%s has to be in one of the two lists of settings.go", one)
		}
	}
	for _, one := range theServers {
		if !slices.Contains(real, one) {
			t.Errorf("the server knows no %s", one)
		}
	}
	compose := read(t, "../compose.yaml")
	_, block, _ := strings.Cut(compose, "environment: &settings\n")
	block, _, _ = strings.Cut(block, "    volumes:")
	var given []string
	for _, one := range regexp.MustCompile(`(?m)^      DIAMONDBACK_([A-Z_]+):$`).FindAllStringSubmatch(block, -1) {
		given = append(given, one[1])
	}
	for _, one := range theServers {
		if !slices.Contains(given, one) {
			t.Errorf("compose.yaml doesn't hand on DIAMONDBACK_%s to the server", one)
		}
	}
	// And whatever this program reads in a container, that container has to be told.
	for _, name := range ours {
		if !strings.Contains(compose, name) && name != "TUNNEL_PROTOCOL" {
			t.Errorf("compose.yaml makes nothing of %s", name)
		}
	}
	for _, rule := range example(t, "DIAMONDBACK_MODERATION", "did:web:a.example.org", "DIAMONDBACK_YUBICO_ID", "87").rules() {
		_, others, _ := strings.Cut(compose, "environment: &others\n")
		others, _, _ = strings.Cut(others, "    healthcheck:")
		if rule.from != prefix+"HOSTNAME" && rule.from != prefix+"OAUTH" && !strings.Contains(others, rule.from+":") {
			t.Errorf("the egress proxy isn't told %s", rule.from)
		}
	}
}

// Whoever takes the last key away hears before what is left: the password, and the address that a new one goes to.
func TestWithoutAKey(t *testing.T) {
	one, two := struct{ ID, Name, Added string }{ID: "cccccccccccb"}, struct{ ID, Name, Added string }{ID: "cccccccccccd"}
	its := func(email string, keys ...struct{ ID, Name, Added string }) theirYubiKeys {
		return theirYubiKeys{Email: email, Keys: keys}
	}
	const alone, mails = "password alone is enough", "whoever reads the mails to a@b.example"
	for _, c := range []struct {
		its         theirYubiKeys
		key         string
		says, tells bool
	}{
		{its("a@b.example", one), "", true, true}, {its("a@b.example", one), one.ID, true, true}, {its("a@b.example", one), two.ID, false, false},
		{its("a@b.example", one, two), "", true, true}, {its("a@b.example", one, two), one.ID, false, false}, {its("", one), "", true, false},
		{its("a@b.example"), "", false, false}, {theirYubiKeys{Email: "a@b.example", Unreadable: true}, "", true, true},
	} {
		if text := c.its.without(c.key); strings.Contains(text, alone) != c.says || strings.Contains(text, mails) != c.tells {
			t.Errorf("%+v %q: %q", c.its, c.key, text)
		}
	}
}

func TestYubiKeys(t *testing.T) {
	const rule = "GET https://api.yubico.com/wsapi/2.0/verify?"
	with := example(t, "DIAMONDBACK_YUBICO_ID", "87", "DIAMONDBACK_YUBICO_KEY", "AAECAwQFBgcICQoLDA0ODxAREhM=")
	if text := said(with); text != "" {
		t.Error(text)
	}
	told := strings.Join(with.egressArguments(), "\n")
	if !strings.Contains(told, rule) || strings.Contains(told, "AAEC") || !strings.Contains(strings.Join(with.talks(), "\n"), "api.yubico.com") {
		t.Error(told)
	}
	if its := strings.Join(with.serverEnvironment(false), "\n"); !strings.Contains(its, "DIAMONDBACK_YUBICO_ID=87\nDIAMONDBACK_YUBICO_KEY=AAEC") {
		t.Error(its)
	}
	without := example(t)
	if strings.Contains(strings.Join(without.egressArguments(), "\n")+strings.Join(without.talks(), "\n"), "yubico") {
		t.Error("something goes to Yubico though nobody has said so")
	}
	// Somebody takes them out again, and starts it more than once.
	path := t.TempDir() + "/last-start"
	if text := (last{}).next(without).yubicoIsGone(without); text != "" {
		t.Error(text)
	}
	(last{}).next(with).write(path)
	for range 2 {
		was, err := readLast(path)
		if err != nil || !strings.Contains(was.yubicoIsGone(without), "CAN'T SIGN IN") || was.yubicoIsGone(with) != "" {
			t.Errorf("%+v %v", was, err)
		}
		was.next(without).write(path)
	}
	for _, c := range []struct {
		isSet, more bool
		count, bad  int
	}{{true, false, 1, 0}, {true, true, 500, 0}, {false, false, 0, 0}, {false, false, 1, 1}, {false, true, 500, 1}} {
		r := &report{}
		if r.yubikeys(c.isSet, c.count, c.more); r.bad != c.bad {
			t.Errorf("%+v: %d", c, r.bad)
		}
	}
}

func TestKeys(t *testing.T) {
	owner = os.Getuid()
	base := t.TempDir()
	keys, data := filepath.Join(base, "keys"), filepath.Join(base, "data")
	begin := func(hasData bool, there ...string) {
		os.RemoveAll(keys)
		os.RemoveAll(data)
		os.Mkdir(keys, 0o700)
		os.Mkdir(data, 0o700)
		if hasData {
			os.Mkdir(data+"/store", 0o700)
		}
		for _, one := range there {
			os.WriteFile(filepath.Join(keys, one), []byte("mine\n"), 0o644)
		}
	}
	has := func(name string) string { text, _ := os.ReadFile(filepath.Join(keys, name)); return string(text) }
	begin(false)
	made, err := makeKeys(keys, data, false)
	if err != nil || len(made) != 4 {
		t.Fatal(made, err)
	}
	before := map[string]string{}
	for _, one := range allKeys {
		before[one] = has(one)
		info, _ := os.Stat(filepath.Join(keys, one))
		if !regexp.MustCompile(`^[0-7][0-9a-f]{63}\n$`).MatchString(before[one]) || info.Mode().Perm() != 0o400 {
			t.Errorf("%s is %q, %v", one, before[one], info.Mode())
		}
	}
	os.Mkdir(data+"/store", 0o700)
	for range 3 {
		if made, err := makeKeys(keys, data, true); err != nil || len(made) != 0 {
			t.Error(made, err)
		}
	}
	for one, was := range before {
		if has(one) != was {
			t.Errorf("%s is another one now", one)
		}
	}
	for _, c := range []struct {
		hasData, hasBackup bool
		there              []string
		made               int
		says               string
	}{
		// Somebody has brought the rotation key of another server, or a first start was cut off.
		{false, false, []string{"rotation-key"}, 3, ""},
		{false, false, []string{"session-secret"}, 0, "has no rotation-key, though it has session-secret"},
		{true, false, []string{"session-secret", "admin-password", "backup-key"}, 0, "has no rotation-key, though there are data"},
		{true, false, nil, 0, "has no rotation-key"},
		{true, false, []string{"rotation-key", "admin-password", "backup-key"}, 0, "has no session-secret"},
		{true, false, []string{"rotation-key", "session-secret", "backup-key"}, 1, ""},
		{true, true, []string{"rotation-key", "session-secret", "admin-password"}, 0, "Without it nobody can read the backup"},
		{true, false, []string{"rotation-key", "session-secret", "admin-password"}, 1, ""},
	} {
		begin(c.hasData, c.there...)
		made, err := makeKeys(keys, data, c.hasBackup)
		if len(made) != c.made || (err == nil) != (c.says == "") || err != nil && !strings.Contains(err.Error(), c.says) {
			t.Errorf("%+v: %v, %v", c, made, err)
		}
		for _, one := range c.there {
			if has(one) != "mine\n" {
				t.Errorf("%+v: %s was written over", c, one)
			}
		}
		if entries, _ := os.ReadDir(keys); len(entries) != len(c.there)+c.made {
			t.Errorf("%+v: %v", c, entries)
		}
	}
	begin(false)
	os.WriteFile(keys+"/rotation-key", nil, 0o600)
	if _, err := makeKeys(keys, data, false); err == nil || !strings.Contains(err.Error(), "is empty") {
		t.Error(err)
	}
}

func TestFolders(t *testing.T) {
	owner = os.Getuid()
	text := `36 35 98:0 /mnt1 /elsewhere rw,noatime master:1 - ext3 /dev/root rw
50 35 0:45 /appdata/my\040pds/data /data rw,relatime - fuse.shfs shfs rw,user_id=0,group_id=0
`
	its, ok := findMount(text, "/data")
	if !ok || its != (mount{"/appdata/my pds/data", "fuse.shfs", "shfs"}) {
		t.Fatal(its, ok)
	}
	data := folder{"/data", "DATA_FOLDER", "/mnt/user/appdata/my pds/data"}
	for _, c := range []struct {
		number int64
		its    mount
		says   string
	}{
		{fuse, its, "DATA_FOLDER=/mnt/cache/appdata/my pds/data"}, {fuse, mount{"/", "fuse.mergerfs", "a:b"}, "is on mergerfs (FUSE)"}, {0x01021994, mount{}, "/mnt/cache is in memory if there is no pool"}, {0x6969, mount{}, "on another machine"},
		{0x794C7630, mount{}, "overlay"}, {0xEF53, mount{}, ""}, {0x2FC12FC1, mount{}, ""}, {0x12345, mount{}, ""},
	} {
		if _, why := data.kind(c.number, c.its); (why == "") != (c.says == "") || !strings.Contains(why, c.says) {
			t.Errorf("%#x: %q", c.number, why)
		}
	}
	base := t.TempDir()
	own := folder{base, "DATA_FOLDER", "./data"}
	own.path = base
	if err := own.take(); err != nil {
		t.Error(err)
	}
	if info, _ := os.Stat(base); info.Mode().Perm() != 0o700 {
		t.Error(info.Mode())
	}
	if err := try(base, true); err != nil {
		t.Error(err)
	}
	entries := func(names ...string) (all []os.DirEntry) {
		at := t.TempDir()
		for _, one := range names {
			os.Mkdir(filepath.Join(at, one), 0o700)
		}
		all, _ = os.ReadDir(at)
		return all
	}
	keys, backup := folder{"/keys", "KEYS_FOLDER", "."}, folder{"/backup", "BACKUP_FOLDER", "/mnt/disk2"}
	for _, c := range []struct {
		folder folder
		names  []string
		want   string
	}{
		{data, []string{"store", "blobs"}, ""}, {data, []string{"photos", "blobs"}, "photos"}, {data, []string{"lost+found"}, ""}, {data, []string{tried + ".new"}, ""},
		// Many things are called store, or begin with "restored".
		{data, []string{"store", "photos"}, "photos"}, {data, []string{"restored-photos"}, "restored-photos"},
		{keys, []string{"rotation-key", "backup-key.new", "there-are-data", tried}, ""}, {keys, []string{".env", "compose.yaml"}, ".env"},
		{backup, []string{"alive", "claims", "index", "lists", "log", "things", "lost+found"}, ""}, {backup, []string{"claims", "photos"}, "photos"},
	} {
		if got := c.folder.strange(entries(c.names...)); got != c.want {
			t.Errorf("%s, %v: %q", c.folder.name, c.names, got)
		}
	}
	// A store that has been locked once is the server's, and whatever is beside it.
	os.MkdirAll(base+"/store", 0o700)
	os.WriteFile(base+"/store/LOCK", nil, 0o600)
	if got := own.strange(entries("store", "anything")); got != "" {
		t.Error(got)
	}
	// What somebody keeps beside the keys is theirs.
	kept := folder{t.TempDir(), "KEYS_FOLDER", "./keys"}
	os.WriteFile(kept.path+"/rotation-key", []byte("mine"), 0o600)
	if got := kept.strange(entries("rotation-key", "notes")); got != "" || kept.isKnown("notes") {
		t.Error(got)
	}
}

// Whoever has taken over the server can put a link into its folder, and this runs as root.
func TestTryFollowsNoLink(t *testing.T) {
	keys, data := t.TempDir(), t.TempDir()
	for _, one := range []string{tried, tried + ".new"} {
		os.WriteFile(keys+"/rotation-key", []byte("mine"), 0o600)
		if err := os.Symlink(keys+"/rotation-key", filepath.Join(data, one)); err != nil {
			t.Fatal(err)
		}
		if err := try(data, true); err != nil {
			t.Error(one, err)
		}
		if text := read(t, keys+"/rotation-key"); text != "mine" {
			t.Errorf("%s: the key is %q now", one, text)
		}
	}
}

// The disk with the keys and the data isn't there, and Docker has put empty folders in its place.
func TestNoSecondRotationKey(t *testing.T) {
	owner = os.Getuid()
	file, keys, data := t.TempDir()+"/sum", t.TempDir(), t.TempDir()
	if err := remembers(file, keys, data); err != nil {
		t.Error("before the first one: ", err)
	}
	if _, err := makeKeys(keys, data, false); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := errors.Join(remember(file, keys), remembers(file, keys, data)); err != nil {
			t.Error(err)
		}
	}
	if text := read(t, file); strings.Contains(text, strings.TrimSpace(read(t, keys+"/rotation-key"))) || len(text) != 65 {
		t.Errorf("%q", text)
	}
	if err := remembers(file, t.TempDir(), data); err == nil || !strings.Contains(err.Error(), "IS THE DISK THERE?") {
		t.Error(err)
	}
	// One that somebody has put there on purpose
	os.Remove(keys + "/rotation-key")
	os.WriteFile(keys+"/rotation-key", []byte("another"), 0o600)
	was := read(t, file)
	if err := errors.Join(remembers(file, keys, data), remember(file, keys)); err != nil || read(t, file) == was {
		t.Error(err)
	}
	if isNewAndEmpty(data) {
		t.Error("a folder of the server's user isn't new")
	}
	owner++
	if !isNewAndEmpty(data) || isNewAndEmpty(keys) {
		t.Error("an empty folder of somebody else is new, and one with something in it isn't")
	}
	owner--
}

func TestAlone(t *testing.T) {
	folder := t.TempDir()
	end := alone(folder)
	second := make(chan func())
	go func() { second <- alone(folder) }()
	select {
	case <-second:
		t.Fatal("two at once")
	case <-time.After(300 * time.Millisecond):
	}
	end()
	(<-second)()
}

func TestFenceRules(t *testing.T) {
	e := example(t, "HOME_ADDRESSES", "192.168.1.20:9000", "SMTP_HOST", "10.0.0.5", "SMTP_PORT", "587", "DIAMONDBACK_BACKUP_BUCKET", "http://192.168.1.21:3900/b")
	f, err := e.fence()
	if err != nil || f.mailPort != 587 || len(f.also) != 3 {
		t.Fatal(f, err)
	}
	out, in := f.rules(refused())
	if len(in) != 2 || len(out) != 9+len(f.also)+len(private)+3+5 {
		t.Error(len(in), len(out))
	}
}

func TestBackupThatCannotBegin(t *testing.T) {
	for _, c := range []struct {
		one oneBackup
		bad int
	}{
		{oneBackup{State: "well", SafeAt: "2026-12-23T00:00:00Z"}, 0}, {oneBackup{State: "starting"}, 0}, {oneBackup{State: "comparing"}, 0}, {oneBackup{State: "comparing", Why: "the bucket answered 403"}, 1}, {oneBackup{State: "first backup"}, 0}, {oneBackup{State: "behind"}, 1},
		{oneBackup{State: "starting", Why: "the bucket answered 403"}, 1}, {oneBackup{State: "first backup", Trouble: "the bucket answered 403"}, 1},
	} {
		r := &report{}
		if r.backup(c.one); r.bad != c.bad {
			t.Errorf("%+v: %d", c.one, r.bad)
		}
	}
}

// What says that a folder has to be given to the server's user is given last. Else a start that was cut off in the middle would leave files that the server can't read, and the next one would call it well.
func TestTakeGivesTheTopLast(t *testing.T) {
	base := t.TempDir()
	os.MkdirAll(base+"/store/accounts/00", 0o700)
	os.MkdirAll(base+"/store/z", 0o700)
	for _, one := range []string{"LOCK", "accounts/00/a", "z/b"} {
		os.WriteFile(base+"/store/"+one, nil, 0o600)
	}
	var given []string
	owner, lchown = os.Getuid()+1, func(path string, _, _ int) error {
		given = append(given, strings.TrimPrefix(path, base))
		return nil
	}
	defer func() { owner, lchown = os.Getuid(), os.Lchown }()
	if err := (folder{base, "DATA_FOLDER", "./data"}).take(); err != nil {
		t.Fatal(err)
	}
	if want := []string{"/store/accounts/00", "/store/accounts/00/a", "/store/z/b", "/store/LOCK", "/store/accounts", "/store/z", "/store", ""}; !slices.Equal(given, want) {
		t.Error(given)
	}
}
