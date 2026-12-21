// Makes test vectors for crates/hash, curve and password with Go's own implementations, and checks what our code signed.
//
//	go run . hash    > ../hash.txt
//	go run . signed  > ../signed-by-go.txt
//	go run . scrypt  > ../scrypt.txt
//	go run . table k256 > ../../../crates/curve/src/k256/table.rt    and p256
//	go run . check   < what our side signed    prints how many Go accepts, and fails on any that it doesn't
//
// Random inputs come from a fixed seed, so a file can be made again. Go's K-256 signatures are not deterministic, though.
package main

import (
	"bufio"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/hmac"
	"crypto/pbkdf2"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"math/big"
	"math/rand/v2"
	"os"
	"strings"

	atmos "github.com/jcalabro/atmos/crypto"
	"gitlab.com/yawning/secp256k1-voi/secec"
	"golang.org/x/crypto/scrypt"
)

var random = rand.NewChaCha8(sha256.Sum256([]byte("diamondback")))

func some(n int) []byte {
	out := make([]byte, n)
	random.Read(out)
	return out
}

func text(bytes []byte) string {
	if len(bytes) == 0 {
		return "-"
	}
	return hex.EncodeToString(bytes)
}

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func hashes() {
	fmt.Println("# Go's crypto/sha256, sha1, hmac and pbkdf2, and RFC 4231's keys and messages. From gen/main.go hash")
	for n := 0; n <= 260; n++ {
		message := some(n)
		a, b := sha256.Sum256(message), sha1.Sum(message)
		fmt.Println("sha256", text(message), text(a[:]))
		fmt.Println("sha1", text(message), text(b[:]))
	}
	// FIPS 180-4's examples, as NIST publishes them.
	for _, message := range []string{"abc", "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"} {
		a, b := sha256.Sum256([]byte(message)), sha1.Sum([]byte(message))
		fmt.Println("sha256", text([]byte(message)), text(a[:]))
		fmt.Println("sha1", text([]byte(message)), text(b[:]))
	}
	for range 40 {
		message := some(1000 + int(random.Uint64()%9000))
		a := sha256.Sum256(message)
		fmt.Println("sha256", text(message), text(a[:]))
	}
	mac := func(kind string, key, message []byte, size int) {
		h := hmac.New(sha256.New, key)
		h.Write(message)
		fmt.Println(kind, text(key), text(message), text(h.Sum(nil)[:size]))
	}
	repeat := func(b byte, n int) []byte { return []byte(strings.Repeat(string([]byte{b}), n)) }
	counting := must(hex.DecodeString("0102030405060708090a0b0c0d0e0f10111213141516171819"))
	mac("hmac", repeat(0x0b, 20), []byte("Hi There"), 32)
	mac("hmac", []byte("Jefe"), []byte("what do ya want for nothing?"), 32)
	mac("hmac", repeat(0xaa, 20), repeat(0xdd, 50), 32)
	mac("hmac", counting, repeat(0xcd, 50), 32)
	mac("hmac16", repeat(0x0c, 20), []byte("Test With Truncation"), 16)
	mac("hmac", repeat(0xaa, 131), []byte("Test Using Larger Than Block-Size Key - Hash Key First"), 32)
	mac("hmac", repeat(0xaa, 131), []byte("This is a test using a larger than block-size key and a larger than block-size data. "+
		"The key needs to be hashed before being used by the HMAC algorithm."), 32)
	for n := range 300 {
		mac("hmac", some(n%140), some(int(random.Uint64()%300)), 32)
	}
	for n := range 60 {
		password, salt, rounds, size := some(n), some(n*3%77), 1+n*n%50, 1+n*7%130
		out := must(pbkdf2.Key(sha256.New, string(password), salt, rounds, size))
		fmt.Println("pbkdf2", text(password), text(salt), rounds, text(out))
	}
	// Over 255 blocks of output, so that their number needs its second byte.
	fmt.Println("pbkdf2", text([]byte("p")), text([]byte("s")), 1, text(must(pbkdf2.Key(sha256.New, "p", []byte("s"), 1, 9605))))
	// A message of zeros whose length in bits needs more than 32.
	zeros := make([]byte, 1<<29+57)
	a, b := sha256.Sum256(zeros), sha1.Sum(zeros)
	fmt.Println("zeros", len(zeros), text(a[:]), text(b[:]))
}

func scrypts() {
	fmt.Println("# golang.org/x/crypto/scrypt: password salt N r p output. The first four are RFC 7914's. From gen/main.go scrypt")
	line := func(password, salt []byte, n, r, p, size int) {
		fmt.Println(text(password), text(salt), n, r, p, text(must(scrypt.Key(password, salt, n, r, p, size))))
	}
	line(nil, nil, 16, 1, 1, 64)
	line([]byte("password"), []byte("NaCl"), 1024, 8, 16, 64)
	line([]byte("pleaseletmein"), []byte("SodiumChloride"), 16384, 8, 1, 64)
	line([]byte("pleaseletmein"), []byte("SodiumChloride"), 1048576, 8, 1, 64)
	for n := range 40 {
		line(some(n), some(n*5%40), 2<<(n%9), 1+n%9, 1+n%4, 1+n*11%150)
	}
}

func signed() {
	fmt.Println("# Signed by atmos/crypto, low-S. curve secret message signature public did:key. From gen/main.go signed")
	for range 2500 {
		for _, curve := range []string{"k256", "p256"} {
			var key atmos.PrivateKey
			if curve == "k256" {
				key = must(atmos.ParsePrivateK256(some(32)))
			} else {
				key = must(atmos.ParsePrivateP256(some(32)))
			}
			message := some(int(random.Uint64() % 80))
			signature := must(key.HashAndSign(message))
			public := key.PublicKey()
			if err := public.HashAndVerify(message, signature); err != nil {
				panic(err)
			}
			fmt.Println(curve, text(secret(key)), text(message), text(signature), text(public.Bytes()), public.DIDKey())
		}
	}
}

func secret(key atmos.PrivateKey) []byte { return key.(interface{ Bytes() []byte }).Bytes() }

// Lines of "curve secret message signature public did:key", which our code made. Each has to verify here, and where Go has a
// deterministic RFC 6979 of its own, for P-256, to be the same as its signature once that has a low S.
func check() {
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(nil, 1<<20)
	counts := map[string]int{}
	for in.Scan() {
		words := strings.Split(in.Text(), " ")
		at := func(i int) []byte {
			if words[i] == "-" {
				return nil
			}
			return must(hex.DecodeString(words[i]))
		}
		var public atmos.PublicKey
		var key atmos.PrivateKey
		if words[0] == "k256" {
			public, key = must(atmos.ParsePublicBytesK256(at(4))), must(atmos.ParsePrivateK256(at(1)))
			// The same library by another door, given the digest.
			digest := sha256.Sum256(at(2))
			again := must(secec.NewPrivateKey(at(1)))
			strict := &secec.ECDSAOptions{Hash: crypto.SHA256, Encoding: secec.EncodingCompact, RejectMalleable: true}
			if !again.PublicKey().Verify(digest[:], at(3), strict) {
				panic("refused: " + in.Text())
			}
		} else {
			public, key = must(atmos.ParsePublicBytesP256(at(4))), must(atmos.ParsePrivateP256(at(1)))
			digest := sha256.Sum256(at(2))
			raw := must(ecdsa.ParseRawPrivateKey(elliptic.P256(), at(1)))
			der := must(raw.Sign(nil, digest[:], crypto.SHA256))
			if low(der) != text(at(3)) {
				panic("not Go's deterministic signature: " + in.Text())
			}
			counts["p256 the same as Go's RFC 6979"]++
		}
		if err := public.HashAndVerify(at(2), at(3)); err != nil {
			panic(err.Error() + ": " + in.Text())
		}
		if public.DIDKey() != words[5] || !key.PublicKey().Equal(public) {
			panic("another public key: " + in.Text())
		}
		counts[words[0]+" verified"]++
	}
	fmt.Println(counts)
	if len(counts) != 3 {
		panic("nothing to check")
	}
}

// A DER signature as r and s, with a low s.
func low(der []byte) string {
	r := new(big.Int).SetBytes(der[4 : 4+der[3]])
	rest := der[4+der[3]:]
	s := new(big.Int).SetBytes(rest[2 : 2+rest[1]])
	n := elliptic.P256().Params().N
	if new(big.Int).Lsh(s, 1).Cmp(n) > 0 {
		s.Sub(n, s)
	}
	return text(append(r.FillBytes(make([]byte, 32)), s.FillBytes(make([]byte, 32))...))
}

// The tables of crates/curve: row i has 1 to 8 times 256 ^ i times the base point. K-256's coordinates are plain, and P-256's
// are in Montgomery form.
func table() {
	hex := func(text string) *big.Int { n, _ := new(big.Int).SetString(text, 16); return n }
	var p, x, y *big.Int
	var a, scale int64
	if os.Args[2] == "k256" {
		p = hex("fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f")
		x = hex("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
		y = hex("483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8")
		a, scale = 0, 0
	} else {
		p = hex("ffffffff00000001000000000000000000000000ffffffffffffffffffffffff")
		x = hex("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296")
		y = hex("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5")
		a, scale = -3, 256
	}
	type point struct{ x, y *big.Int }
	// The chord or the tangent, by the schoolbook. No point here is at infinity, nor opposite to the other.
	sum := func(one, two point) point {
		above, below := new(big.Int).Sub(two.y, one.y), new(big.Int).Sub(two.x, one.x)
		if one.x.Cmp(two.x) == 0 {
			above.Mul(one.x, one.x).Mul(above, big.NewInt(3)).Add(above, big.NewInt(a))
			below.Lsh(one.y, 1)
		}
		slope := above.Mul(above, below.ModInverse(below.Mod(below, p), p))
		x := new(big.Int).Mul(slope, slope)
		x.Sub(x, one.x).Sub(x, two.x).Mod(x, p)
		y := new(big.Int).Sub(one.x, x)
		y.Mul(y, slope).Sub(y, one.y).Mod(y, p)
		return point{x, y}
	}
	limbs := func(n *big.Int) string {
		n = new(big.Int).Lsh(n, uint(scale))
		n.Mod(n, p)
		out := make([]string, 4)
		for i := range out {
			limb := new(big.Int).And(new(big.Int).Rsh(n, uint(64*i)), new(big.Int).SetUint64(1<<64-1))
			out[i] = fmt.Sprintf("0x%016x", limb)
		}
		return "[" + strings.Join(out, ", ") + "]"
	}
	fmt.Printf("//! Multiples of the base point. Made by vectors/crypto/gen/main.go table %s, with math/big and the schoolbook formulas.\n\n", os.Args[2])
	fmt.Print("use crate::group::Affine;\n\n/// Row i has 1 to 8 times 256 ^ i times the base point")
	if scale != 0 {
		fmt.Print(", in Montgomery form")
	}
	fmt.Print(".\npub(super) static TABLE: [[Affine; 8]; 32] = [\n")
	base := point{x, y}
	for range 32 {
		fmt.Println("    [")
		entry := base
		for i := range 8 {
			if i > 0 {
				entry = sum(entry, base)
			}
			fmt.Printf("        Affine {\n            x: %s,\n            y: %s,\n        },\n", limbs(entry.x), limbs(entry.y))
		}
		fmt.Println("    ],")
		for range 8 {
			base = sum(base, base)
		}
	}
	fmt.Println("];")
}

func main() {
	map[string]func(){"hash": hashes, "signed": signed, "scrypt": scrypts, "check": check, "table": table}[os.Args[1]]()
}
