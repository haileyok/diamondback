package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"

	"diamondback/deploy/backlog"
)

// The two files that make a name on the web an account's DID and its handle.
var documents = map[string]string{"/.well-known/did.json": "application/json", "/.well-known/atproto-did": "text/plain"}

// identity serves them, and nothing else. They are read for each request, since
// did.json changes once: first it has our key, then the server's.
func identity(args []string) error {
	if len(args) != 1 {
		return errors.New("usage: identity DIR")
	}
	socket := filepath.Join(args[0], "http.sock")
	os.Remove(socket)
	l, err := net.Listen("unix", socket)
	if err != nil {
		return err
	}
	if err := os.Chmod(socket, 0o660); err != nil {
		return err
	}
	if err := backlog.Raise(l.(syscall.Conn)); err != nil {
		return err
	}
	log.Print("ready")
	server := &http.Server{ReadTimeout: 10 * time.Second, WriteTimeout: 10 * time.Second, IdleTimeout: 90 * time.Second, MaxHeaderBytes: 16 << 10,
		Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			kind, ok := documents[r.URL.Path]
			text, err := os.ReadFile(filepath.Join(args[0], filepath.Base(r.URL.Path)))
			if !ok || err != nil || r.Method != "GET" && r.Method != "HEAD" {
				http.Error(w, "Not Found", http.StatusNotFound)
				return
			}
			w.Header().Set("Content-Type", kind)
			// Whoever checks a signature needs the present one, and Cloudflare must not change it.
			w.Header().Set("Cache-Control", "no-store, no-transform")
			w.Header().Set("Access-Control-Allow-Origin", "*")
			w.Write(text)
		})}
	return server.Serve(l)
}

// account makes an account whose DID is a did:web, so that nothing is written to
// the PLC directory. It is what a move to another server is: the document names a
// key of ours, with which we sign that the server may make the account; then it
// gets the server's key, and the account is activated. Our key is worth nothing
// after that, and is never written anywhere.
//
//	tools account -server URL -host NAME -identity NAME (-publish COMMAND | -control URL) [-invite CODE] [-H 'K: V'] -o FILE
//	tools account .. -plc FOLDER -rotation DID:KEY -directory URL [-send-for-good URL]
//
// The second makes an account with a did:plc in the same way (directory.go). That is two entries in the PLC directory, which stay there for good. Without
// -send-for-good, which has to name the directory once more, it only prepares both, shows them, and stops.
//
// COMMAND gets the name of a file as its last argument and its content as input,
// and has to come back when everybody can read it. -control is for cocoon's
// conformance harness, whose internet takes any answer for any name. FILE gets
// the password, before the account is made: if this is cut off somewhere, the same
// command goes on from there.
func account(args []string) error {
	f := flag.NewFlagSet("account", flag.ExitOnError)
	a := &maker{more: headers{}}
	f.StringVar(&a.server, "server", "", "where the server is")
	f.StringVar(&a.host, "host", "", "its name")
	f.StringVar(&a.name, "identity", "", "the name that becomes did:web:NAME and the handle")
	f.StringVar(&a.publish, "publish", "", "command that publishes a file")
	f.StringVar(&a.control, "control", "", "the harness's control address instead")
	f.Var(a.more, "H", "header for each request")
	invite := f.String("invite", "", "invite code")
	email := f.String("email", "", "e-mail address")
	out := f.String("o", "", "file for handle and password")
	folder := f.String("plc", "", "folder outside every checkout, for the keys and the operations of a did:plc")
	rotation := f.String("rotation", "", "the server's own rotation key, as a did:key")
	place := f.String("directory", "", "the PLC directory that the server reads")
	send := f.String("send-for-good", "", "the directory again: write to it")
	standin := f.String("standin", "", "a socket that takes the directory's place in a rehearsal")
	f.Parse(args)
	if a.server == "" || a.host == "" || a.name == "" || *out == "" || (a.publish == "") == (a.control == "") {
		return errors.New("usage: account -server URL -host NAME -identity NAME (-publish COMMAND | -control URL) [-invite CODE] -o FILE")
	}
	if *email == "" {
		*email = "first-account@example.com"
	}
	did := "did:web:" + a.name
	if *folder != "" {
		there, err := directoryAt(*place, *standin)
		if err != nil {
			return err
		}
		if a.plc, err = a.prepare(*folder, strings.Fields(strings.ReplaceAll(*rotation, ",", " "))); err != nil {
			return err
		}
		a.plc.directory, did = there, a.plc.did
		a.plc.show(os.Stdout)
		if *send == "" {
			fmt.Printf("Nothing has been sent. With -send-for-good %s the first two go there, and the account is made.\n", there.url)
			return nil
		}
		if *send != there.url {
			return fmt.Errorf("-send-for-good %s, and the server reads %s", *send, there.url)
		}
		a.plc.isToBeWritten = true
		if err := a.plc.send(0); err != nil {
			return err
		}
	}
	password, err := passwordIn(*out, did)
	if err != nil {
		return err
	}
	var made session
	if password == "" {
		password = rand.Text()
		text := fmt.Sprintf("server    https://%s\nhandle    %s\ndid       %s\npassword  %s\n", a.host, a.name, did, password)
		if err := os.WriteFile(*out, []byte(text), 0o600); err != nil {
			return err
		}
	} else if made, err = a.signIn(did, password); err == nil {
		log.Print("the account is there already")
		// Somebody may have put another DID there since.
		if err := a.show("atproto-did", []byte(did)); err != nil {
			return err
		}
	} else if no := (*refused)(nil); !errors.As(err, &no) || no.status != http.StatusUnauthorized {
		// Only that answer says that there is no such account. After any other, making it anew could take away the document of one that works.
		return err
	}
	if made.AccessJwt == "" {
		if made, err = a.make(did, password, *email, *invite); err != nil {
			return err
		}
	}

	log.Print("the name's document, with the server's key")
	var wanted credentials
	if err := a.ask("GET", "com.atproto.identity.getRecommendedDidCredentials", made.AccessJwt, nil, &wanted); err != nil {
		return err
	}
	multikey, ok := strings.CutPrefix(wanted.VerificationMethods["atproto"], "did:key:")
	if !ok {
		return errors.New("the server doesn't say which key it signs with")
	}
	if a.plc != nil {
		if err = a.plc.same(&wanted); err == nil {
			err = a.plc.send(1)
		}
	} else {
		err = a.show("did.json", a.document(did, multikey))
	}
	if err != nil {
		return err
	}

	log.Print("activation")
	if err := a.ask("POST", "com.atproto.server.activateAccount", made.AccessJwt, nil, nil); err != nil {
		return err
	}
	now, err := a.signIn(a.name, password)
	if err != nil {
		return err
	}
	if now.Did != did || now.Active == nil || !*now.Active {
		return errors.New("the account isn't active")
	}
	var seen struct {
		HandleIsCorrect bool
	}
	if err := a.ask("GET", "com.atproto.repo.describeRepo?repo="+did, "", nil, &seen); err != nil {
		return err
	}
	if !seen.HandleIsCorrect {
		return errors.New("the handle doesn't lead to the account")
	}
	fmt.Printf("%s is active, and its handle is %s. The password is in %s\n", did, a.name, *out)
	return nil
}

type session struct {
	AccessJwt, Did, Handle string
	Active                 *bool
}

func (a *maker) signIn(who, password string) (made session, err error) {
	err = a.ask("POST", "com.atproto.server.createSession", "", map[string]any{"identifier": who, "password": password}, &made)
	return made, err
}

// passwordIn: what an earlier run wrote into the file for this DID, or nothing if there is no file.
func passwordIn(file, did string) (string, error) {
	text, err := os.ReadFile(file)
	if errors.Is(err, os.ErrNotExist) {
		return "", nil
	} else if err != nil {
		return "", err
	}
	fields := strings.Fields(string(text))
	if len(fields) != 8 || fields[5] != did {
		return "", fmt.Errorf("%s is something else, and not from a start of this for %s", file, did)
	}
	return fields[7], nil
}

// make has the server make the account, which isn't active yet.
func (a *maker) make(did, password, email, invite string) (made session, err error) {
	var key *ecdsa.PrivateKey
	if a.plc != nil {
		key = a.plc.own
	} else if key, err = ecdsa.GenerateKey(elliptic.P256(), rand.Reader); err != nil {
		return made, err
	}

	log.Print("the name's documents, with a key of ours")
	if err := a.show("atproto-did", []byte(did)); err != nil {
		return made, err
	}
	if a.plc == nil {
		if err := a.show("did.json", a.document(did, strings.TrimPrefix(didKeyOf(&key.PublicKey), "did:key:"))); err != nil {
			return made, err
		}
	}

	log.Print("the account")
	token, err := sign(key, map[string]any{"iss": did, "aud": "did:web:" + a.host, "lxm": "com.atproto.server.createAccount",
		"iat": time.Now().Unix(), "exp": time.Now().Add(time.Minute).Unix(), "jti": rand.Text()})
	if err != nil {
		return made, err
	}
	input := map[string]any{"did": did, "handle": a.name, "email": email, "password": password}
	if invite != "" {
		input["inviteCode"] = invite
	}
	if err := a.ask("POST", "com.atproto.server.createAccount", token, input, &made); err != nil {
		return made, err
	}
	if made.Did != did || made.Handle != a.name {
		return made, fmt.Errorf("the server made %s, %s", made.Did, made.Handle)
	}
	return made, nil
}

type maker struct {
	server, host, name, publish, control string
	more                                 headers
	plc                                  *directoryAccount // of an account with a did:plc
}

func (a *maker) document(did, multikey string) []byte {
	text, _ := json.MarshalIndent(map[string]any{
		"@context":           []string{"https://www.w3.org/ns/did/v1", "https://w3id.org/security/multikey/v1"},
		"id":                 did,
		"alsoKnownAs":        []string{"at://" + a.name},
		"verificationMethod": []any{map[string]string{"id": did + "#atproto", "type": "Multikey", "controller": did, "publicKeyMultibase": multikey}},
		"service":            []any{map[string]string{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": "https://" + a.host}},
	}, "", "  ")
	return text
}

func (a *maker) show(file string, text []byte) error {
	if a.control != "" {
		path := "/.well-known/" + file
		question, _ := json.Marshal(map[string]any{"host": a.name, "path": path, "status": 200, "body": text,
			"headers": map[string][]string{"Content-Type": {documents[path]}}})
		answer, err := http.Post(a.control+"/respond", "application/json", bytes.NewReader(question))
		if err != nil {
			return err
		}
		answer.Body.Close()
		if answer.StatusCode != 200 {
			return errors.New("the harness: " + answer.Status)
		}
		return nil
	}
	command := exec.Command(a.publish, file)
	command.Stdin, command.Stdout, command.Stderr = bytes.NewReader(text), os.Stderr, os.Stderr
	return command.Run()
}

// refused is an answer that isn't a 200.
type refused struct {
	name, text string
	status     int
}

func (r *refused) Error() string { return fmt.Sprintf("%s: %d %.300s", r.name, r.status, r.text) }

func (a *maker) ask(method, name, token string, input, output any) error {
	var body io.Reader
	if input != nil {
		text, _ := json.Marshal(input)
		body = bytes.NewReader(text)
	}
	r, err := http.NewRequest(method, a.server+"/xrpc/"+name, body)
	if err != nil {
		return err
	}
	r.Header = http.Header(a.more).Clone()
	r.Host = a.host
	if input != nil {
		r.Header.Set("Content-Type", "application/json")
	}
	if token != "" {
		r.Header.Set("Authorization", "Bearer "+token)
	}
	// Redirects aren't followed. This runs on the machine itself, outside every wall, and whoever has taken over the server would choose
	// where the next request goes, with a token or a password in it.
	client := http.Client{Timeout: 60 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	answer, err := client.Do(r)
	if err != nil {
		return err
	}
	defer answer.Body.Close()
	text, err := io.ReadAll(io.LimitReader(answer.Body, 1<<20))
	if err != nil {
		return err
	}
	if answer.StatusCode != 200 {
		return &refused{name, string(text), answer.StatusCode}
	}
	if output == nil {
		return nil
	}
	return json.Unmarshal(text, output)
}

// sign makes a JWT with ES256.
func sign(key *ecdsa.PrivateKey, claims map[string]any) (string, error) {
	part := func(value any) string {
		text, _ := json.Marshal(value)
		return base64.RawURLEncoding.EncodeToString(text)
	}
	text := part(map[string]string{"typ": "JWT", "alg": "ES256"}) + "." + part(claims)
	signature, err := signature64(key, []byte(text))
	return text + "." + base64.RawURLEncoding.EncodeToString(signature), err
}

// signature64 has r and s one after the other. atproto and the PLC directory want the smaller of the two s that are valid.
func signature64(key *ecdsa.PrivateKey, text []byte) ([]byte, error) {
	digest := sha256.Sum256(text)
	r, s, err := ecdsa.Sign(rand.Reader, key, digest[:])
	if err != nil {
		return nil, err
	}
	if order := key.Curve.Params().N; s.Cmp(new(big.Int).Rsh(order, 1)) > 0 {
		s.Sub(order, s)
	}
	signature := make([]byte, 64)
	r.FillBytes(signature[:32])
	s.FillBytes(signature[32:])
	return signature, nil
}

func base58(data []byte) string {
	n, base, digit := new(big.Int).SetBytes(data), big.NewInt(58), new(big.Int)
	var out []byte
	for n.Sign() > 0 {
		n.DivMod(n, base, digit)
		out = append(out, letters58[digit.Int64()])
	}
	for _, one := range data {
		if one != 0 {
			break
		}
		out = append(out, letters58[0])
	}
	slices.Reverse(out)
	return string(out)
}
