package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/sha256"
	"encoding/base32"
	"encoding/base64"
	"errors"
	"fmt"
	"maps"
	"math/big"
	"slices"
	"strings"
	"time"
)

// ---- What is signed and hashed

// operation is an entry of the PLC directory, as JSON has it.
type operation = map[string]any

// dagCBOR appends the only form that a value may have there: the keys of a map by their length, and then by their bytes.
func dagCBOR(out []byte, value any) ([]byte, error) {
	head := func(major byte, n int) {
		switch major <<= 5; {
		case n < 24:
			out = append(out, major|byte(n))
		case n < 1<<8:
			out = append(out, major|24, byte(n))
		default:
			out = append(out, major|25, byte(n>>8), byte(n))
		}
	}
	var err error
	switch v := value.(type) {
	case nil:
		return append(out, 0xf6), nil
	case string:
		if len(v) >= 1<<16 {
			return nil, errors.New("a text is too long")
		}
		head(3, len(v))
		return append(out, v...), nil
	case []any:
		head(4, len(v))
		for _, one := range v {
			if out, err = dagCBOR(out, one); err != nil {
				return nil, err
			}
		}
		return out, nil
	case map[string]any:
		head(5, len(v))
		keys := slices.SortedFunc(maps.Keys(v), func(a, b string) int {
			if len(a) != len(b) {
				return len(a) - len(b)
			}
			return strings.Compare(a, b)
		})
		for _, key := range keys {
			if out, err = dagCBOR(out, key); err != nil {
				return nil, err
			}
			if out, err = dagCBOR(out, v[key]); err != nil {
				return nil, err
			}
		}
		return out, nil
	}
	return nil, fmt.Errorf("an operation can't have a %T", value)
}

var base32Lower = base32.NewEncoding("abcdefghijklmnopqrstuvwxyz234567").WithPadding(base32.NoPadding)

func cidOf(op operation) (string, error) {
	text, err := dagCBOR(nil, op)
	digest := sha256.Sum256(text)
	return "b" + base32Lower.EncodeToString(append([]byte{1, 0x71, 0x12, 32}, digest[:]...)), err
}

// didOf is the DID that this operation makes.
func didOf(op operation) (string, error) {
	text, err := dagCBOR(nil, op)
	digest := sha256.Sum256(text)
	return "did:plc:" + base32Lower.EncodeToString(digest[:])[:24], err
}

// ---- Keys. Those that sign here are of P-256. The server's own are of secp256k1, which Go doesn't have.

type curveK struct{ p, n, gx, gy *big.Int }

func hexadecimal(text string) *big.Int {
	n, ok := new(big.Int).SetString(text, 16)
	if !ok {
		panic(text)
	}
	return n
}

var k256 = curveK{
	hexadecimal("fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f"), hexadecimal("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141"),
	hexadecimal("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"), hexadecimal("483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8"),
}

// add of two points of y^2 = x^3 + 7. The one that is at infinity has no x.
func (c curveK) add(x1, y1, x2, y2 *big.Int) (x, y *big.Int) {
	switch {
	case x1 == nil:
		return x2, y2
	case x2 == nil:
		return x1, y1
	}
	slope := new(big.Int)
	if x1.Cmp(x2) == 0 {
		if new(big.Int).Mod(new(big.Int).Add(y1, y2), c.p).Sign() == 0 {
			return nil, nil
		}
		slope.Mul(big.NewInt(3), new(big.Int).Mul(x1, x1))
		slope.Mul(slope, new(big.Int).ModInverse(new(big.Int).Lsh(y1, 1), c.p))
	} else {
		slope.Sub(y2, y1)
		slope.Mul(slope, new(big.Int).ModInverse(new(big.Int).Mod(new(big.Int).Sub(x2, x1), c.p), c.p))
	}
	x = new(big.Int).Mul(slope, slope)
	x.Mod(x.Sub(x.Sub(x, x1), x2), c.p)
	y = new(big.Int).Sub(x1, x)
	y.Mod(y.Sub(y.Mul(y, slope), y1), c.p)
	return x, y
}

// times: k times a point. How long that takes says something about k, so it is for what is public, and for one key of ours in a container that nobody watches.
func (c curveK) times(k, x, y *big.Int) (rx, ry *big.Int) {
	for i := k.BitLen() - 1; i >= 0; i-- {
		rx, ry = c.add(rx, ry, rx, ry)
		if k.Bit(i) == 1 {
			rx, ry = c.add(rx, ry, x, y)
		}
	}
	return rx, ry
}

func (c curveK) verify(x, y *big.Int, digest []byte, r, s *big.Int) bool {
	w := new(big.Int).ModInverse(s, c.n)
	u, v := new(big.Int).Mul(new(big.Int).SetBytes(digest), w), new(big.Int).Mul(r, w)
	x1, y1 := c.times(u.Mod(u, c.n), c.gx, c.gy)
	x2, y2 := c.times(v.Mod(v, c.n), x, y)
	sum, _ := c.add(x1, y1, x2, y2)
	return sum != nil && new(big.Int).Mod(sum, c.n).Cmp(r) == 0
}

const didKey = "did:key:z"

var ofP256, ofK256 = []byte{0x80, 0x24}, []byte{0xe7, 0x01}

func compressed(x, y *big.Int) []byte {
	out := make([]byte, 33)
	out[0] = 2 + byte(y.Bit(0))
	x.FillBytes(out[1:])
	return out
}

func didKeyOf(key *ecdsa.PublicKey) string {
	return didKey + base58(append(slices.Clone(ofP256), compressed(key.X, key.Y)...))
}

// publicOf is the did:key of a secp256k1 key, such as the server's rotation key.
func publicOf(secret *big.Int) (string, error) {
	if secret.Sign() == 0 || secret.Cmp(k256.n) >= 0 {
		return "", errors.New("that is no key")
	}
	return didKey + base58(append(slices.Clone(ofK256), compressed(k256.times(secret, k256.gx, k256.gy))...)), nil
}

// verifier reads a did:key of one of the two curves that may sign an operation.
func verifier(key string) (func(digest []byte, r, s *big.Int) bool, *big.Int, error) {
	bad := fmt.Errorf("%s is no key that can sign an operation", key)
	text, ok := strings.CutPrefix(key, didKey)
	raw, err := fromBase58(text)
	if !ok || err != nil || len(raw) != 35 {
		return nil, nil, bad
	}
	switch {
	case bytes.HasPrefix(raw, ofP256):
		curve := elliptic.P256()
		x, y := elliptic.UnmarshalCompressed(curve, raw[2:])
		if x == nil {
			return nil, nil, bad
		}
		return func(digest []byte, r, s *big.Int) bool {
			return ecdsa.Verify(&ecdsa.PublicKey{Curve: curve, X: x, Y: y}, digest, r, s)
		}, curve.Params().N, nil
	case bytes.HasPrefix(raw, ofK256) && (raw[2] == 2 || raw[2] == 3):
		x := new(big.Int).SetBytes(raw[3:])
		y := new(big.Int).Exp(x, big.NewInt(3), k256.p)
		if y = y.ModSqrt(y.Add(y, big.NewInt(7)), k256.p); x.Cmp(k256.p) >= 0 || y == nil {
			return nil, nil, bad
		}
		if y.Bit(0) != uint(raw[2]&1) {
			y.Sub(k256.p, y)
		}
		return func(digest []byte, r, s *big.Int) bool { return k256.verify(x, y, digest, r, s) }, k256.n, nil
	}
	return nil, nil, bad
}

const letters58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

func fromBase58(text string) ([]byte, error) {
	n, zeros := new(big.Int), len(text)-len(strings.TrimLeft(text, letters58[:1]))
	for _, letter := range []byte(text) {
		digit := strings.IndexByte(letters58, letter)
		if digit < 0 {
			return nil, errors.New("not base58")
		}
		n.Add(n.Mul(n, big.NewInt(58)), big.NewInt(int64(digit)))
	}
	return append(make([]byte, zeros), n.Bytes()...), nil
}

// ---- The directory's rules, as its own library and server have them (github.com/did-method-plc/did-method-plc, packages/lib/src and packages/server/src/constraints.ts,
// 9137bfe). The logs in testdata are theirs.

// signed returns the operation with a signature. The directory takes only the smaller of the two s that are valid.
func signed(op operation, key *ecdsa.PrivateKey) (operation, error) {
	op = maps.Clone(op)
	delete(op, "sig")
	text, err := dagCBOR(nil, op)
	if err != nil {
		return nil, err
	}
	signature, err := signature64(key, text)
	op["sig"] = base64.RawURLEncoding.EncodeToString(signature)
	return op, err
}

// signer says which of these keys has signed it.
func signer(op operation, keys []string) (string, error) {
	text, _ := op["sig"].(string)
	raw, err := base64.RawURLEncoding.Strict().DecodeString(text)
	if err != nil || len(raw) != 64 || len(text) != 86 {
		return "", errors.New("its signature isn't 64 bytes in base64url")
	}
	r, s := new(big.Int).SetBytes(raw[:32]), new(big.Int).SetBytes(raw[32:])
	op = maps.Clone(op)
	delete(op, "sig")
	data, err := dagCBOR(nil, op)
	if err != nil {
		return "", err
	}
	digest := sha256.Sum256(data)
	for _, key := range keys {
		verify, order, err := verifier(key)
		if err != nil {
			return "", err
		}
		if r.Sign() > 0 && r.Cmp(order) < 0 && s.Sign() > 0 && s.Cmp(new(big.Int).Rsh(order, 1)) <= 0 && verify(digest[:], r, s) {
			return key, nil
		}
	}
	return "", errors.New("none of the keys that may do so has signed it")
}

func members(op operation, names ...string) error {
	if got := slices.Sorted(maps.Keys(op)); !slices.Equal(got, slices.Sorted(slices.Values(names))) {
		return fmt.Errorf("it has %v, and not %v", got, names)
	}
	return nil
}

// textsIn reads a list of texts. checkForm has seen that it is one.
func textsIn(op operation, name string) (all []string) {
	list, _ := op[name].([]any)
	for _, one := range list {
		text, _ := one.(string)
		all = append(all, text)
	}
	return all
}

// checkForm: whether the directory takes an operation that looks like this.
func checkForm(op operation) error {
	text, err := dagCBOR(nil, op)
	if err != nil {
		return err
	}
	if len(text) > 4000 {
		return errors.New("it is longer than 4,000 bytes")
	}
	if _, ok := op["sig"].(string); !ok {
		return errors.New("it isn't signed")
	}
	if op["type"] == "plc_tombstone" {
		if _, ok := op["prev"].(string); !ok {
			return errors.New("it doesn't say what it follows")
		}
		return members(op, "type", "prev", "sig")
	}
	if op["type"] != "plc_operation" {
		return fmt.Errorf("its type is %v", op["type"])
	}
	if err := members(op, "type", "rotationKeys", "verificationMethods", "alsoKnownAs", "services", "prev", "sig"); err != nil {
		return err
	}
	if _, ok := op["prev"].(string); !ok && op["prev"] != nil {
		return errors.New("prev is no text")
	}
	for name, longest := range map[string]int{"alsoKnownAs": 258, "rotationKeys": 256} {
		list, ok := op[name].([]any)
		if !ok || len(list) > 10 {
			return fmt.Errorf("%s isn't a list of ten at most", name)
		}
		for _, one := range list {
			if text, ok := one.(string); !ok || len(text) > longest {
				return fmt.Errorf("%s has something else than texts of %d letters at most", name, longest)
			}
		}
	}
	if names := textsIn(op, "alsoKnownAs"); len(slices.Compact(slices.Sorted(slices.Values(names)))) != len(names) {
		return errors.New("a name is there twice")
	}
	for _, key := range textsIn(op, "rotationKeys") {
		if _, _, err := verifier(key); err != nil {
			return err
		}
	}
	services, ok := op["services"].(map[string]any)
	if !ok || len(services) > 10 {
		return errors.New("services isn't a map of ten at most")
	}
	for id, one := range services {
		service, _ := one.(map[string]any)
		kind, isKind := service["type"].(string)
		place, isPlace := service["endpoint"].(string)
		if len(id) > 32 || !isKind || !isPlace || len(service) != 2 || len(kind) > 256 || len(place) > 512 {
			return fmt.Errorf("the service %q", id)
		}
	}
	methods, ok := op["verificationMethods"].(map[string]any)
	if !ok || len(methods) > 10 {
		return errors.New("verificationMethods isn't a map of ten at most")
	}
	for id, one := range methods {
		key, _ := one.(string)
		raw, isKey := strings.CutPrefix(key, didKey)
		if _, err := fromBase58(raw); len(id) > 32 || !isKey || len(key) > 256 || raw == "" || err != nil {
			return fmt.Errorf("the key %q", id)
		}
	}
	return nil
}

// entry is an operation in the directory's log.
type entry struct {
	DID       string
	Operation operation
	CID       string
	Nullified bool
	CreatedAt time.Time
}

// recovery: for so long a key can take back what one after it in the list has done.
const recovery = 72 * time.Hour

// follow puts an operation after a log, if the directory would, and marks what that takes back.
func follow(did string, before []entry, op operation, now time.Time) ([]entry, error) {
	if err := checkForm(op); err != nil {
		return nil, err
	}
	cid, err := cidOf(op)
	if err != nil {
		return nil, err
	}
	next := entry{did, op, cid, false, now}
	if len(before) == 0 {
		if own, _ := didOf(op); own != did || op["prev"] != nil || op["type"] != "plc_operation" {
			return nil, fmt.Errorf("it doesn't make %s", did)
		}
		_, err := signer(op, textsIn(op, "rotationKeys"))
		return []entry{next}, err
	}
	var valid []int
	for i, one := range before {
		if !one.Nullified {
			valid = append(valid, i)
		}
	}
	at := slices.IndexFunc(valid, func(i int) bool { return before[i].CID == op["prev"] })
	if at < 0 || before[valid[at]].Operation["type"] == "plc_tombstone" {
		return nil, errors.New("there is nothing that it can follow")
	}
	keys, after := textsIn(before[valid[at]].Operation, "rotationKeys"), slices.Clone(before)
	if undone := valid[at+1:]; len(undone) > 0 {
		// Only a key that stands before the one that signed the first of these can take them back.
		first := before[undone[0]]
		other, err := signer(first.Operation, keys)
		if err != nil {
			return nil, err
		}
		keys = keys[:slices.Index(keys, other)]
		if now.Sub(first.CreatedAt) > recovery {
			return nil, errors.New("it is too late to take back what came after that")
		}
		if !now.After(before[valid[len(valid)-1]].CreatedAt) {
			return nil, errors.New("it isn't later than the one before it")
		}
		for _, i := range undone {
			after[i].Nullified = true
		}
	}
	_, err = signer(op, keys)
	return append(after, next), err
}
