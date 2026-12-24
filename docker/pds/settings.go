package main

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/netip"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"diamondback/conformance/egress/proxy"
)

const prefix = "DIAMONDBACK_"

// What may stand in .env. First what compose.yaml and this program make something of.
var ours = []string{"IMAGE", "CLOUDFLARED", "TUNNEL_TOKEN", "TUNNEL_PROTOCOL", "DATA_FOLDER", "KEYS_FOLDER", "BACKUP_FOLDER", "ANY_FILE_SYSTEM", "SMTP_HOST", "SMTP_PORT", "SMTP_USER", "SMTP_PASSWORD",
	"PLC_WRITES_AN_HOUR", "MAILS_AN_HOUR", "MAILS_A_DAY", "COPY_BEFORE_UPDATE", "PULL_IMAGE", "HOME_ADDRESSES", "DNS", "MEMORY", "PROCESSORS", "CPUS"}

// Then the server's own, without DIAMONDBACK_. The README's section "Settings" has them all, and the server says itself what a value has to look like.
var theServers = []string{"HOSTNAME", "HOSTNAMES_BEFORE", "DID", "HANDLE_DOMAINS", "CONTACT_EMAIL", "PRIVACY_URL", "TERMS_URL", "PLC_URL", "PLC_WRITES", "RECOVERY_KEY", "END_DIDS", "INVITE_REQUIRED", "AGENT_PRINCIPALS", "AGENTS_PER_HOUR", "MAIL_FROM",
	"OAUTH", "OAUTH_REFUSED", "SPACES", "PULL", "RATE_LIMITS", "LOOKUPS_ACCOUNTS_ONLY", "ANY_SERVICE", "YUBICO_ID", "YUBICO_KEY", "APPVIEW", "APPVIEW_URL", "APPVIEW_IMAGES", "CRAWLERS", "MODERATION", "MODERATION_URL", "REPORTS", "REPORTS_URL",
	"BLOB_LIMIT", "ACCOUNT_BLOBS", "ACCOUNT_DATA", "FILES_MEMORY", "KEEP_FREE", "PASS_LIMIT", "CONNECTIONS", "CLIENT_CONNECTIONS", "LOOPS", "DID_DOC_IN_SESSIONS",
	"BACKUP_BUCKET", "BACKUP_PREFIX", "BACKUP_REGION", "BACKUP_ACCESS_KEY", "BACKUP_SECRET_KEY", "BACKUP_EVERY", "BACKUP_KEEP", "BACKUP_DELETES", "BACKUP_RATE", "BACKUP_ANNOUNCE", "BACKUP_LET_GO"}

// And what nobody may set here, with the reason.
var notHere = map[string]string{
	"LISTEN": "the port is always 2583, on loopback, so that the address in the tunnel's settings stays right", "DATA": "that is DATA_FOLDER here", "EGRESS": "the egress proxy has its place already",
	"CLIENT_HEADER": "it is always CF-Connecting-IP, as visitors come by Cloudflare's tunnel", "PLC_OPERATIONS_AN_HOUR": "that is PLC_WRITES_AN_HOUR here", "BACKUP_FOLDER": "that is BACKUP_FOLDER here, without DIAMONDBACK_",
	"ROTATION_KEY": aKey, "ROTATION_KEY_FILE": aKey, "SESSION_SECRET": aKey, "SESSION_SECRET_FILE": aKey, "ADMIN_PASSWORD": aKey, "ADMIN_PASSWORD_FILE": aKey, "BACKUP_KEY": aKey, "BACKUP_KEY_FILE": aKey,
	"ROTATION_KEYS_BEFORE": "write those into the file rotation-keys-before in KEYS_FOLDER", "ROTATION_KEYS_BEFORE_FILE": "it is the file rotation-keys-before in KEYS_FOLDER", "YUBICO_KEY_FILE": "that is DIAMONDBACK_YUBICO_KEY here", "BACKUP_SECRET_KEY_FILE": "that is DIAMONDBACK_BACKUP_SECRET_KEY here",
}

const aKey = "it is a file in KEYS_FOLDER, which setup makes"

// What a container has besides.
var notAsked = []string{"PATH", "HOME", "HOSTNAME", "TERM", "PWD", "SHLVL", "SSL_CERT_FILE"}

func (e env) server(name string) string { return e[prefix+name] }
func (e env) is(name string) bool       { return e.server(name) == "true" }
func (e env) hasYubico() bool           { return e.server("YUBICO_ID") != "" && e.server("YUBICO_KEY") != "" }
func (e env) hasBackup() bool           { return e.server("BACKUP_BUCKET") != "" || e["BACKUP_FOLDER"] != "" }

// problem is a mistake in the settings: which one, and what to do about it. No text has a secret in it.
type problem struct{ name, what string }

// The name of a host, as in a URL.
var hostName = regexp.MustCompile(`^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]$`)

// problems are all mistakes that can be seen in the settings alone. What the server says of its own comes on top (setup.go).
func (e env) problems() (all []problem) {
	add := func(name, format string, args ...any) { all = append(all, problem{name, fmt.Sprintf(format, args...)}) }
	all = append(all, e.unknown()...)

	switch host := e.server("HOSTNAME"); {
	case host == "":
		add(prefix+"HOSTNAME", "is missing. It is the name that people reach the server by, such as pds.example.com, the one that leads to the tunnel")
	case host == "pds.example.com":
		add(prefix+"HOSTNAME", "is still the example's. Write the name in that leads to your tunnel")
	case !hostName.MatchString(host):
		bare := strings.ToLower(host)
		if _, rest, ok := strings.Cut(bare, "://"); ok {
			bare = rest
		}
		bare, _, _ = strings.Cut(bare, "/")
		bare, _, _ = strings.Cut(bare, ":")
		if hostName.MatchString(bare) {
			add(prefix+"HOSTNAME", "is %s, and it has to be the name alone, without https:// and without anything behind it: %sHOSTNAME=%s", host, prefix, bare)
		} else {
			add(prefix+"HOSTNAME", "is %s, and it has to be a name such as pds.example.com", host)
		}
	}

	if why := wrongToken(e["TUNNEL_TOKEN"]); why != "" {
		add("TUNNEL_TOKEN", "%s", why)
	}
	if one := e["TUNNEL_PROTOCOL"]; one != "" && !slices.Contains([]string{"http2", "quic", "auto"}, one) {
		add("TUNNEL_PROTOCOL", "is %s, and it has to be http2, quic or auto", one)
	}

	from, host := e.server("MAIL_FROM"), e["SMTP_HOST"]
	switch {
	case from != "" && host == "":
		add("SMTP_HOST", "is missing, and %sMAIL_FROM is set. Name the mail server, or take both out, and then no mail is sent", prefix)
	case from == "" && host != "":
		add(prefix+"MAIL_FROM", "is missing, and SMTP_HOST is set. It is the address that the mails come from, such as pds@example.com, and the mail server has to let you send as that")
	case host != "":
		if _, err := e.mailURL(); err != nil {
			add("SMTP_HOST", "%v", err)
		}
		if (e["SMTP_USER"] == "") != (e["SMTP_PASSWORD"] == "") {
			add("SMTP_PASSWORD", "and SMTP_USER belong together, and only one of them is set. If the password has a $ in it, write it in single quotes")
		}
	}

	if (e.server("YUBICO_ID") == "") != (e.server("YUBICO_KEY") == "") {
		add(prefix+"YUBICO_KEY", "and %sYUBICO_ID belong together, and only one of them is set. Yubico gives you both at once: https://upgrade.yubico.com/getapikey/", prefix)
	}

	if _, err := e.also(); err != nil {
		add("HOME_ADDRESSES", "%v", err)
	}
	if text := e.server("BACKUP_BUCKET"); text != "" {
		if bucket, err := proxy.ParseStorage(text); err != nil {
			add(prefix+"BACKUP_BUCKET", "has to be a URL such as https://s3.eu-central-1.amazonaws.com/my-bucket: %v", err)
		} else if _, ok := literal(bucket); !ok && (bucket.Scheme != "https" || bucket.Port() != "" && bucket.Port() != "443") && e["HOME_ADDRESSES"] == "" {
			add(prefix+"BACKUP_BUCKET", "is without TLS or at another port than 443, and the fence lets the proxy go to such a place only by its address. Write the address in the place of %s, or name both in HOME_ADDRESSES, as 192.168.1.20:9000", bucket.Hostname())
		}
		for _, name := range []string{"BACKUP_ACCESS_KEY", "BACKUP_SECRET_KEY"} {
			if e.server(name) == "" {
				add(prefix+name, "is missing, and %sBACKUP_BUCKET is set. The keeper of the bucket gives you both keys, and only once", prefix)
			}
		}
	}
	for _, name := range []string{"ANY_FILE_SYSTEM", "COPY_BEFORE_UPDATE"} {
		if !slices.Contains([]string{"", "true", "false"}, e[name]) {
			add(name, "has to be true or false")
		}
	}
	for _, name := range []string{"PLC_WRITES_AN_HOUR", "MAILS_AN_HOUR", "MAILS_A_DAY"} {
		if n, err := strconv.Atoi(orElse(e[name], "20")); err != nil || n < 1 {
			add(name, "has to be a number, 1 at least")
		}
	}
	for _, one := range e.rules() {
		if _, err := proxy.ParseRule(one.text); err != nil {
			add(one.from, "names no server that can be asked: %v", err)
		}
	}
	return all
}

// unknown: a name that nobody knows may be one that we know with a mistake in it, and then its value would be lost without a word.
func (e env) unknown() (all []problem) {
	var known []string
	known = append(known, ours...)
	for _, one := range theServers {
		known = append(known, prefix+one)
	}
	for _, name := range slices.Sorted(keysOf(e)) {
		if slices.Contains(known, name) || slices.Contains(notAsked, name) || strings.HasPrefix(name, "COMPOSE_") {
			continue
		}
		if why, ok := notHere[strings.TrimPrefix(name, prefix)]; ok && strings.HasPrefix(name, prefix) {
			all = append(all, problem{name, "doesn't belong into .env: " + why})
			continue
		}
		what := "is no setting. Take it out, or look for a mistake in the name"
		if near := nearest(name, known); near != "" {
			what = "is no setting. Is it " + near + "?"
		}
		all = append(all, problem{name, what})
	}
	return all
}

func keysOf(e env) func(func(string) bool) {
	return func(yield func(string) bool) {
		for name := range e {
			if !yield(name) {
				return
			}
		}
	}
}

// nearest is the known name that one may have meant.
func nearest(name string, known []string) string {
	if slices.Contains(known, prefix+name) {
		return prefix + name
	}
	best, least := "", 4
	for _, one := range known {
		if d := distance(name, one); d < least {
			best, least = one, d
		}
	}
	return best
}

// distance is how many letters have to be changed, put in or taken out.
func distance(a, b string) int {
	row := make([]int, len(b)+1)
	for i := range row {
		row[i] = i
	}
	for i := range len(a) {
		corner := row[0]
		row[0] = i + 1
		for j := range len(b) {
			change := corner
			if a[i] != b[j] {
				change++
			}
			corner = row[j+1]
			row[j+1] = min(change, row[j]+1, corner+1)
		}
	}
	return row[len(b)]
}

// wrongToken says why this is no token for a tunnel, as far as that can be seen in it. Whether there is such a tunnel only Cloudflare knows.
func wrongToken(token string) string {
	const where = "In Cloudflare's dashboard: Networking, Tunnels, your tunnel, Overview, \"Tunnel token\""
	if token == "" {
		return "is missing, and without it nobody reaches the server. " + where
	}
	if words := strings.Fields(token); len(words) > 1 {
		for _, one := range words {
			if strings.HasPrefix(one, "eyJ") {
				return "has the whole command in it. Only the long word that begins with eyJ is the token"
			}
		}
		return "has spaces in it, and a token is one long word that begins with eyJ. " + where
	}
	for _, from := range []*base64.Encoding{base64.StdEncoding, base64.RawStdEncoding} {
		if text, err := from.DecodeString(token); err == nil {
			var its struct {
				Account string `json:"a"`
				Tunnel  string `json:"t"`
				Secret  []byte `json:"s"`
			}
			if json.Unmarshal(text, &its) == nil && its.Account != "" && its.Tunnel != "" && len(its.Secret) > 0 {
				return ""
			}
		}
	}
	return "isn't a tunnel's token, or a part of it is missing. It is one long word that begins with eyJ. " + where
}

// ---- What the parts are told

// mailURL is what the egress proxy gets to hear, or "" if there is no mail server. At port 465 TLS comes first, and at any other the mail server is asked for it (STARTTLS).
func (e env) mailURL() (string, error) {
	host := e["SMTP_HOST"]
	if host == "" {
		return "", nil
	}
	if strings.ContainsAny(host, "/@: ") {
		return "", fmt.Errorf("has to be the mail server's name alone, such as smtp.example.com. The port is SMTP_PORT")
	}
	port := orElse(e["SMTP_PORT"], "465")
	if n, err := strconv.ParseUint(port, 10, 16); err != nil || n == 0 {
		return "", fmt.Errorf("has SMTP_PORT=%s beside it, and that has to be a port, such as 465 or 587", port)
	}
	u := url.URL{Scheme: "smtp", Host: net.JoinHostPort(host, port)}
	if port == "465" {
		u.Scheme = "smtps"
	}
	if e["SMTP_USER"] != "" {
		u.User = url.UserPassword(e["SMTP_USER"], e["SMTP_PASSWORD"])
	}
	if _, err := proxy.ParseMailServer(u.String()); err != nil {
		return "", err
	}
	return u.String(), nil
}

// literal is a bucket's or mail server's own address, if the settings have that and no name.
func literal(u *url.URL) (netip.AddrPort, bool) {
	address, err := netip.ParseAddr(u.Hostname())
	if err != nil || !address.Is4() {
		return netip.AddrPort{}, false
	}
	port, _ := strconv.ParseUint(u.Port(), 10, 16)
	if port == 0 {
		port = map[string]uint64{"http": 80, "https": 443, "smtp": 587, "smtps": 465}[u.Scheme]
	}
	return netip.AddrPortFrom(address, uint16(port)), true
}

// also: where the fence lets the egress proxy go besides public addresses at the usual ports. The proxy itself goes there only for backups and mails.
func (e env) also() (all []netip.AddrPort, err error) {
	for _, text := range strings.FieldsFunc(e["HOME_ADDRESSES"], func(r rune) bool { return r == ',' || r == ' ' }) {
		one, err := netip.ParseAddrPort(text)
		if err != nil || !one.Addr().Is4() || one.Port() == 0 {
			return nil, fmt.Errorf("has %s in it, and it is made of addresses with a port, such as 192.168.1.20:9000, with commas between them", text)
		}
		all = append(all, one)
	}
	if bucket, err := proxy.ParseStorage(e.server("BACKUP_BUCKET")); err == nil {
		if one, ok := literal(bucket); ok {
			all = append(all, one)
		}
	}
	if text, err := e.mailURL(); err == nil && text != "" {
		if u, err := url.Parse(text); err == nil {
			if one, ok := literal(u); ok {
				all = append(all, one)
			}
		}
	}
	return all, nil
}

func (e env) mailPort() uint16 {
	if e["SMTP_HOST"] == "" {
		return 0
	}
	port, _ := strconv.ParseUint(orElse(e["SMTP_PORT"], "465"), 10, 16)
	return uint16(port)
}

func (e env) fence() (fence, error) {
	also, err := e.also()
	return fence{e.mailPort(), also}, err
}

// rule is one for the egress proxy, and the setting that it is there for.
type rule struct{ text, from string }

// rules are all requests that the server's settings make it send to others. The egress proxy lets out these and no other, whatever becomes of the server.
func (e env) rules() (all []rule) {
	add := func(from, format string, args ...any) {
		all = append(all, rule{fmt.Sprintf(format, args...), prefix + from})
	}
	// A name that can't exist, as for a server that nobody gets a DID from in a directory, is never asked.
	if directory := strings.TrimRight(e.server("PLC_URL"), "/"); directory != "" && !strings.HasSuffix(directory, ".invalid") {
		add("PLC_URL", "GET,HEAD %s/", directory)
		if e.is("PLC_WRITES") {
			add("PLC_URL", "POST %s/did:plc:*", directory)
		}
	}
	var asked []string
	for _, name := range []string{"APPVIEW", "MODERATION", "REPORTS"} {
		did, _, _ := strings.Cut(e.server(name), "#")
		if did == "" {
			continue
		}
		at := strings.TrimRight(e.server(name+"_URL"), "/")
		if at == "" {
			at = "https://" + strings.TrimPrefix(did, "did:web:")
		}
		if !slices.Contains(asked, at) {
			asked = append(asked, at)
			add(name, "GET,POST %s/xrpc/", at)
		}
	}
	for _, relay := range strings.Split(e.server("CRAWLERS"), ",") {
		if relay = strings.TrimRight(strings.ToLower(strings.TrimSpace(relay)), "/"); relay != "" {
			add("CRAWLERS", "POST %s/xrpc/com.atproto.sync.requestCrawl", relay)
		}
	}
	// Whose handle that is, the document of a did:web, that of an app, and the server that an account moves here from: any public host can be asked for these.
	add("HOSTNAME", "GET https://*/")
	add("HOSTNAME", "TXT _atproto.*")
	add("OAUTH", "TXT _lexicon.*")
	if e.is("ANY_SERVICE") || e.is("SPACES") {
		add("ANY_SERVICE", "GET,POST https://*/xrpc/")
	}
	// The code of a YubiKey stands behind the ?. The proxy can't tell who has the server ask: that no stranger does is the server's own part (yubikeys.rt, is_theirs). What the proxy keeps to is that nothing else there is asked, and
	// that no other rule and no redirect leads to this host, whether this is set or not. It isn't told the key.
	if e.server("YUBICO_ID") != "" {
		add("YUBICO_ID", "GET https://api.yubico.com/wsapi/2.0/verify?")
	}
	return all
}

// talks says for people what the rules say for the proxy: whom this server asks or tells something, and how to turn that off.
func (e env) talks() (all []string) {
	add := func(whom, what, off string) { all = append(all, fmt.Sprintf("%-44s %s. Off: %s", whom, what, off)) }
	host := func(name string) string {
		at := e.server(name + "_URL")
		if at == "" {
			at = strings.TrimPrefix(e.server(name), "did:web:")
		}
		return strings.TrimPrefix(at, "https://")
	}
	if directory := e.server("PLC_URL"); directory != "" {
		what, off := "is only read", "there is no server without a directory"
		if e.is("PLC_WRITES") {
			what, off = "GETS AN ENTRY FOR EACH ACCOUNT, AND NOTHING THERE CAN EVER BE REMOVED", prefix+"PLC_WRITES=false, and then nobody gets a new did:plc here"
		}
		add(strings.TrimPrefix(directory, "https://"), what, off)
	}
	for _, relay := range strings.FieldsFunc(e.server("CRAWLERS"), func(r rune) bool { return r == ',' || r == ' ' }) {
		add(strings.TrimPrefix(relay, "https://"), "is asked to read all that people post here, and hands it on to everybody", "take it out of "+prefix+"CRAWLERS")
	}
	if e.server("APPVIEW") != "" {
		add(host("APPVIEW"), "hears what people here ask for in Bluesky's app", prefix+"APPVIEW=, and then that app doesn't work here")
	}
	if e.server("REPORTS") != "" {
		add(host("REPORTS"), "gets what people here report", prefix+"REPORTS= and "+prefix+"REPORTS_URL=")
	}
	if e.server("MODERATION") != "" {
		add(host("MODERATION"), "MAY TAKE THINGS DOWN HERE", prefix+"MODERATION=")
	}
	if e.is("ANY_SERVICE") {
		add("whatever service somebody's app names", "gets that one's requests, such as Bluesky's chats", prefix+"ANY_SERVICE=false")
	}
	if e.is("OAUTH") {
		add("the server of any app", "is asked who that is when somebody signs in to it", prefix+"OAUTH=false")
	}
	if e.is("PULL") {
		add("the old server of whoever moves here", "is asked for their posts and files", prefix+"PULL=false")
	}
	if e.hasYubico() {
		add("api.yubico.com", "says whether a YubiKey's code is right, and hears no names", prefix+"YUBICO_ID= and "+prefix+"YUBICO_KEY=, and then nobody who has a YubiKey can sign in")
	}
	if e["SMTP_HOST"] != "" {
		add(e["SMTP_HOST"], "gets the mails, from "+e.server("MAIL_FROM"), "SMTP_HOST= and "+prefix+"MAIL_FROM=")
	}
	if bucket := e.server("BACKUP_BUCKET"); bucket != "" {
		add(bucket, "gets the backup, encrypted", prefix+"BACKUP_BUCKET=")
	}
	add("whoever a handle or a DID leads to", "is asked for the file that says so", "nothing")
	add("Cloudflare", "sees everything that visitors send and get, passwords too", "nothing, as they come by its tunnel")
	return all
}

// egressArguments are those of /egress.
func (e env) egressArguments() (all []string) {
	if e.server("PLC_URL") != "" && e.is("PLC_WRITES") {
		all = append(all, "-plc-writes", "-writes", orElse(e["PLC_WRITES_AN_HOUR"], "20"))
	}
	all = append(all, "-mails", orElse(e["MAILS_AN_HOUR"], "50")+","+orElse(e["MAILS_A_DAY"], "200"), "-ledger", ledgerFolder+"/ledger")
	if bucket := e.server("BACKUP_BUCKET"); bucket != "" {
		all = append(all, "-storage", bucket)
	}
	for _, one := range e.rules() {
		all = append(all, "-only", one.text)
	}
	return append(all, fmt.Sprintf("127.0.0.1:%d", egressPort))
}

// serverEnvironment is all that the server gets to hear. keysBefore: whether there are rotation keys from before.
func (e env) serverEnvironment(keysBefore bool) (all []string) {
	add := func(name, value string) { all = append(all, prefix+name+"="+value) }
	for _, name := range theServers {
		if value := e.server(name); value != "" && e.isFor(name) {
			add(name, value)
		}
	}
	add("LISTEN", fmt.Sprintf("127.0.0.1:%d", serverPort))
	add("EGRESS", fmt.Sprintf("127.0.0.1:%d", egressPort))
	add("DATA", dataFolder)
	add("CLIENT_HEADER", clientHeader)
	add("ROTATION_KEY_FILE", keysFolder+"/rotation-key")
	add("SESSION_SECRET_FILE", keysFolder+"/session-secret")
	add("ADMIN_PASSWORD_FILE", keysFolder+"/admin-password")
	if keysBefore {
		add("ROTATION_KEYS_BEFORE_FILE", keysFolder+"/rotation-keys-before")
	}
	if e.is("PLC_WRITES") {
		add("PLC_OPERATIONS_AN_HOUR", orElse(e["PLC_WRITES_AN_HOUR"], "20"))
	}
	if e["BACKUP_FOLDER"] != "" {
		add("BACKUP_FOLDER", backupFolder)
	}
	if e.hasBackup() {
		add("BACKUP_KEY_FILE", keysFolder+"/backup-key")
	}
	return all
}

// isFor: whether the server knows what to do with it. What is said of a backup that there isn't is a mistake for it, and in .env those lines are there from the beginning.
func (e env) isFor(name string) bool {
	switch name {
	case "BACKUP_PREFIX", "BACKUP_REGION", "BACKUP_ACCESS_KEY", "BACKUP_SECRET_KEY":
		return e.server("BACKUP_BUCKET") != ""
	case "BACKUP_EVERY", "BACKUP_KEEP", "BACKUP_DELETES", "BACKUP_RATE", "BACKUP_LET_GO":
		return e.hasBackup()
	}
	return true
}

// keepFree is how much of the disk the server leaves free.
func keepFree(e env) int64 {
	n, err := strconv.ParseInt(orElse(e.server("KEEP_FREE"), "1073741824"), 10, 64)
	if err != nil {
		return 1 << 30
	}
	return n
}

func orElse(value, usual string) string {
	if value == "" {
		return usual
	}
	return value
}
