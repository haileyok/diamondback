package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"log"
	"math/big"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"slices"
	"strings"
	"time"
)

// An account's place in the PLC directory, made by hand and not by the server.
//
// All of it is in one folder, which nobody but its owner may read and which lies in no checkout, and nothing of it is ever in a container:
//
//	rotation-key     the key that can change the DID or end it. The first in the list, so for 72 hours it can also take back what the server's key has done
//	account-key      the account's own key until the server's takes its place. Worth nothing after that
//	did              the DID, and what it was made for
//	1-make.json      the operation that makes the DID. Nobody can sign that the server may make the account but whoever has its key, so first that is ours
//	2-server.json    the next, with the server's keys
//	3-end.json       and the last, which ends the DID. It is signed already, so that nobody needs this program, the key or the server for it later:
//	                 curl -H 'Content-Type: application/json' -d @3-end.json DIRECTORY/DID
//
// What is in the files is what is shown, and what is sent.
type directoryAccount struct {
	folder, did   string
	key, own      *ecdsa.PrivateKey
	made          purpose
	directory     // where to
	isToBeWritten bool
}

type purpose struct{ DID, Host, Handle string }

var steps = []string{"1-make.json", "2-server.json", "3-end.json"}

// openFolder: one of ours, or a new one if isNew.
func openFolder(path string, isNew bool) error {
	if !filepath.IsAbs(path) {
		return fmt.Errorf("%s: the whole path is needed", path)
	}
	real, err := filepath.EvalSymlinks(filepath.Dir(path))
	if err != nil {
		return err
	}
	for at := filepath.Join(real, filepath.Base(path)); ; at = filepath.Dir(at) {
		if _, err := os.Lstat(filepath.Join(at, ".git")); err == nil {
			return fmt.Errorf("%s is in the checkout %s, and a key must be in none", path, at)
		}
		if at == filepath.Dir(at) {
			break
		}
	}
	if isNew {
		if err := os.Mkdir(path, 0o700); err != nil && !errors.Is(err, fs.ErrExist) {
			return err
		}
	}
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode().Perm()&0o077 != 0 {
		return fmt.Errorf("%s has to be a folder that only its owner may read (%v)", path, info.Mode())
	}
	return nil
}

func readKey(file string) (*ecdsa.PrivateKey, error) {
	text, err := os.ReadFile(file)
	if err != nil {
		return nil, err
	}
	block, _ := pem.Decode(text)
	if block == nil {
		return nil, fmt.Errorf("%s has no key", file)
	}
	key, err := x509.ParsePKCS8PrivateKey(block.Bytes)
	if err != nil {
		return nil, err
	}
	if key, ok := key.(*ecdsa.PrivateKey); ok && key.Curve == elliptic.P256() {
		return key, nil
	}
	return nil, fmt.Errorf("%s has a key of another kind", file)
}

// newKey never takes the place of a key that is there.
func newKey(file string) (*ecdsa.PrivateKey, error) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	secret, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		return nil, err
	}
	return key, writeOnce(file, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: secret}))
}

func writeOnce(file string, text []byte) error {
	f, err := os.OpenFile(file, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	_, err = f.Write(text)
	return errors.Join(err, f.Sync(), f.Close())
}

func (d *directoryAccount) file(name string) string { return filepath.Join(d.folder, name) }

func (d *directoryAccount) read(step int) (op operation, err error) {
	text, err := os.ReadFile(d.file(steps[step]))
	if err == nil {
		err = json.Unmarshal(text, &op)
	}
	return op, err
}

// open reads a folder that `prepare` has filled, and checks all of it again.
func openDirectoryAccount(folder string) (*directoryAccount, error) {
	d := &directoryAccount{folder: folder}
	if err := openFolder(folder, false); err != nil {
		return nil, err
	}
	text, err := os.ReadFile(d.file("did"))
	if err == nil {
		err = json.Unmarshal(text, &d.made)
	}
	if err != nil {
		return nil, err
	}
	d.did = d.made.DID
	if d.key, err = readKey(d.file("rotation-key")); err != nil {
		return nil, err
	}
	if d.own, err = readKey(d.file("account-key")); err != nil {
		return nil, err
	}
	_, err = d.log()
	return d, err
}

// log is what the directory's log will be with all three operations. Each has to be as the directory wants it, and to say what we think that it says.
func (d *directoryAccount) log() ([]entry, error) {
	var log []entry
	now := time.Now()
	for i, name := range steps {
		op, err := d.read(i)
		if err != nil {
			return nil, err
		}
		if log, err = follow(d.did, log, op, now.Add(time.Duration(i)*time.Second)); err != nil {
			return nil, fmt.Errorf("the directory wouldn't take %s: %w", name, err)
		}
		if by, err := signer(op, []string{didKeyOf(&d.key.PublicKey)}); err != nil {
			return nil, fmt.Errorf("%s: not signed by the key in this folder (%s): %w", name, by, err)
		}
		if i < 2 && !reflect.DeepEqual(op["alsoKnownAs"], []any{"at://" + d.made.Handle}) || i < 2 && !reflect.DeepEqual(op["services"], services(d.made.Host)) {
			return nil, fmt.Errorf("%s isn't for %s at %s", name, d.made.Handle, d.made.Host)
		}
	}
	return log, nil
}

func services(host string) map[string]any {
	return map[string]any{"atproto_pds": map[string]any{"type": "AtprotoPersonalDataServer", "endpoint": "https://" + host}}
}

func texts(all []string) (out []any) {
	for _, one := range all {
		out = append(out, one)
	}
	return out
}

func (d *directoryAccount) operation(keys map[string]any, rotation []string, prev any) (operation, error) {
	return signed(operation{"type": "plc_operation", "rotationKeys": texts(append([]string{didKeyOf(&d.key.PublicKey)}, rotation...)), "verificationMethods": keys,
		"alsoKnownAs": texts([]string{"at://" + d.made.Handle}), "services": services(d.made.Host), "prev": prev}, d.key)
}

// write puts an operation into its file, and into no other's place.
func (d *directoryAccount) write(step int, op operation) error {
	text, err := json.MarshalIndent(op, "", "  ")
	if err != nil {
		return err
	}
	return writeOnce(d.file(steps[step]), append(text, '\n'))
}

// server makes the second operation and the third, which depend on what the server says.
func (d *directoryAccount) server(keys map[string]any, rotation []string) error {
	first, err := d.read(0)
	if err != nil {
		return err
	}
	prev, err := cidOf(first)
	if err != nil {
		return err
	}
	second, err := d.operation(keys, rotation, prev)
	if err != nil {
		return err
	}
	if prev, err = cidOf(second); err != nil {
		return err
	}
	last, err := signed(operation{"type": "plc_tombstone", "prev": prev}, d.key)
	if err != nil {
		return err
	}
	return errors.Join(d.write(1, second), d.write(2, last))
}

// prepare makes keys and operations, or takes those that are there. It asks our own server only, for the keys that it will give the account (reserveSigningKey), and
// rotation is the server's own key as a did:key.
func (a *maker) prepare(folder string, rotation []string) (*directoryAccount, error) {
	if _, err := os.Lstat(filepath.Join(folder, steps[2])); err == nil {
		d, err := openDirectoryAccount(folder)
		if err == nil && (d.made.Host != a.host || d.made.Handle != a.name) {
			err = fmt.Errorf("%s is for %s at %s", folder, d.made.Handle, d.made.Host)
		}
		return d, err
	}
	if len(rotation) == 0 {
		return nil, errors.New("-rotation is missing: the server's own rotation key, as a did:key")
	}
	if err := openFolder(folder, true); err != nil {
		return nil, err
	}
	if found, err := os.ReadDir(folder); err != nil || len(found) > 0 {
		return nil, fmt.Errorf("%s has something in it, but not all that belongs there. Take another folder (%v)", folder, err)
	}
	d := &directoryAccount{folder: folder, made: purpose{Host: a.host, Handle: a.name}}
	var err error
	if d.key, err = newKey(d.file("rotation-key")); err != nil {
		return nil, err
	}
	if d.own, err = newKey(d.file("account-key")); err != nil {
		return nil, err
	}
	first, err := d.operation(map[string]any{"atproto": didKeyOf(&d.own.PublicKey)}, nil, nil)
	if err != nil {
		return nil, err
	}
	if d.did, err = didOf(first); err != nil {
		return nil, err
	}
	d.made.DID = d.did
	text, _ := json.MarshalIndent(d.made, "", "  ")
	if err := errors.Join(writeOnce(d.file("did"), append(text, '\n')), d.write(0, first)); err != nil {
		return nil, err
	}
	var keys struct{ SigningKey, KemKey string }
	for _, name := range []string{"reserveSigningKey", "reserveKemKey"} {
		if err := a.ask("POST", "com.atproto.server."+name, "", map[string]string{"did": d.did}, &keys); err != nil {
			return nil, err
		}
	}
	if err := d.server(map[string]any{"atproto": keys.SigningKey, "atproto_kem": keys.KemKey}, rotation); err != nil {
		return nil, err
	}
	return openDirectoryAccount(folder)
}

func (d *directoryAccount) show(out io.Writer) {
	fmt.Fprintf(out, "\nThe DID will be %s, with the handle %s, at https://%s.\n", d.did, d.made.Handle, d.made.Host)
	for i, what := range []string{"makes the DID, with a key of ours", "gives it the server's keys, so that the account works", "ends the DID for good. It is ready and isn't sent now"} {
		text, _ := os.ReadFile(d.file(steps[i]))
		fmt.Fprintf(out, "\nOperation %d %s (%s):\n%s", i+1, what, d.file(steps[i]), text)
	}
	fmt.Fprint(out, "\nAll three are as the directory's rules want them. What the directory has taken stays there for everybody to read, also after the end: this DID, the handle, the host's name,\nthe keys above, and the time of each operation.\n\n")
}

// ---- The directory itself

type directory struct {
	url    string
	client *http.Client
}

// directoryAt has no default, and takes no URL that could be read in two ways. standin is a socket that is asked in its place, for a rehearsal.
func directoryAt(url, standin string) (directory, error) {
	if !regexp.MustCompile(`^https://[a-z0-9-]+(\.[a-z0-9-]+)+$`).MatchString(url) {
		return directory{}, fmt.Errorf("the directory has to be https:// and the name of a host, and it is %q", url)
	}
	transport := &http.Transport{Proxy: nil, TLSHandshakeTimeout: 10 * time.Second}
	if standin != "" {
		transport.DialContext = func(ctx context.Context, _, _ string) (net.Conn, error) {
			return new(net.Dialer).DialContext(ctx, "unix", standin)
		}
	}
	return directory{url, &http.Client{Transport: transport, Timeout: 30 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}, nil
}

func (d directory) request(method, path string, body []byte) (int, []byte, error) {
	r, err := http.NewRequest(method, d.url+"/"+path, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	if body != nil {
		r.Header.Set("Content-Type", "application/json")
	}
	answer, err := d.client.Do(r)
	if err != nil {
		return 0, nil, err
	}
	defer answer.Body.Close()
	text, err := io.ReadAll(io.LimitReader(answer.Body, 1<<20))
	return answer.StatusCode, text, err
}

// last is the DID's last operation, or nil if the directory doesn't know the DID.
func (d directory) last(did string) (op operation, err error) {
	status, text, err := d.request("GET", did+"/log/last", nil)
	switch {
	case err != nil:
		return nil, err
	case status == 404:
		return nil, nil
	case status != 200:
		return nil, fmt.Errorf("the directory: %d %.300s", status, text)
	}
	return op, json.Unmarshal(text, &op)
}

// send has the directory take one of the operations in the folder, after those before it. It is asked what it has first, and again after: an answer that got lost
// doesn't mean that it has nothing.
func (d *directoryAccount) send(step int) error {
	op, err := d.read(step)
	if err != nil {
		return err
	}
	last, err := d.last(d.did)
	if err != nil {
		return err
	}
	for later := step; later < len(steps); later++ {
		if one, err := d.read(later); err == nil && reflect.DeepEqual(last, one) {
			log.Printf("the directory has %s already", steps[later])
			return nil
		}
	}
	var before operation
	if step > 0 {
		if before, err = d.read(step - 1); err != nil {
			return err
		}
	}
	if !reflect.DeepEqual(last, before) {
		return fmt.Errorf("the directory's last operation of %s is none of ours: %v", d.did, last)
	}
	return d.post(op, steps[step])
}

// errRefused: it breaks the directory's rules. That is a 400 and nothing else: a 409 is for two at the same moment, and a 403 or a 429 comes from what stands before the directory.
// After those nobody knows, and the same command goes on from there.
var errRefused = errors.New("the directory hasn't taken")

func (d *directoryAccount) post(op operation, name string) error {
	text, err := json.Marshal(op)
	if err != nil {
		return err
	}
	if !d.isToBeWritten {
		return errors.New("nobody has said that this may be written")
	}
	log.Printf("%s goes to %s, for good", name, d.url)
	status, said, err := d.request("POST", d.did, text)
	for range 10 {
		if last, wrong := d.last(d.did); wrong == nil && reflect.DeepEqual(last, op) {
			return nil
		}
		if err == nil && status >= 400 && status < 500 {
			break
		}
		time.Sleep(time.Second)
	}
	if err == nil && status == 400 {
		return fmt.Errorf("%w %s: %d %.300s", errRefused, name, status, said)
	}
	return fmt.Errorf("nobody knows whether the directory has taken %s: %d %.300s %v", name, status, said, err)
}

// same: what the server says that the account's entry should have, after the account is there, has to be what the second operation gives it. If it isn't, there is
// a new one, and somebody looks at it first.
func (d *directoryAccount) same(wanted *credentials) error {
	op, err := d.read(1)
	if err != nil {
		return err
	}
	ours := didKeyOf(&d.key.PublicKey)
	keys := map[string]any{}
	for name, key := range wanted.VerificationMethods {
		keys[name] = key
	}
	if reflect.DeepEqual(op["verificationMethods"], keys) && slices.Equal(textsIn(op, "rotationKeys"), append([]string{ours}, wanted.RotationKeys...)) &&
		slices.Equal(textsIn(op, "alsoKnownAs"), wanted.AlsoKnownAs) && reflect.DeepEqual(op["services"], wanted.Services) {
		return nil
	}
	for _, name := range steps[1:] {
		if err := os.Rename(d.file(name), d.file(fmt.Sprintf("%s.%d", name, time.Now().Unix()))); err != nil {
			return err
		}
	}
	if err := d.server(keys, wanted.RotationKeys); err != nil {
		return err
	}
	if _, err := d.log(); err != nil {
		return err
	}
	d.show(os.Stdout)
	return errors.New("the server wants other keys than the second operation had, so there is a new one, above. Nothing but the first has been sent. Look at it, and run the same again")
}

type credentials struct {
	RotationKeys, AlsoKnownAs []string
	VerificationMethods       map[string]string
	Services                  map[string]any
}

// endDID ends a DID that `account -plc` has made. It needs the folder and nothing else: no server, no tunnel.
//
//	tools end-did -plc FOLDER -directory URL [-send-for-good URL]
//
// Without the last switch it asks nobody, and shows what it would send. If somebody has changed the DID with the server's key, even if ours is in the list no more, the
// same end works for 72 hours after that, and nobody can take it back.
func endDID(args []string) error {
	f := flag.NewFlagSet("end-did", flag.ExitOnError)
	folder := f.String("plc", "", "the folder with the keys and the operations")
	place := f.String("directory", "", "the directory")
	send := f.String("send-for-good", "", "the directory again: write to it")
	standin := f.String("standin", "", "a socket that takes the directory's place in a rehearsal")
	f.Parse(args)
	d, err := openDirectoryAccount(*folder)
	if err != nil {
		return err
	}
	if d.directory, err = directoryAt(*place, *standin); err != nil {
		return err
	}
	if *send == "" {
		text, _ := os.ReadFile(d.file(steps[2]))
		fmt.Printf("%s would end for good with this (%s):\n%s\nNothing has been sent, and nobody was asked. -send-for-good %s sends it.\n", d.did, d.file(steps[2]), text, d.url)
		return nil
	}
	if *send != d.url {
		return fmt.Errorf("-send-for-good %s, and the directory is %s", *send, d.url)
	}
	d.isToBeWritten = true
	last, err := d.last(d.did)
	if err != nil {
		return err
	}
	end, err := d.read(2)
	if err != nil {
		return err
	}
	first, _ := d.read(0)
	switch {
	case last == nil:
		return fmt.Errorf("the directory doesn't know %s, so there is nothing to end", d.did)
	case reflect.DeepEqual(last, end):
		log.Printf("%s has ended already", d.did)
		return nil
	case reflect.DeepEqual(last, first):
		// The second was never sent, so the end that is ready doesn't fit yet. Ours is the only key.
		err = d.endAfter(last)
	default:
		// It comes after the second operation and before whatever somebody has added since, with the server's key: that is taken back with it. Nobody can take this
		// end back, as ours was the first key there.
		if err = d.post(end, steps[2]); errors.Is(err, errRefused) {
			log.Printf("%v. That is so if somebody has changed the DID more than 72 hours ago", err)
			if last["type"] == "plc_tombstone" {
				log.Printf("%s has ended already, by an entry that isn't ours", d.did)
				return nil
			}
			err = d.endAfter(last)
		}
	}
	if err != nil {
		return err
	}
	if status, _, err := d.request("GET", d.did, nil); err != nil || status != 404 && status != 410 {
		return fmt.Errorf("the directory has the end, but still answers for %s: %d %v", d.did, status, err)
	}
	fmt.Printf("%s has ended. Its log stays in the directory.\n", d.did)
	return nil
}

// endAfter ends the DID after an operation that isn't the one that our end was made for. Whoever has a key that stands before ours in it can take that back.
func (d *directoryAccount) endAfter(last operation) error {
	at := slices.Index(textsIn(last, "rotationKeys"), didKeyOf(&d.key.PublicKey))
	if at < 0 {
		return errors.New("our key isn't in the list any more, and it is too late to take that back: we can't end this DID")
	}
	prev, err := cidOf(last)
	if err != nil {
		return err
	}
	end, err := signed(operation{"type": "plc_tombstone", "prev": prev}, d.key)
	if err != nil {
		return err
	}
	if err := d.post(end, "an end after the directory's last operation"); err != nil {
		return err
	}
	if at > 0 {
		fmt.Printf("THIS END CAN BE UNDONE until %s: %d of the DID's keys stand before ours, and whoever has one of them can take it back until then. We can do nothing against that.\n",
			time.Now().Add(recovery).UTC().Format("2006-01-02 15:04 UTC"), at)
	}
	return nil
}

// public prints the did:key of a secret that the server has, for a list of keys that others can read.
func public(args []string) error {
	if len(args) != 1 {
		return errors.New("usage: public FILE")
	}
	text, err := os.ReadFile(args[0])
	if err != nil {
		return err
	}
	secret, err := hex.DecodeString(strings.TrimSpace(string(text)))
	if err != nil || len(secret) != 32 {
		return errors.New("that file has no key")
	}
	key, err := publicOf(new(big.Int).SetBytes(secret))
	if err == nil {
		fmt.Println(key)
	}
	return err
}
