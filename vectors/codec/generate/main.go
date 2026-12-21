// Writes ../*.txt: what other implementations make of varints, bases, DAG-CBOR and CAR files.
//
// Go's own library, mr-tron/base58, fxamacker/cbor and atmos make the bytes. Where two of them do the same thing, this
// fails unless they agree. Each file starts with a line that says what its lines are.
//
//	go run . ..
//
// It reads the reference's fixtures in $REFERENCE, a checkout of github.com/bluesky-social/atproto, by default beside this one.
package main

import (
	"bytes"
	"encoding/base32"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"log"
	"math"
	"math/rand/v2"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	fx "github.com/fxamacker/cbor/v2"
	"github.com/jcalabro/atmos/car"
	"github.com/jcalabro/atmos/cbor"
	"github.com/mr-tron/base58"
)

var random = rand.New(rand.NewPCG(1, 2))

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

func some(size int) []byte {
	it := make([]byte, size)
	for i := range it {
		it[i] = byte(random.Uint32())
	}
	return it
}

func main() {
	folder := os.Args[1]
	write := func(name, about string, lines []string) {
		text := "# " + about + "\n" + strings.Join(lines, "\n") + "\n"
		check(os.WriteFile(filepath.Join(folder, name), []byte(text), 0o644))
		fmt.Println(name, len(lines))
	}
	write("varints.txt", "a number and its varint, or `-` for what isn't one", varints())
	write("bases.txt", "bytes in hex, and then in base32, base64, base64url and base58", bases())
	write("values.txt", "DAG-CBOR in hex, and the value: n t f, i-5, s and b with hex, l with a CID, [..], {s..:..}", values())
	write("refused.txt", "why it isn't DAG-CBOR of the data model, whether atmos refuses it too, and the bytes in hex", refused())
	write("cars.txt", "a CAR file in hex, its roots, and its blocks as CID=content", cars())
	write("reference.txt", "the reference's data-model-fixtures.json: DAG-CBOR in hex, and its CID", referenceValues())
	write("reference-cars.txt", "the reference's car-file-fixtures.json, as in cars.txt", referenceCars())
	write("refused-cars.txt", "what is wrong with a CAR file, and the file in hex", refusedCars())
}

// ---- Varints and bases

func varints() (lines []string) {
	numbers := []uint64{0, 1}
	for bit := 1; bit < 63; bit++ {
		numbers = append(numbers, 1<<bit-1, 1<<bit, 1<<bit+1)
	}
	numbers = append(numbers, 1<<63-1)
	for range 200 {
		numbers = append(numbers, random.Uint64()>>(1+random.IntN(62)))
	}
	for _, n := range numbers {
		it := binary.AppendUvarint(nil, n)
		if !bytes.Equal(it, cbor.AppendUvarint(nil, n)) {
			log.Fatal("varint of ", n)
		}
		lines = append(lines, fmt.Sprintf("%d %x", n, it))
	}
	for _, bad := range []string{"", "80", "8000", "ff00", "818000", "ffffffffffffffffff01", "ffffffffffffffffffff", "808080808080808080"} {
		it, err := hex.DecodeString(bad)
		check(err)
		if n, _, err := cbor.ReadUvarintMinimal(it); err == nil && n < 1<<63 {
			log.Fatal("atmos reads ", bad)
		}
		lines = append(lines, "- "+bad)
	}
	return lines
}

func bases() (lines []string) {
	inputs := [][]byte{{}, {0}, {0, 0, 0}, {255}, {0, 1}, {0, 0, 255, 255}}
	for size := 1; size <= 80; size++ {
		inputs = append(inputs, some(size), append(make([]byte, size%5), some(size)...))
	}
	small := base32.NewEncoding("abcdefghijklmnopqrstuvwxyz234567").WithPadding(base32.NoPadding)
	for _, it := range inputs {
		lines = append(lines, fmt.Sprintf("x%x y%s y%s y%s y%s", it, small.EncodeToString(it),
			base64.RawStdEncoding.EncodeToString(it), base64.RawURLEncoding.EncodeToString(it), base58.Encode(it)))
	}
	return lines
}

// ---- Values

var texts = []string{"", "a", "b", "aa", "ab", "$type", "text", "createdAt", "app.bsky.feed.post", "é", "日本語", "🦋", "\x00",
	"\u007f", "\u0080", "\u07ff", "\u0800", "\ud7ff", "\ue000", "\uffff", "\U00010000", "\U0010ffff"}

func text() string {
	if random.IntN(3) == 0 {
		return texts[random.IntN(len(texts))]
	}
	var it strings.Builder
	for range random.IntN(40) {
		it.WriteByte(byte('a' + random.IntN(26)))
	}
	return it.String()
}

func link() cbor.CID {
	codec := cbor.CodecDagCBOR
	if random.IntN(3) == 0 {
		codec = cbor.CodecRaw
	}
	return cbor.ComputeCID(codec, some(8))
}

func value(depth int) any {
	kinds := 9
	if depth == 0 {
		kinds = 7
	}
	switch random.IntN(kinds) {
	case 0:
		return nil
	case 1:
		return random.IntN(2) == 0
	case 2, 3:
		return int64(random.Uint64()) >> random.IntN(64)
	case 4:
		return text()
	case 5:
		return some(random.IntN(50))
	case 6:
		return link()
	case 7:
		them := make([]any, random.IntN(6))
		for i := range them {
			them[i] = value(depth - 1)
		}
		return them
	default:
		them := map[string]any{}
		for range random.IntN(8) {
			them[text()] = value(depth - 1)
		}
		return them
	}
}

func keys(them map[string]any) []string {
	var keys []string
	for key := range them {
		keys = append(keys, key)
	}
	slices.SortFunc(keys, func(a, b string) int {
		if len(a) != len(b) {
			return len(a) - len(b)
		}
		return strings.Compare(a, b)
	})
	return keys
}

func notation(it any) string {
	switch it := it.(type) {
	case nil:
		return "n"
	case bool:
		return map[bool]string{true: "t", false: "f"}[it]
	case int64:
		return "i" + strconv.FormatInt(it, 10)
	case string:
		return "s" + hex.EncodeToString([]byte(it))
	case []byte:
		return "b" + hex.EncodeToString(it)
	case cbor.CID:
		return "l" + it.String()
	case []any:
		var parts []string
		for _, value := range it {
			parts = append(parts, notation(value))
		}
		return "[" + strings.Join(parts, ",") + "]"
	case map[string]any:
		var parts []string
		for _, key := range keys(it) {
			parts = append(parts, notation(key)+":"+notation(it[key]))
		}
		return "{" + strings.Join(parts, ",") + "}"
	}
	log.Fatalf("%T", it)
	return ""
}

// The same value for fxamacker, which writes tag 42 itself.
func tagged(it any) any {
	switch it := it.(type) {
	case cbor.CID:
		return fx.Tag{Number: 42, Content: append([]byte{0}, it.Bytes()...)}
	case []any:
		them := make([]any, len(it))
		for i := range it {
			them[i] = tagged(it[i])
		}
		return them
	case map[string]any:
		them := map[string]any{}
		for key := range it {
			them[key] = tagged(it[key])
		}
		return them
	}
	return it
}

var strict = func() fx.EncMode {
	mode, err := fx.EncOptions{Sort: fx.SortLengthFirst}.EncMode()
	check(err)
	return mode
}()

func encode(it any) []byte {
	one, err := cbor.Marshal(it)
	check(err)
	other, err := strict.Marshal(tagged(it))
	check(err)
	if !bytes.Equal(one, other) {
		log.Fatalf("atmos writes %x, and fxamacker %x", one, other)
	}
	return one
}

func values() (lines []string) {
	var them []any
	for _, n := range []int64{0, 1, 23, 24, 255, 256, 65535, 65536, 1<<32 - 1, 1 << 32, 1<<53 - 1, 1 << 53, math.MaxInt64} {
		them = append(them, n, -n, -n-1)
	}
	them = append(them, nil, true, false, int64(math.MinInt64), []any{}, map[string]any{}, []byte{}, link(), link())
	for _, it := range texts {
		them = append(them, it)
	}
	for _, size := range []int{23, 24, 255, 256, 65535, 65536} {
		them = append(them, strings.Repeat("x", size), some(size))
	}
	for _, size := range []int{23, 24, 255, 256, 1000} {
		list, entries := make([]any, size), map[string]any{}
		for i := range size {
			list[i] = int64(i)
			entries[strconv.Itoa(i)] = i%2 == 0
		}
		them = append(them, list, entries)
	}
	for range 1500 {
		them = append(them, value(random.IntN(6)))
	}
	for _, it := range them {
		lines = append(lines, fmt.Sprintf("%x %s", encode(it), notation(it)))
	}
	return lines
}

// ---- What isn't a value

func refused() (lines []string) {
	add := func(why string, it []byte) {
		_, err := cbor.Unmarshal(it)
		lines = append(lines, fmt.Sprintf("%s %v x%x", why, err != nil, it))
	}
	addHex := func(why string, them ...string) {
		for _, it := range them {
			decoded, err := hex.DecodeString(it)
			check(err)
			add(why, decoded)
		}
	}
	addHex("Ended", "", "18", "19", "1901", "1a000100", "1b0000000100", "38", "61", "6261", "41", "81", "8201", "a1", "a16161",
		"a2616101", "d8", "d82a", "d82a5825", "d82a582500", "d82a58250001711220")
	addHex("NotShortest", "1800", "1817", "190000", "1900ff", "1a00000000", "1a0000ffff", "1b0000000000000000", "1b00000000ffffffff",
		"3817", "3900ff", "3a0000ffff", "3b00000000ffffffff", "5800", "5817", "580161", "590000", "7800", "780161", "790001"+"61",
		"7a0000000161", "7b000000000000000161", "9800", "980101", "99000101", "9a0000000101", "9b000000000000000101",
		"b800", "b801616101", "b90001616101", "ba00000001616101", "bb0000000000000001616101")
	addHex("Unsupported",
		"1c", "1d", "1e", "1f", "3c", "3f", "5c", "5f", "5f4161ff", "7f", "7f6161ff", "9f", "9fff", "9f01ff", "bf", "bfff", "bf616101ff", "ff",
		// Floats of 16, 32 and 64 bits
		"f90000", "f93c00", "f97e00", "f97c00", "fa00000000", "fa47c35000", "fa7fc00000", "fb0000000000000000", "fb3ff0000000000000",
		"fb3ff199999999999a", "fb7ff8000000000000", "fb7ff0000000000000",
		// undefined, and other simple values
		"f7", "e0", "f3", "f8", "f800", "f814", "f820", "f8ff", "fc",
		// Tags
		"c001", "c11a514b67b0", "c249010000000000000000", "d7", "d8184101", "d9d9f7a0", "da0000002a5800", "d92a00")
	addHex("NotLink", "d82a01000000", "d82a40000000", "d82a41000000", "d82a61010000", "d82a5824"+strings.Repeat("00", 40), "d82a80"+strings.Repeat("00", 4))
	cid := link()
	raw := cid.Bytes()
	bad := func(at int, to byte) []byte {
		it := append([]byte{0xd8, 42, 0x58, 37, 0}, raw...)
		it[at] = to
		return it
	}
	add("NotLink", bad(4, 1))
	add("NotLink", bad(5, 0))
	add("NotLink", bad(5, 2))
	add("NotLink", bad(6, 0x70))
	add("NotLink", bad(6, 0xf1))
	add("NotLink", bad(7, 0x13))
	add("NotLink", bad(8, 31))
	add("NotLink", append([]byte{0xd8, 42, 0x58, 38, 0}, append(slices.Clone(raw), 0)...))
	add("NotLink", append([]byte{0xd8, 42, 0x58, 36}, raw...))
	add("NotLink", append([]byte{0xd8, 42, 0x58, 35, 0x12, 32}, raw[4:]...))
	add("NotLink", append([]byte{0xd8, 42, 0x59, 0, 37, 0}, raw...))
	add("NotLink", append([]byte{0xd8, 42, 0x78, 37, 0}, raw...))
	add("Ended", bad(4, 0)[:40])
	addHex("TooLarge", "1b8000000000000000", "1bffffffffffffffff", "3b8000000000000000", "3bffffffffffffffff")
	addHex("NotText", "61ff", "6180", "62c080", "62c328", "63e08080", "63eda080", "63edbfbf", "64f0808080", "64f4908080", "64f8888080", "61c3",
		"a161ff01", "a162c08001", "62c1bf", "64f09f98"+"61", "8161ff")
	addHex("KeyOrder", "a201010202", "a10101", "a1f601", "a1410101", "a1810101", "a2616201616101", "a2626161016162"+"01", "a2616101616101",
		"a3616101616201616201", "a2616101"+"60"+"01", "81a2616201616101", "a162"+"6161"+"a2616201616101", "a161"+"61"+"a2616101616101")
	addHex("Trailing", "0000", "f6f6", "a000", "8000", "6161"+"00", "d82a582500"+hex.EncodeToString(raw)+"00", "4100"+"ff")
	// Counts and sizes that the input has no room for
	addHex("Ended", "5affffffff", "5b7fffffffffffffff", "5bffffffffffffffff", "7affffffff", "7bffffffffffffffff", "9affffffff", "9b7fffffffffffffff",
		"9bffffffffffffffff", "baffffffff", "bb7fffffffffffffff", "bb8000000000000000", "bbffffffffffffffff", "9b0000000100000000"+"00",
		"bb0000000100000000"+"00", "83"+"0000", "a2"+"6161"+"00")
	deep := func(open string, count int, end string) {
		it, err := hex.DecodeString(strings.Repeat(open, count) + end)
		check(err)
		add("TooDeep", it)
	}
	deep("81", 261, "00")
	deep("81", 261, "80")
	deep("81", 260, "80")
	deep("81", 3000, "00")
	deep("a16161", 261, "00")
	deep("a16161", 3000, "00")
	// Every start of a value ends early
	for range 40 {
		it := encode(value(3))
		for size := range min(len(it), 60) {
			add("Ended", it[:size])
		}
	}
	return lines
}

// ---- CAR files

func cars() (lines []string) {
	add := func(file []byte, roots []cbor.CID, blocks []car.Block) {
		names := []string{}
		for _, root := range roots {
			names = append(names, root.String())
		}
		parts := []string{}
		for _, block := range blocks {
			parts = append(parts, fmt.Sprintf("%s=%x", block.CID.String(), block.Data))
		}
		lines = append(lines, fmt.Sprintf("%x [%s] [%s]", file, strings.Join(names, ","), strings.Join(parts, ",")))
	}
	for count := range 40 {
		roots := []cbor.CID{link()}
		for range count % 4 {
			roots = append(roots, link())
		}
		var blocks []car.Block
		for range count {
			content, codec := encode(value(3)), cbor.CodecDagCBOR
			if random.IntN(4) == 0 {
				content, codec = some(random.IntN(400)), cbor.CodecRaw
			}
			blocks = append(blocks, car.Block{CID: cbor.ComputeCID(codec, content), Data: content})
		}
		var file bytes.Buffer
		check(car.WriteAll(&file, roots, blocks))
		add(file.Bytes(), roots, blocks)
	}
	// 30 roots, whose count and size take two bytes each
	roots := []cbor.CID{}
	for range 30 {
		roots = append(roots, link())
	}
	var file bytes.Buffer
	check(car.WriteAll(&file, roots, nil))
	add(file.Bytes(), roots, nil)

	// atmos writes no file without a root, but getBlocks sends them.
	header, err := strict.Marshal(map[string]any{"version": 1, "roots": []any{}})
	check(err)
	content := encode(map[string]any{"a": int64(1)})
	block := car.Block{CID: cbor.ComputeCID(cbor.CodecDagCBOR, content), Data: content}
	rootless := frame(header)
	add(rootless, nil, nil)
	add(append(slices.Clone(rootless), frame(block.CID.Bytes(), content)...), nil, []car.Block{block})
	return lines
}

func fixtures(path string, them any) {
	reference := os.Getenv("REFERENCE")
	if reference == "" {
		reference = "../../../../atproto"
	}
	text, err := os.ReadFile(filepath.Join(reference, "packages", path))
	check(err)
	check(json.Unmarshal(text, them))
}

func plain(text string) []byte {
	it, err := base64.RawStdEncoding.DecodeString(text)
	check(err)
	return it
}

func referenceValues() (lines []string) {
	var them []struct {
		Cbor string `json:"cbor_base64"`
		Cid  string
	}
	fixtures("lex/lex-cbor/tests/data-model-fixtures.json", &them)
	for _, it := range them {
		lines = append(lines, fmt.Sprintf("%x %s", plain(it.Cbor), it.Cid))
	}
	return lines
}

func referenceCars() (lines []string) {
	var them []struct {
		Root   string
		Blocks []struct{ Cid, Bytes string }
		Car    string
	}
	fixtures("car/tests/car-file-fixtures.json", &them)
	for _, it := range them {
		parts := []string{}
		for _, block := range it.Blocks {
			parts = append(parts, fmt.Sprintf("%s=%x", block.Cid, plain(block.Bytes)))
		}
		lines = append(lines, fmt.Sprintf("%x [%s] [%s]", plain(it.Car), it.Root, strings.Join(parts, ",")))
	}
	return lines
}

func frame(parts ...[]byte) []byte {
	all := bytes.Join(parts, nil)
	return append(binary.AppendUvarint(nil, uint64(len(all))), all...)
}

func refusedCars() (lines []string) {
	add := func(why string, file []byte) { lines = append(lines, fmt.Sprintf("%s x%x", why, file)) }
	content := encode(map[string]any{"a": int64(1)})
	cid := cbor.ComputeCID(cbor.CodecDagCBOR, content)
	header := func(it any) []byte {
		bytes, err := strict.Marshal(tagged(it))
		check(err)
		return frame(bytes)
	}
	good := header(map[string]any{"version": 1, "roots": []any{cid}})
	block := frame(cid.Bytes(), content)
	whole := append(slices.Clone(good), block...)

	for size := range len(whole) {
		if size != len(good) {
			add("Size", whole[:size])
		}
	}
	add("Header", frame(nil))
	add("Header", header(nil))
	add("Header", header(map[string]any{}))
	add("Header", header(map[string]any{"version": 1}))
	add("Header", header(map[string]any{"roots": []any{cid}}))
	add("Header", header(map[string]any{"version": 2, "roots": []any{cid}}))
	add("Header", header(map[string]any{"version": "1", "roots": []any{cid}}))
	add("Header", header(map[string]any{"version": 1, "roots": cid}))
	add("Header", header(map[string]any{"version": 1, "roots": []any{int64(1)}}))
	add("Header", header(map[string]any{"version": 1, "roots": []any{cid}, "a": 1}))
	add("Header", frame([]byte("\xa2\x67version\x01\x65roots\x80")))
	add("Header", frame([]byte("\xa2\x65roots\x80\x67version\x01\x00")))
	add("Header", frame([]byte("\xa2\x65roots\x9a\xff\xff\xff\xff\x67version\x01")))
	add("Size", append([]byte{0x80, 0x00}, good...))
	add("Size", append(slices.Clone(good), 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, 0))
	add("Size", append(slices.Clone(good), 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1))
	add("Cid", append(slices.Clone(good), 0))
	add("Cid", append(slices.Clone(good), frame(cid.Bytes()[:35])...))
	other := cid.Bytes()
	other[1] = 0x70
	add("Cid", append(slices.Clone(good), frame(other, content)...))
	add("Cid", append(slices.Clone(good), frame(append([]byte{0x12, 32}, cid.Bytes()[4:]...), content)...))
	add("Digest", append(slices.Clone(good), frame(cid.Bytes(), content, []byte{0})...))
	add("Digest", append(slices.Clone(good), frame(cid.Bytes())...))
	other = cid.Bytes()
	other[35] ^= 1
	add("Digest", append(slices.Clone(good), frame(other, content)...))

	// The same for a raw block, and behind a good block of either kind
	raw := cbor.ComputeCID(cbor.CodecRaw, content)
	blob := frame(raw.Bytes(), content)
	other = raw.Bytes()
	other[4] ^= 0x80
	for _, bad := range [][]byte{
		frame(raw.Bytes(), content, []byte{0}),
		frame(raw.Bytes(), content[:len(content)-1]),
		frame(raw.Bytes()),
		frame(other, content),
	} {
		add("Digest", slices.Concat(good, bad))
		add("Digest", slices.Concat(good, blob, bad))
		add("Digest", slices.Concat(good, block, bad))
	}
	add("Digest", slices.Concat(good, blob, frame(cid.Bytes(), []byte{0xa0})))
	return lines
}
