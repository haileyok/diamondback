// Pairs of CBOR and JSON written by atmos, a third implementation.
//
//	cbor CASES [CAR] > cbor-atmos.tsv
//
// The values are built as Go values, so neither text was read from the other. With a CAR
// it adds the file's records, as atmos decodes them.
package main

import (
	"bufio"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"math/rand/v2"
	"os"
	"sort"
	"strconv"
	"strings"

	"github.com/jcalabro/atmos/car"
	"github.com/jcalabro/atmos/cbor"
)

// writeJSON writes what JSON.stringify gives for the JavaScript value: index keys first, then the others in order.
func writeJSON(out *strings.Builder, value any) {
	switch value := value.(type) {
	case nil:
		out.WriteString("null")
	case bool:
		out.WriteString(strconv.FormatBool(value))
	case int64:
		out.WriteString(strconv.FormatInt(value, 10))
	case string:
		writeText(out, value)
	case []byte:
		out.WriteString(`{"$bytes":"` + base64.RawStdEncoding.EncodeToString(value) + `"}`)
	case cbor.CID:
		out.WriteString(`{"$link":"` + value.String() + `"}`)
	case []any:
		out.WriteByte('[')
		for i, item := range value {
			if i > 0 {
				out.WriteByte(',')
			}
			writeJSON(out, item)
		}
		out.WriteByte(']')
	case map[string]any:
		keys := make([]string, 0, len(value))
		for key := range value {
			keys = append(keys, key)
		}
		sort.Slice(keys, func(i, j int) bool {
			a, isA := index(keys[i])
			b, isB := index(keys[j])
			if isA || isB {
				return isA && (!isB || a < b)
			}
			if len(keys[i]) != len(keys[j]) {
				return len(keys[i]) < len(keys[j])
			}
			return keys[i] < keys[j]
		})
		out.WriteByte('{')
		for i, key := range keys {
			if i > 0 {
				out.WriteByte(',')
			}
			writeText(out, key)
			out.WriteByte(':')
			writeJSON(out, value[key])
		}
		out.WriteByte('}')
	default:
		panic(fmt.Sprintf("%T", value))
	}
}

func index(key string) (uint64, bool) {
	n, err := strconv.ParseUint(key, 10, 32)
	return n, err == nil && n < 1<<32-1 && strconv.FormatUint(n, 10) == key
}

// writeText uses encoding/json, which escapes U+2028 and U+2029 where JSON.stringify doesn't.
func writeText(out *strings.Builder, text string) {
	var line strings.Builder
	encoder := json.NewEncoder(&line)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(text); err != nil {
		panic(err)
	}
	quoted := strings.TrimSuffix(line.String(), "\n")
	for at := 0; at < len(quoted); at++ {
		if quoted[at] != '\\' {
			out.WriteByte(quoted[at])
			continue
		}
		if strings.HasPrefix(quoted[at:], `\u2028`) || strings.HasPrefix(quoted[at:], `\u2029`) {
			out.WriteString("\u2028"[:2] + string([]byte{"\u2028"[2] + quoted[at+5] - '8'}))
			at += 5
			continue
		}
		out.WriteString(quoted[at : at+2])
		at++
	}
}

var random = rand.New(rand.NewPCG(1, 2))

func pick[T any](from ...T) T { return from[random.IntN(len(from))] }

func text() string {
	pieces := []string{"a", "b", "text", "$type", " ", "\"", "\\", "/", "\n", "\t", "\b", "\f", "\r", "\x00", "\x1f", "\x7f",
		"é", "ÿ", "€", "\u2028", "\u2029", "\uffff", "\ufffd", "🦋", "👨‍👩‍👧", "0", "1", "12", "-", "<", "&"}
	var out strings.Builder
	for range random.IntN(6) {
		out.WriteString(pieces[random.IntN(len(pieces))])
	}
	if random.IntN(20) == 0 {
		return out.String() + strings.Repeat("long ", random.IntN(200))
	}
	return out.String()
}

func integer() int64 {
	edges := []int64{0, 1, 23, 24, 255, 256, 65535, 65536, 1<<32 - 1, 1 << 32, 1<<53 - 1}
	switch random.IntN(3) {
	case 0:
		return pick(edges...)
	case 1:
		return -pick(edges...)
	}
	return random.Int64N(1<<53) >> random.IntN(53) * pick[int64](1, -1)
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
		return integer()
	case 4:
		return text()
	case 5:
		bytes := make([]byte, random.IntN(40))
		for i := range bytes {
			bytes[i] = byte(random.Uint32())
		}
		return bytes
	case 6:
		return cbor.ComputeCID(pick(uint64(cbor.CodecRaw), uint64(cbor.CodecDagCBOR)), []byte(text()))
	case 7:
		items := make([]any, random.IntN(6))
		if random.IntN(20) == 0 {
			items = make([]any, 20+random.IntN(300))
		}
		for i := range items {
			items[i] = value(depth - 1)
		}
		return items
	}
	members := map[string]any{}
	for range random.IntN(7) {
		members[text()] = value(depth - 1)
	}
	if random.IntN(20) == 0 {
		for i := range random.IntN(300) {
			members[strconv.Itoa(i*i)] = value(0)
		}
	}
	return members
}

func main() {
	out := bufio.NewWriter(os.Stdout)
	defer out.Flush()
	pair := func(encoded []byte, value any) {
		var text strings.Builder
		writeJSON(&text, value)
		fmt.Fprintf(out, "%s\tok\t%s\n", hex.EncodeToString(encoded), hex.EncodeToString([]byte(text.String())))
	}
	cases, err := strconv.Atoi(os.Args[1])
	if err != nil {
		panic(err)
	}
	for range cases {
		value := value(random.IntN(5))
		encoded, err := cbor.Marshal(value)
		if err != nil {
			panic(err)
		}
		pair(encoded, value)
	}
	if len(os.Args) > 2 {
		file, err := os.Open(os.Args[2])
		if err != nil {
			panic(err)
		}
		_, blocks, err := car.ReadAll(file)
		if err != nil {
			panic(err)
		}
		for _, block := range blocks {
			if value, err := cbor.Unmarshal(block.Data); err == nil {
				pair(block.Data, value)
			}
		}
	}
}
