package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"encoding/json"
	"math/big"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// The logs that the PLC directory's own implementations are tested with: each is taken, or refused, as they say, and each operation has the CID that they say.
func TestLogs(t *testing.T) {
	for kind, wanted := range map[string]int{"valid": 10, "invalid": 10} {
		files, _ := filepath.Glob("testdata/audit_log/" + kind + "/*.json")
		if len(files) != wanted {
			t.Fatalf("%d logs in %s", len(files), kind)
		}
		for _, file := range files {
			text, err := os.ReadFile(file)
			var all, seen []entry
			if err == nil {
				err = json.Unmarshal(text, &all)
			}
			if err != nil {
				t.Fatal(file, err)
			}
			for _, one := range all {
				if one.Operation["type"] == "create" {
					// The first form, which nobody makes any more. We make none and follow none.
					seen = append(seen, entry{one.DID, operation{"type": "plc_operation", "rotationKeys": []any{one.Operation["recoveryKey"], one.Operation["signingKey"]}}, one.CID, false, one.CreatedAt})
					continue
				}
				if seen, err = follow(one.DID, seen, one.Operation, one.CreatedAt); err != nil {
					break
				}
			}
			for i, one := range all {
				if err == nil && (seen[i].CID != one.CID || seen[i].Nullified != one.Nullified) {
					t.Errorf("%s: operation %d is %s, %t, and not %s, %t", file, i, seen[i].CID, seen[i].Nullified, one.CID, one.Nullified)
				}
			}
			if (err == nil) != (kind == "valid") {
				t.Errorf("%s: %v", file, err)
			}
			t.Log(filepath.Base(file), err)
		}
	}
}

// Public keys of secp256k1 whose secrets are known: 1, 2 and the order less 1, as in SEC 2 and Bitcoin's own vectors, and what no key can be.
func TestPublicOf(t *testing.T) {
	last := new(big.Int).Sub(k256.n, big.NewInt(1))
	for _, c := range []struct {
		secret *big.Int
		x      string
	}{
		{big.NewInt(1), "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"}, {last, "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"},
		{big.NewInt(2), "c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5"}, {big.NewInt(3), "f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9"},
	} {
		key, err := publicOf(c.secret)
		if err != nil {
			t.Fatal(err)
		}
		raw, err := fromBase58(key[len(didKey):])
		if err != nil || new(big.Int).SetBytes(raw[3:]).Cmp(hexadecimal(c.x)) != 0 || base58(raw) != key[len(didKey):] {
			t.Errorf("%v: %s", c.secret, key)
		}
		if _, _, err := verifier(key); err != nil {
			t.Error(err)
		}
	}
	for _, secret := range []*big.Int{new(big.Int), k256.n} {
		if key, err := publicOf(secret); err == nil {
			t.Errorf("%v is %s", secret, key)
		}
	}
}

// What the directory's server refuses beside signatures and order (constraints.ts).
func TestCheckForm(t *testing.T) {
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	fresh := func() operation {
		return operation{"type": "plc_operation", "rotationKeys": []any{didKeyOf(&key.PublicKey)}, "verificationMethods": map[string]any{"atproto": didKeyOf(&key.PublicKey)},
			"alsoKnownAs": []any{"at://alice.example.com"}, "services": map[string]any{"atproto_pds": map[string]any{"type": "AtprotoPersonalDataServer", "endpoint": "https://pds.example.com"}}, "prev": nil}
	}
	long := func(n int) string { return string(make([]byte, n)) }
	for what, change := range map[string]func(operation){
		"":                     func(operation) {},
		"another type":         func(o operation) { o["type"] = "create" },
		"one member more":      func(o operation) { o["note"] = "x" },
		"one member less":      func(o operation) { delete(o, "prev") },
		"no list":              func(o operation) { o["alsoKnownAs"] = "at://alice.example.com" },
		"a name twice":         func(o operation) { o["alsoKnownAs"] = []any{"at://a.example.com", "at://a.example.com"} },
		"a long name":          func(o operation) { o["alsoKnownAs"] = []any{long(259)} },
		"eleven names":         func(o operation) { o["alsoKnownAs"] = []any{"1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"} },
		"no key":               func(o operation) { o["rotationKeys"] = []any{"did:key:zabc"} },
		"a key that is a text": func(o operation) { o["rotationKeys"] = []any{"at://alice.example.com"} },
		"a service's long URL": func(o operation) {
			o["services"] = map[string]any{"a": map[string]any{"type": "x", "endpoint": long(513)}}
		},
		"a service's member": func(o operation) {
			o["services"] = map[string]any{"a": map[string]any{"type": "x", "endpoint": "y", "z": "z"}}
		},
		"a long ID":   func(o operation) { o["verificationMethods"] = map[string]any{long(33): didKeyOf(&key.PublicKey)} },
		"no such key": func(o operation) { o["verificationMethods"] = map[string]any{"atproto": "z0OIl"} },
		"a number":    func(o operation) { o["prev"] = 1.0 },
		"too much": func(o operation) {
			o["alsoKnownAs"] = []any{long(250) + "1", long(250) + "2"}
			o["services"] = map[string]any{"a": map[string]any{"type": long(256), "endpoint": long(512)}, "b": map[string]any{"type": long(256), "endpoint": long(512)}, "c": map[string]any{"type": long(256), "endpoint": long(512)}, "d": map[string]any{"type": long(256), "endpoint": long(512)}, "e": map[string]any{"type": long(256), "endpoint": long(512)}}
		},
	} {
		op := fresh()
		change(op)
		made, err := signed(op, key)
		if err == nil {
			err = checkForm(made)
		}
		if (err == nil) != (what == "") {
			t.Errorf("%q: %v", what, err)
		}
	}
	// A signature is good for this operation, by this key.
	op, _ := signed(fresh(), key)
	did, _ := didOf(op)
	log, err := follow(did, nil, op, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	other, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	for by, want := range map[*ecdsa.PrivateKey]bool{key: true, other: false} {
		end, _ := signed(operation{"type": "plc_tombstone", "prev": log[0].CID}, by)
		if _, err := follow(did, log, end, time.Now().Add(time.Second)); (err == nil) != want {
			t.Errorf("signed by our key: %t, %v", want, err)
		}
	}
}
