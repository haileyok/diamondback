package main

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// sendToServer asks the server, as its administrator where that is needed. It has to hear who the visitor is.
func sendToServer(method, path string, body []byte) (status int, text []byte, err error) {
	r, err := http.NewRequest(method, fmt.Sprintf("http://127.0.0.1:%d%s", serverPort, path), bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	r.Header.Set(clientHeader, "127.0.0.1")
	if body != nil {
		r.Header.Set("Content-Type", "application/json")
	}
	if strings.HasPrefix(path, ofAdmin) || path == "/operator" || strings.HasPrefix(path, "/operator/") || path == ofServer+"createInviteCode" || path == ofServer+"createInviteCodes" {
		secret, err := os.ReadFile(keysFolder + "/admin-password")
		if err != nil {
			return 0, nil, err
		}
		r.SetBasicAuth("admin", strings.TrimSpace(string(secret)))
	}
	client := http.Client{Transport: &http.Transport{Proxy: nil}, Timeout: 90 * time.Second}
	got, err := client.Do(r)
	if err != nil {
		var refused syscall.Errno
		if errors.As(err, &refused) && refused == syscall.ECONNREFUSED {
			return 0, nil, errors.New("the server doesn't answer. Why it ended, or what it waits for, is in: docker compose logs server")
		}
		return 0, nil, err
	}
	defer got.Body.Close()
	text, err = io.ReadAll(io.LimitReader(got.Body, 16<<20))
	return got.StatusCode, text, err
}

// atServer is the same for what this program asks itself: JSON both ways, and an error for each answer but a 200.
func atServer(method, path string, body any, answer any) (status int, err error) {
	var words []byte
	if body != nil {
		if words, err = json.Marshal(body); err != nil {
			return 0, err
		}
	}
	status, text, err := sendToServer(method, path, words)
	if err != nil {
		return status, err
	}
	if status != http.StatusOK {
		var said struct{ Error, Message string }
		if json.Unmarshal(text, &said) == nil && said.Error+said.Message != "" {
			return status, fmt.Errorf("the server says no: %s (%d %s)", orElse(said.Message, said.Error), status, said.Error)
		}
		return status, fmt.Errorf("the server says no: %d %s", status, strings.TrimSpace(string(text[:min(300, len(text))])))
	}
	if answer != nil {
		return status, json.Unmarshal(text, answer)
	}
	return status, nil
}

// askByHand is for the operator's requests, which nobody has to be able to reach from outside. docs/SURFACE.md has them: "The operator's own requests", and com.atproto.admin.
func askByHand(words []string) error {
	method, body := "", []byte(nil)
	if len(words) > 0 && slices.Contains([]string{"GET", "POST"}, strings.ToUpper(words[0])) {
		method, words = strings.ToUpper(words[0]), words[1:]
	}
	if len(words) == 2 {
		body = []byte(words[1])
	}
	if len(words) == 0 || len(words) > 2 {
		return errors.New("pds ask [GET|POST] PATH [JSON], such as:\n  pds ask /operator                                       what there is\n  pds ask POST /operator/identities '{}'\n  pds ask 'com.atproto.admin.getAccountInfo?did=did:plc:..'")
	}
	if body != nil && !json.Valid(body) {
		return fmt.Errorf("%s isn't JSON. It wants single quotes around all of it, and double ones in it: '{\"send\":true}'", body)
	}
	if method == "" {
		method = ifElse(body == nil, "GET", "POST")
	}
	path := words[0]
	if !strings.HasPrefix(path, "/") {
		path = ifElse(strings.HasPrefix(path, "operator"), "/", "/xrpc/") + path
	}
	status, text, err := sendToServer(method, path, body)
	if err != nil {
		return err
	}
	var shown bytes.Buffer
	if json.Indent(&shown, text, "", "  ") != nil {
		// Whatever has taken the server's place doesn't write to this terminal.
		shown.Reset()
		for line := range strings.Lines(string(text)) {
			shown.WriteString(printable(strings.TrimRight(line, "\r\n")) + "\n")
		}
	}
	fmt.Println(strings.TrimSpace(shown.String()))
	if status/100 != 2 {
		return fmt.Errorf("the server answers %d", status)
	}
	return nil
}

const (
	ofServer = "/xrpc/com.atproto.server."
	ofAdmin  = "/xrpc/com.atproto.admin."
)

func makeCode(uses int) (string, error) {
	var made struct{ Code string }
	_, err := atServer("POST", ofServer+"createInviteCode", map[string]any{"useCount": uses}, &made)
	return made.Code, err
}

func invite(words []string) error {
	uses := 1
	if len(words) > 0 {
		var err error
		if uses, err = strconv.Atoi(words[0]); err != nil || uses < 1 || len(words) > 1 {
			return errors.New("pds invite [USES]: how many accounts the code is good for")
		}
	}
	code, err := makeCode(uses)
	if err != nil {
		return err
	}
	fmt.Println(code)
	return nil
}

// newPassword is one that can be read out: 24 letters in groups, some 120 bits.
func newPassword() string {
	text := strings.ToLower(rand.Text() + rand.Text())[:24]
	return strings.Join([]string{text[:6], text[6:12], text[12:18], text[18:]}, "-")
}

func account(words []string) error {
	if len(words) != 2 || !strings.Contains(words[1], "@") {
		return errors.New("pds account HANDLE EMAIL, such as: pds account alice." + orElse(environment().server("HOSTNAME"), "pds.example.com") + " alice@example.org")
	}
	code, err := makeCode(1)
	if err != nil {
		return err
	}
	secret := newPassword()
	var made struct{ DID, Handle string }
	if _, err := atServer("POST", ofServer+"createAccount", map[string]any{"handle": words[0], "email": words[1], "password": secret, "inviteCode": code}, &made); err != nil {
		return err
	}
	fmt.Printf("DID       %s\nhandle    %s\npassword  %s\n\nTheir owner should take another password: in the app, or by \"forgot password\".\n", made.DID, made.Handle, secret)
	return nil
}

func password(words []string) error {
	if len(words) != 1 {
		return errors.New("pds password HANDLE, or their DID")
	}
	did := words[0]
	if !strings.HasPrefix(did, "did:") {
		var found struct{ DID string }
		if _, err := atServer("GET", "/xrpc/com.atproto.identity.resolveHandle?handle="+url.QueryEscape(strings.TrimPrefix(did, "@")), nil, &found); err != nil {
			return fmt.Errorf("nobody here has the handle %s: %w", did, err)
		}
		did = found.DID
	}
	var its struct{ Handle string }
	if _, err := atServer("GET", ofAdmin+"getAccountInfo?did="+url.QueryEscape(did), nil, &its); err != nil {
		return err
	}
	secret := newPassword()
	if _, err := atServer("POST", ofAdmin+"updateAccountPassword", map[string]string{"did": did, "password": secret}, nil); err != nil {
		return err
	}
	fmt.Printf("handle    %s\npassword  %s\n\nAll that were signed in there have to sign in again.\n", its.Handle, secret)
	return nil
}

// theirYubiKeys are the keys of one account, as the server lists them.
type theirYubiKeys struct {
	DID, Handle, Email string
	Unreadable, Shut   bool
	Keys               []struct{ ID, Name, Added string }
}

func (its theirYubiKeys) say() {
	if its.Shut {
		fmt.Printf("%s\n  IT COULDN'T BE READ WHEN THE SERVER BEGAN, so nobody gets in there until the server is started again and can read it. Its log says more\n", its.DID)
		return
	}
	fmt.Printf("%s  %s\n", printable(its.Handle), its.DID)
	if its.Email != "" {
		// Its owner has chosen it too.
		fmt.Printf("  its address is %s\n", printable(its.Email))
	} else {
		fmt.Println("  it has no address")
	}
	if its.Unreadable {
		fmt.Println("  THEY CAN'T BE READ, so nobody can sign in there with the password. --remove takes them away")
	}
	for _, one := range its.Keys {
		// Its owner has chosen the name.
		fmt.Printf("  %s  added %s  %s\n", one.ID, one.Added, printable(one.Name))
	}
}

// without says what protects the account once this key is gone, or all if there is none, and nothing as long as another one is left.
func (its theirYubiKeys) without(key string) string {
	if len(its.Keys) == 0 && !its.Unreadable || key != "" && (len(its.Keys) != 1 || its.Keys[0].ID != key) {
		return ""
	}
	if its.Email == "" {
		return "no YubiKey will be left. Its password alone is enough then"
	}
	return "no YubiKey will be left. Its password alone is enough then, and whoever reads the mails to " + printable(its.Email) + " can set a new one. If that address isn't its owner's any more, put it right first"
}

func yubikey(words []string) error {
	if len(words) > 3 || len(words) > 1 && words[1] != "--remove" || len(words) > 0 && strings.HasPrefix(words[0], "-") {
		return errors.New("pds yubikey                         all accounts that have a YubiKey\n  pds yubikey HANDLE                  those of one, by its handle or DID\n  pds yubikey HANDLE --remove [KEY]   takes all of them away, or the one whose codes begin with KEY")
	}
	const path = "/operator/yubikeys"
	if len(words) < 2 {
		query, cursor := "", ""
		if len(words) == 1 {
			query = "account=" + url.QueryEscape(strings.TrimPrefix(words[0], "@"))
		}
		for {
			var all struct {
				Set      bool
				Accounts []theirYubiKeys
				Cursor   string
			}
			if _, err := atServer("GET", path+"?"+query+cursor, nil, &all); err != nil {
				return err
			}
			for _, one := range all.Accounts {
				if one.say(); len(one.Keys) == 0 && !one.Unreadable && !one.Shut {
					fmt.Println("  no YubiKey, so the password alone is enough")
				}
			}
			if all.Cursor == "" {
				if cursor == "" && len(all.Accounts) == 0 {
					fmt.Println("nobody has a YubiKey")
				}
				if !all.Set {
					fmt.Printf("%sYUBICO_ID and %sYUBICO_KEY aren't set: nobody can register a YubiKey, and nobody who has one can sign in with their password\n", prefix, prefix)
				}
				return nil
			}
			cursor = "cursor=" + url.QueryEscape(all.Cursor)
		}
	}
	asked := map[string]string{"account": strings.TrimPrefix(words[0], "@")}
	if len(words) == 3 {
		asked["key"] = words[2]
	}
	// What its owner is left with, before it is so.
	var before struct{ Accounts []theirYubiKeys }
	if _, err := atServer("GET", path+"?account="+url.QueryEscape(asked["account"]), nil, &before); err != nil {
		return err
	}
	for _, one := range before.Accounts {
		if warning := one.without(asked["key"]); warning != "" {
			fmt.Println(warning)
		}
	}
	var done struct {
		DID  string
		Left int
	}
	if _, err := atServer("POST", path+"/remove", asked, &done); err != nil {
		return err
	}
	defer fmt.Println("All their apps and browsers were signed out. App passwords go on: if a key was stolen, they should look through those in their app. A new password removes all of them")
	if done.Left > 0 {
		fmt.Printf("done. %s has %d left\n", done.DID, done.Left)
		return nil
	}
	fmt.Printf("done. %s has no YubiKey any more, and ITS PASSWORD ALONE IS ENOUGH NOW. If somebody else may know that: docker exec diamondback pds password %s\n", done.DID, done.DID)
	return nil
}

func keys([]string) error {
	fmt.Println("# Whoever has these can do everything here. Each is a file of this name in KEYS_FOLDER. Keep .env with them.")
	entries, err := os.ReadDir(keysFolder)
	if err != nil {
		return err
	}
	for _, one := range entries {
		if keysFolder+"/"+one.Name() == hadData || !one.Type().IsRegular() {
			continue
		}
		text, err := os.ReadFile(keysFolder + "/" + one.Name())
		if err != nil {
			return err
		}
		fmt.Printf("%-16s %s\n", one.Name(), strings.Join(strings.Fields(string(text)), ","))
	}
	return nil
}

// ---- The egress proxy

// atEgress sends a request to the proxy. It takes the whole URL in the first line, which Go's client does for http only.
func atEgress(method, target, body string, header map[string]string) (status int, failure, text string, err error) {
	u, err := url.Parse(target)
	if err != nil {
		return 0, "", "", err
	}
	c, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", egressPort), 3*time.Second)
	if err != nil {
		return 0, "", "", errors.New("the egress proxy doesn't answer: docker compose logs egress")
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(time.Minute))
	var b strings.Builder
	fmt.Fprintf(&b, "%s %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\nContent-Length: %d\r\nEgress-Timeout-Ms: 45000\r\n", method, target, u.Host, len(body))
	for name, value := range header {
		fmt.Fprintf(&b, "%s: %s\r\n", name, value)
	}
	if _, err := io.WriteString(c, b.String()+"\r\n"+body); err != nil {
		return 0, "", "", err
	}
	got, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		return 0, "", "", err
	}
	defer got.Body.Close()
	said, _ := io.ReadAll(io.LimitReader(got.Body, 1<<20))
	return got.StatusCode, got.Header.Get("Egress-Error"), strings.TrimSpace(string(said)), nil
}

func mail(words []string) error {
	e := environment()
	from := e.server("MAIL_FROM")
	if len(words) != 1 || !strings.Contains(words[0], "@") {
		return errors.New("pds mail ADDRESS")
	}
	if from == "" {
		return fmt.Errorf("no mail is sent: SMTP_HOST and %sMAIL_FROM aren't in .env", prefix)
	}
	letter, _ := json.Marshal(map[string]string{"from": from, "to": words[0], "subject": "A try from " + e.server("HOSTNAME"), "text": "The mails of " + e.server("HOSTNAME") + " arrive.\n"})
	status, failure, text, err := atEgress("POST", "http://egress/mail", string(letter), map[string]string{"Content-Type": "application/json"})
	if err != nil {
		return err
	}
	if status != http.StatusNoContent {
		return fmt.Errorf("%s\n%s", orElse(text, failure), wrongMail(failure, text))
	}
	fmt.Println("the mail server has taken it. If it doesn't arrive, look into the spam, and at what the mail server says of", from)
	return nil
}

// wrongMail is what to do when the mail server doesn't take a mail.
func wrongMail(failure, text string) string {
	switch {
	case failure == "busy":
		return "That is MAILS_AN_HOUR and MAILS_A_DAY in .env, so that nobody can send a flood in your name"
	case failure == "mail-server-refused" && strings.Contains(text, "AUTH"):
		return "The name or the password is wrong: SMTP_USER and SMTP_PASSWORD. A $ in it wants single quotes in .env"
	case failure == "mail-server-refused":
		return "The mail server lets nobody send who hasn't signed in, or not from this address: SMTP_USER, SMTP_PASSWORD and " + prefix + "MAIL_FROM"
	case failure == "mail-refused", failure == "no-such-mailbox":
		return "The mail server has taken the password but not this mail. Many let you send only from an address that they know: " + prefix + "MAIL_FROM"
	case failure == "tls-failure":
		return "TLS doesn't come about. SMTP_PORT is 465 for TLS from the start, and 587 as a rule for the other kind. SMTP_HOST has to be the name in the mail server's certificate"
	case failure == "connect-failure", failure == "timeout":
		return "Nobody answers there: SMTP_HOST and SMTP_PORT. A mail server in your own network has to be in HOME_ADDRESSES too"
	}
	return "Look at SMTP_HOST, SMTP_PORT, SMTP_USER and SMTP_PASSWORD"
}

// ---- How it is

// health is for Docker, which asks every now and then. It says nothing if all is well.
func health(words []string) error {
	switch strings.Join(words, " ") {
	case "server":
		_, err := atServer("GET", "/xrpc/_health", nil, nil)
		prune(copies, time.Now(), 2*time.Second)
		return err
	case "egress", "egress --say":
		status, _, text, err := atEgress("GET", "http://egress/state", "", nil)
		if err == nil && status != http.StatusOK {
			err = fmt.Errorf("the egress proxy answers with %d", status)
		}
		if err == nil && len(words) > 1 {
			fmt.Println(text)
		}
		return err
	case "network":
		_, err := fenceSays()
		return err
	}
	return errors.New("pds health server|egress|network")
}

// report is what `state` says, a line for each thing.
type report struct{ bad int }

func (r *report) say(is bool, what, format string, args ...any) bool {
	mark := "ok    "
	if !is {
		mark = "WRONG "
		r.bad++
	}
	fmt.Printf("%s %-9s %s\n", mark, what, printable(fmt.Sprintf(format, args...)))
	return is
}

func (r *report) note(what, format string, args ...any) {
	fmt.Printf("note   %-9s %s\n", what, printable(fmt.Sprintf(format, args...)))
}

func state([]string) error {
	e, r := environment(), &report{}
	host := e.server("HOSTNAME")
	program, _ := os.ReadFile("/program")
	r.note("program", "%s", strings.ReplaceAll(strings.TrimSpace(orElse(string(program), "nobody has said what it is")), "\n", ", "))

	var about struct{ Version string }
	_, err := atServer("GET", "/xrpc/_health", nil, &about)
	isUp := r.say(err == nil, "server", "%s", ifElse(err == nil, "it answers, "+about.Version, fmt.Sprint(err)))

	says, err := fenceSays()
	r.say(err == nil && !strings.HasPrefix(says, "THERE"), "fence", "%s", ifElse(err == nil, says, "the container of the network says nothing. If it was started anew without the others, they are still in the old network: docker compose restart"))
	if version := landlock(); version >= 6 {
		r.say(true, "landlock", "the kernel has version %d", version)
	} else {
		r.note("landlock", "the kernel has %s, so the server's walls are fewer (docs/DOCKER.md, \"What holds it\")", ifElse(version > 0, fmt.Sprint("version ", version), "none"))
	}

	status, _, text, err := atEgress("GET", "http://egress/state", "", nil)
	var proxy struct {
		Home                                   string
		Mail                                   bool
		Writes, MostWrites                     int
		MailsHour, MailsDay, MostHour, MostDay int
		Ledger                                 string
	}
	if err == nil && (status != http.StatusOK || json.Unmarshal([]byte(text), &proxy) != nil) {
		err = fmt.Errorf("it answers with %d", status)
	}
	if r.say(err == nil, "egress", "%s", ifElse(err == nil, "it answers", fmt.Sprint(err))) {
		if proxy.Home == "unknown" {
			r.say(false, "egress", "it can't find out this home's own address, and until it has, handles, apps and other servers can't be looked up. It asks 1.1.1.1 at port 53 over TCP: something in your network may keep that from it")
		}
		if proxy.Ledger != "kept" {
			r.say(false, "egress", "it can't write down what goes out (%s), so nothing goes to the directory and no mail. Is the disk full that has Docker's own folder?", orElse(proxy.Ledger, "it says nothing"))
		}
		if proxy.MostWrites > 0 {
			r.say(proxy.Writes < proxy.MostWrites, "directory", "%d of %d writes within the last hour (PLC_WRITES_AN_HOUR)", proxy.Writes, proxy.MostWrites)
		}
	}
	if !proxy.Mail {
		r.note("mail", "none is sent. Nobody can get a new password by mail, or move away without your help")
	} else {
		r.say(proxy.MailsHour < proxy.MostHour && proxy.MailsDay < proxy.MostDay, "mail", "%d of %d within the last hour, %d of %d within a day (MAILS_AN_HOUR, MAILS_A_DAY)", proxy.MailsHour, proxy.MostHour, proxy.MailsDay, proxy.MostDay)
	}

	lines, why := tunnel()
	// It takes some seconds when all has just been started, and that is no mistake.
	for i := 0; i < 20 && lines == 0; i++ {
		time.Sleep(time.Second)
		lines, why = tunnel()
	}
	r.say(lines > 0, "tunnel", "%s", ifElse(lines > 0, fmt.Sprintf("%d connections with Cloudflare", lines), why))
	if isUp && lines > 0 {
		outside(r, host)
		for _, domain := range strings.Split(orElse(e.server("HANDLE_DOMAINS"), "."+host), ",") {
			handles(r, strings.TrimSpace(domain))
		}
	}

	var disk syscall.Statfs_t
	if syscall.Statfs(dataFolder, &disk) == nil {
		free, keep := int64(disk.Bavail)*disk.Bsize, keepFree(e)
		r.say(free > keep, "disk", "%d GB free for DATA_FOLDER%s", free/1e9, ifElse(free > keep, "", ", and uploads are refused below "+prefix+"KEEP_FREE"))
	}
	if all := copiesIn(copies); len(all) > 0 {
		r.note("copies", "%d of the data, from before updates. The newest is before/%s (docs/DOCKER.md, \"An update, and the way back\")", len(all), all[len(all)-1])
	}
	if aside, _ := filepath.Glob(copies + "/aside-*"); len(aside) > 0 {
		r.note("copies", "the data that a way back has put aside are still in before/%s, with the keys of all accounts. Nobody removes them but you", filepath.Base(aside[0]))
	}
	if exists(keysFolder + "/rotation-keys-before") {
		r.note("keys", "there is a rotation key from before. Once no DID names it any more it can go (docs/DOCKER.md, \"Other keys\")")
	}
	if exists(keysFolder + "/" + keysThatAreOver) {
		r.note("keys", "%s in KEYS_FOLDER has rotation keys that are over. Remove it once you are sure that no DID names one of them (docs/DOCKER.md, \"Other keys\")", keysThatAreOver)
	}
	if e["BACKUP_FOLDER"] != "" && !isOwn(backupFolder) {
		r.say(false, "backup", "BACKUP_FOLDER (%s) doesn't belong to the server's user. IS THE DISK THERE? Once it is: docker compose restart server", e["BACKUP_FOLDER"])
	}
	if isUp {
		yubikeys(r)
		backups(r)
	}
	if r.bad > 0 {
		return errSaid
	}
	return nil
}

func ifElse(is bool, yes, no string) string {
	if is {
		return yes
	}
	return no
}

// yubikeys is about accounts that have one while the server can't ask Yubico.
func yubikeys(r *report) {
	var its struct {
		Set      bool
		Accounts []theirYubiKeys
		Cursor   string
	}
	if _, err := atServer("GET", "/operator/yubikeys", nil, &its); err != nil {
		r.say(false, "yubikeys", "%v", err)
		return
	}
	r.yubikeys(its.Set, len(its.Accounts), its.Cursor != "")
}

func (r *report) yubikeys(isSet bool, count int, more bool) {
	many := fmt.Sprint(count, ifElse(more, " accounts or more", ifElse(count == 1, " account", " accounts")))
	switch {
	case !isSet && count > 0:
		r.say(false, "yubikeys", "%s WITH A YUBIKEY CAN'T SIGN IN, as %sYUBICO_ID and %sYUBICO_KEY aren't set. Who that is: docker exec diamondback pds yubikey", many, prefix, prefix)
	case isSet:
		r.note("yubikeys", "%s with one", many)
	}
}

func landlock() int {
	version, _, e := syscall.RawSyscall(444, 0, 0, 1)
	if e != 0 {
		return 0
	}
	return int(version)
}

// tunnel is how many connections cloudflared has with Cloudflare, or what is wrong if there is none.
func tunnel() (int, string) {
	client := http.Client{Transport: &http.Transport{Proxy: nil}, Timeout: 5 * time.Second}
	got, err := client.Get(fmt.Sprintf("http://127.0.0.1:%d/ready", tunnelPort))
	if err != nil {
		return 0, "cloudflared doesn't answer yet. If that stays so, its token isn't one: docker compose logs tunnel"
	}
	defer got.Body.Close()
	var its struct{ ReadyConnections int }
	json.NewDecoder(got.Body).Decode(&its)
	return its.ReadyConnections, "cloudflared has no connection with Cloudflare. If its log says \"Unauthorized\", TUNNEL_TOKEN is from a tunnel that is gone or the token was made anew: docker compose logs tunnel"
}

// outside asks for this server as a visitor would, by its name and through Cloudflare.
func outside(r *report, host string) {
	status, failure, text, err := atEgress("GET", "https://"+host+ofServer+"describeServer", "", nil)
	var here, there struct{ DID string }
	atServer("GET", ofServer+"describeServer", nil, &here)
	json.Unmarshal([]byte(text), &there)
	const service = "In Cloudflare's dashboard, the tunnel's route for this name has to lead to http://localhost:2583"
	switch {
	case err != nil:
		r.say(false, "outside", "%v", err)
	case status == http.StatusOK && there.DID == here.DID:
		r.say(true, "outside", "https://%s leads to this server", host)
	case status == http.StatusOK:
		r.say(false, "outside", "https://%s leads to another server than this one, %s", host, orElse(there.DID, "and that is none of this kind"))
	case failure == "no-such-name":
		r.say(false, "outside", "there is no name %s in the DNS. The route in the tunnel's settings makes it (Networking, Tunnels, your tunnel, Routes)", host)
	case failure == "tls-failure":
		r.say(false, "outside", "there is no certificate for %s. Cloudflare's free one is for example.com and *.example.com, and not for a name with one part more", host)
	case failure == "timeout":
		r.say(false, "outside", "https://%s doesn't answer. %s", host, service)
	case failure != "":
		r.say(false, "outside", "https://%s can't be asked: %s", host, orElse(text, failure))
	case status == 530:
		r.say(false, "outside", "https://%s: Cloudflare says that the tunnel isn't there (530). The name may lead to another tunnel than the token is from", host)
	case status == http.StatusBadGateway, status == http.StatusNotFound:
		r.say(false, "outside", "https://%s answers %d. %s", host, status, service)
	default:
		r.say(false, "outside", "https://%s answers %d. A setting of the zone may stand in between, such as Bot Fight Mode or a rule", host, status)
	}
}

// handles looks whether others can check a handle below this domain by itself. If not they need a TXT record each.
func handles(r *report, domain string) {
	name := "nobody-has-this-one" + domain
	status, failure, text, err := atEgress("GET", "https://"+name+"/.well-known/atproto-did", "", nil)
	switch {
	case err == nil && status == http.StatusNotFound && strings.Contains(text, "User not found"):
		r.say(true, "handles", "those below %s work by themselves", domain)
	case failure == "tls-failure":
		r.note("handles", "for names below %s there is no certificate, so each such handle wants a TXT record: docs/DOCKER.md, \"Handles\"", domain)
	default:
		r.note("handles", "names below %s don't lead here (%s), so each such handle wants a TXT record: docs/DOCKER.md, \"Handles\"", domain, orElse(failure, fmt.Sprint(status)))
	}
}

// oneBackup is what the server says of one.
type oneBackup struct {
	To, State, SafeAt, Why, Trouble string
	SecondsAtRisk                   int
}

func (r *report) backup(one oneBackup) {
	safe := "nothing is safe yet"
	if one.State == "starting" || one.State == "comparing" {
		safe = "what was there before still is. The server looks through it"
	}
	if one.SafeAt != "" {
		safe = fmt.Sprintf("all from before %s is safe, %d s ago", one.SafeAt, one.SecondsAtRisk)
	}
	if one.State == "well" {
		r.say(true, "backup", "to %s: %s", one.To, safe)
		return
	}
	why := orElse(one.Why, one.Trouble)
	// One that has only begun is fine, but not if it can't go on, as with a wrong key.
	if why == "" && (one.State == "first backup" || one.State == "starting" || one.State == "comparing") {
		r.note("backup", "to %s: %s, and %s", one.To, one.State, safe)
		return
	}
	if why != "" {
		why = ". " + strings.TrimRight(why, ".")
	}
	r.say(false, "backup", "to %s: %s, and %s%s. docs/BACKUPS.md, \"Watching it\"", one.To, strings.ToUpper(one.State), safe, why)
}

// backups says how each of them is, as deploy/backup state does.
func backups(r *report) {
	var its struct {
		Backups  []oneBackup
		Restored *struct {
			AccountsLeft int
			Accounts     int
			Found        []any
		}
	}
	if _, err := atServer("GET", "/operator/backup", nil, &its); err != nil {
		r.say(false, "backup", "%v", err)
		return
	}
	if len(its.Backups) == 0 {
		r.note("backup", "THERE IS NONE. If this disk is lost, so is every account that lives here")
	}
	for _, one := range its.Backups {
		r.backup(one)
	}
	if its.Restored != nil && its.Restored.AccountsLeft > 0 {
		r.note("restored", "%d of %d accounts are still to be looked at", its.Restored.AccountsLeft, its.Restored.Accounts)
	} else if its.Restored != nil && len(its.Restored.Found) > 0 {
		r.note("restored", "%d accounts have left or changed since that moment: docs/BACKUPS.md, \"After a restore\"", len(its.Restored.Found))
	}
}
