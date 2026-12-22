package main

// A made-up repository as a CAR file. The same numbers give the same file.

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"io"
	"math/bits"
	"math/rand/v2"
	"runtime"
	"slices"
	"sort"
	"strings"
	"sync"
)

// ---- DAG-CBOR

func head(out []byte, major byte, n uint64) []byte {
	switch {
	case n < 24:
		return append(out, major<<5|byte(n))
	case n < 1<<8:
		return append(out, major<<5|24, byte(n))
	case n < 1<<16:
		return binary.BigEndian.AppendUint16(append(out, major<<5|25), uint16(n))
	case n < 1<<32:
		return binary.BigEndian.AppendUint32(append(out, major<<5|26), uint32(n))
	}
	return binary.BigEndian.AppendUint64(append(out, major<<5|27), n)
}

func text(out []byte, s string) []byte { return append(head(out, 3, uint64(len(s))), s...) }

type cid [32]byte

// All blocks here are DAG-CBOR with a SHA-256.
var cidHead = []byte{1, 0x71, 0x12, 0x20}

func cidOf(block []byte) cid { return sha256.Sum256(block) }

func (c cid) link(out []byte) []byte {
	out = append(out, 0xd8, 0x2a, 0x58, 37, 0)
	return append(append(out, cidHead...), c[:]...)
}

const base32 = "abcdefghijklmnopqrstuvwxyz234567"

func textOf(codec byte, digest []byte) string {
	all := append([]byte{1, codec, 0x12, 0x20}, digest...)
	var out strings.Builder
	out.WriteByte('b')
	var word, count uint
	for _, b := range all {
		word, count = word<<8|uint(b), count+8
		for count >= 5 {
			count -= 5
			out.WriteByte(base32[word>>count&31])
		}
	}
	if count > 0 {
		out.WriteByte(base32[word<<(5-count)&31])
	}
	return out.String()
}

func (c cid) String() string { return textOf(0x71, c[:]) }

// ---- Records

const sortable = "234567abcdefghijklmnopqrstuvwxyz"

// tid is the time in microseconds as records are named by it.
func tid(micros uint64) string {
	n := micros<<10 | 7
	var out [13]byte
	for i := 12; i >= 0; i-- {
		out[i] = sortable[n&31]
		n >>= 5
	}
	return string(out[:])
}

// The first record is from 1 January 2023. All that there are come evenly within three years, or an hour apart.
const begin, years, hour = 1_672_531_200_000_000, 3 * 365 * 86_400_000_000, 3_600_000_000

func (s Spec) between() uint64   { return min(hour, years/uint64(max(1, s.Records))) }
func (s Spec) when(i int) uint64 { return begin + uint64(i)*s.between() }

var words = strings.Fields(`the a and to of in is it that for on with as this was but are not have be at they from or one had by just
 like about what so there we can out other were all your when up use how said each she which do their time if will way many then them would write
 these her long make thing see him two has look more day could go come did my sound no most who over know than call first people may down side been
 now find any new work part take get place made after back little only round man year came show every good give our under name very through sentence
 great think say help low line before turn cause same mean differ move right boy old too does tell set three want air well also play small end put
 home read hand port large spell add even land here must big high such follow act why ask men change went light kind off need house picture try us
 again animal point mother world near build self earth father`)

func identity(r *rand.Rand) string {
	var name [24]byte
	for i := range name {
		name[i] = base32[r.IntN(32)]
	}
	return "did:plc:" + string(name[:])
}

func digest(r *rand.Rand) []byte {
	out := make([]byte, 32)
	for i := 0; i < 32; i += 8 {
		binary.LittleEndian.PutUint64(out[i:], r.Uint64())
	}
	return out
}

func iso(micros uint64) string {
	seconds := micros / 1e6
	days, rest := int64(seconds/86400), seconds%86400
	// Days since 1970 to a date (Howard Hinnant's civil_from_days)
	z := days + 719468
	era := z / 146097
	doe := z - era*146097
	yoe := (doe - doe/1460 + doe/36524 - doe/146096) / 365
	doy := doe - (365*yoe + yoe/4 - yoe/100)
	mp := (5*doy + 2) / 153
	day, month, year := doy-(153*mp+2)/5+1, (mp+2)%12+1, yoe+era*400
	if month <= 2 {
		year++
	}
	return fmt.Sprintf("%04d-%02d-%02dT%02d:%02d:%02d.%03dZ", year, month, day, rest/3600, rest/60%60, rest%60, micros/1000%1000)
}

// strong is a reference to somebody's record: its URI and its CID.
func strong(out []byte, r *rand.Rand, collection string, before uint64) []byte {
	out = head(out, 5, 2)
	out = text(out, "cid")
	out = text(out, textOf(0x71, digest(r)))
	out = text(out, "uri")
	return text(out, "at://"+identity(r)+"/"+collection+"/"+tid(before-uint64(r.IntN(86_400_000_000))))
}

func sentence(r *rand.Rand, length int) string {
	var out strings.Builder
	for out.Len() < length {
		if out.Len() > 0 {
			out.WriteByte(' ')
		}
		out.WriteString(words[r.IntN(len(words))])
	}
	return out.String()
}

// Shape says what kind of records there are.
type Shape string

const (
	// Usual is what an account on Bluesky has: of 20 records 13 are likes, 2 reposts, 2 follows and 3 posts, half of which are replies, and some
	// of which have pictures.
	Usual Shape = "usual"
	// Words is the same without the pictures, for whoever would miss their files.
	Words Shape = "words"
	// Large is records of 1 to 2 MB.
	Large Shape = "large"
	// These three are nobody's. They say as much as they can in few bytes, so that a server has as much to write for them as it can. Blobs is records of 95 KB, each with 1,300 references to
	// blobs that nobody has, below the longest key that there may be: 73 bytes each, for which our server has a row of 900.
	Blobs Shape = "blobs"
	// Links is likes of next to nothing.
	Links Shape = "links"
	// Tiny is one empty record under all keys.
	Tiny Shape = "tiny"
)

const references = 1300

// record gives the key and the block of record i.
func (s Spec) record(i int) (string, []byte) {
	r := rand.New(rand.NewPCG(s.Seed, uint64(i)))
	at := s.when(i) + r.Uint64N(s.between())
	created := iso(at)
	if s.Shape == Large {
		out := head(nil, 5, 2)
		out = text(out, "text")
		length := 1_000_000 + r.IntN(990_000)
		out = head(out, 3, uint64(length))
		for len(out) < length+12 {
			out = append(out, sentence(r, 4000)...)
			out = append(out, ' ')
		}
		// Behind the head: a5 "text" and 5 bytes
		out = out[:1+5+5+length]
		out = text(out, "$type")
		return "com.example.large.page/" + tid(at), text(out, "com.example.large.page")
	}
	switch s.Shape {
	case Tiny:
		return "a.b.c/" + tid(at), head(nil, 5, 0)
	case Links:
		out := head(text(head(nil, 5, 1), "subject"), 5, 1)
		return "app.bsky.feed.like/" + tid(at), text(text(out, "uri"), fmt.Sprintf("at://a.bc/a.b.c/%x", i))
	case Blobs:
		out := head(text(head(nil, 5, 1), "a"), 4, references)
		for range references {
			out = append(text(head(out, 5, 4), "ref"), 0xd8, 0x2a, 0x58, 37, 0, 1, 0x55, 0x12, 0x20)
			out = append(out, digest(r)...)
			out = text(text(head(text(out, "size"), 0, 1), "$type"), "blob")
			out = text(text(out, "mimeType"), "")
		}
		name := strings.Repeat("a", 63)
		return strings.Join([]string{name, name, name, name, name[:61]}, ".") + "/" + tid(at) + strings.Repeat("k", 512-13), out
	}
	var out []byte
	switch kind := r.IntN(20); {
	case kind < 15:
		collection := "app.bsky.feed.like"
		if kind >= 13 {
			collection = "app.bsky.feed.repost"
		}
		out = head(out, 5, 3)
		out = text(text(out, "$type"), collection)
		out = strong(text(out, "subject"), r, "app.bsky.feed.post", at)
		return collection + "/" + tid(at), text(text(out, "createdAt"), created)
	case kind < 17:
		out = head(out, 5, 3)
		out = text(text(out, "$type"), "app.bsky.graph.follow")
		out = text(text(out, "subject"), identity(r))
		return "app.bsky.graph.follow/" + tid(at), text(text(out, "createdAt"), created)
	}
	isReply, isPicture := r.IntN(2) == 0, r.IntN(10) == 0 && s.Shape != Words
	members := uint64(4)
	if isReply {
		members++
	}
	if isPicture {
		members++
	}
	out = head(out, 5, members)
	out = text(text(out, "text"), sentence(r, 10+r.IntN(200)))
	out = text(text(out, "$type"), "app.bsky.feed.post")
	if isPicture {
		out = head(text(out, "embed"), 5, 2)
		out = text(text(out, "$type"), "app.bsky.embed.images")
		out = head(text(out, "images"), 4, 1)
		out = head(out, 5, 2)
		out = text(text(out, "alt"), sentence(r, r.IntN(100)))
		out = head(text(out, "image"), 5, 4)
		out = append(text(out, "ref"), 0xd8, 0x2a, 0x58, 37, 0, 1, 0x55, 0x12, 0x20)
		out = append(out, digest(r)...)
		out = head(text(out, "size"), 0, uint64(100_000+r.IntN(800_000)))
		out = text(text(out, "$type"), "blob")
		out = text(text(out, "mimeType"), "image/jpeg")
	}
	out = text(head(text(out, "langs"), 4, 1), "en")
	if isReply {
		out = head(text(out, "reply"), 5, 2)
		out = strong(text(out, "root"), r, "app.bsky.feed.post", at)
		out = strong(text(out, "parent"), r, "app.bsky.feed.post", at)
	}
	return "app.bsky.feed.post/" + tid(at), text(text(out, "createdAt"), created)
}

// ---- The tree

type leaf struct {
	key   string
	value cid
	// The number of its record
	number uint32
	layer  uint8
}

type node struct {
	id    cid
	block []byte
	// The newest record below it: the commit that wrote that one wrote this node.
	newest uint32
}

type tree struct{ nodes []node }

// grow gives the node over these leaves, none of which belongs higher.
func (t *tree) grow(leaves []leaf, layer uint8) (cid, uint32) {
	type entry struct {
		at    int
		right *cid
	}
	var entries []entry
	var left *cid
	var newest uint32
	from := 0
	below := func(to int) *cid {
		if from == to {
			return nil
		}
		id, new := t.grow(leaves[from:to], layer-1)
		newest = max(newest, new)
		return &id
	}
	for i := range leaves {
		if leaves[i].layer != layer {
			continue
		}
		under := below(i)
		if len(entries) == 0 {
			left = under
		} else {
			entries[len(entries)-1].right = under
		}
		entries = append(entries, entry{at: i})
		newest = max(newest, leaves[i].number)
		from = i + 1
	}
	if under := below(len(leaves)); len(entries) == 0 {
		left = under
	} else {
		entries[len(entries)-1].right = under
	}
	link := func(out []byte, id *cid) []byte {
		if id == nil {
			return append(out, 0xf6)
		}
		return id.link(out)
	}
	out := head(text(head(nil, 5, 2), "e"), 4, uint64(len(entries)))
	last := ""
	for _, it := range entries {
		leaf := &leaves[it.at]
		shared := 0
		for shared < min(len(last), len(leaf.key)) && last[shared] == leaf.key[shared] {
			shared++
		}
		out = text(head(out, 5, 4), "k")
		out = append(head(out, 2, uint64(len(leaf.key)-shared)), leaf.key[shared:]...)
		out = head(text(out, "p"), 0, uint64(shared))
		out = link(text(out, "t"), it.right)
		out = leaf.value.link(text(out, "v"))
		last = leaf.key
	}
	out = link(text(out, "l"), left)
	at := node{cidOf(out), slices.Clip(out), newest}
	t.nodes = append(t.nodes, at)
	return at.id, newest
}

func layerOf(key string) uint8 {
	hash := sha256.Sum256([]byte(key))
	zeros := 0
	for _, b := range hash {
		zeros += bits.LeadingZeros8(b)
		if b != 0 {
			break
		}
	}
	return uint8(zeros / 2)
}

// ---- The file

// Order says how the blocks follow on each other.
type Order string

const (
	// Commits has the newest commit's blocks first, and those of one commit by their CIDs. So does the reference PDS.
	Commits Order = "commits"
	// Tree has the nodes first, as our own exports have them, and then the records by their keys.
	Tree Order = "tree"
)

type Spec struct {
	DID     string
	Records int
	Seed    uint64
	Shape   Shape
	Order   Order
}

func (s Spec) commit(data cid) []byte {
	out := text(text(head(nil, 5, 6), "did"), s.DID)
	out = text(text(out, "rev"), tid(s.when(s.Records)))
	// Nobody looks who signed it.
	out = append(head(text(out, "sig"), 2, 64), make([]byte, 64)...)
	out = data.link(text(out, "data"))
	out = append(text(out, "prev"), 0xf6)
	return head(text(out, "version"), 0, 3)
}

func block(out *bufio.Writer, id cid, content []byte) {
	var size [10]byte
	n := binary.PutUvarint(size[:], uint64(36+len(content)))
	out.Write(size[:n])
	out.Write(cidHead)
	out.Write(id[:])
	out.Write(content)
}

// parallel does this for each number below count, on all processors that there are.
func parallel(count int, do func(from, to int)) {
	const step = 4096
	next := make(chan int)
	var all sync.WaitGroup
	for range runtime.GOMAXPROCS(0) {
		all.Go(func() {
			for from := range next {
				do(from, min(from+step, count))
			}
		})
	}
	for from := 0; from < count; from += step {
		next <- from
	}
	close(next)
	all.Wait()
}

// Write makes the file. The records aren't kept in memory, but their keys and the tree are.
func (s Spec) Write(to io.Writer) error {
	leaves := make([]leaf, s.Records)
	parallel(s.Records, func(from, to int) {
		for i := from; i < to; i++ {
			key, content := s.record(i)
			leaves[i] = leaf{key, cidOf(content), uint32(i), layerOf(key)}
		}
	})
	sort.Slice(leaves, func(i, j int) bool { return leaves[i].key < leaves[j].key })
	var layer uint8
	for i := range leaves {
		layer = max(layer, leaves[i].layer)
	}
	var made tree
	data, _ := made.grow(leaves, layer)
	commit := s.commit(data)
	root := cidOf(commit)

	out := bufio.NewWriterSize(to, 1<<20)
	header := head(text(head(nil, 5, 2), "roots"), 4, 1)
	header = head(text(root.link(header), "version"), 0, 1)
	var size [10]byte
	out.Write(size[:binary.PutUvarint(size[:], uint64(len(header)))])
	out.Write(header)
	block(out, root, commit)

	// Records are made again a few thousand at a time.
	const some = 8192
	type done struct {
		id      cid
		content []byte
	}
	records := func(count int, number func(int) int, put func(int, done)) {
		if s.Shape == Tiny {
			// It is there once.
			count = min(count, 1)
		}
		for from := 0; from < count; from += some {
			to := min(from+some, count)
			all := make([]done, to-from)
			parallelSmall(to-from, func(i int) {
				_, content := s.record(number(from + i))
				all[i] = done{cidOf(content), content}
			})
			for i := range all {
				put(from+i, all[i])
			}
		}
	}
	if s.Order == Tree {
		// They were made from below, the last one is the root. Its children come behind it in ours too, so this isn't quite the preorder.
		for i := len(made.nodes) - 1; i >= 0; i-- {
			block(out, made.nodes[i].id, made.nodes[i].block)
		}
		records(s.Records, func(i int) int { return int(leaves[i].number) }, func(_ int, it done) { block(out, it.id, it.content) })
		return out.Flush()
	}
	leaves = nil
	slices.SortFunc(made.nodes, func(a, b node) int { return int(b.newest) - int(a.newest) })
	next := 0
	records(s.Records, func(i int) int { return s.Records - 1 - i }, func(i int, it done) {
		together := []done{it}
		if s.Shape == Tiny {
			for ; next < len(made.nodes); next++ {
				block(out, made.nodes[next].id, made.nodes[next].block)
			}
		}
		for ; next < len(made.nodes) && int(made.nodes[next].newest) == s.Records-1-i; next++ {
			together = append(together, done{made.nodes[next].id, made.nodes[next].block})
		}
		slices.SortFunc(together, func(a, b done) int { return bytes.Compare(b.id[:], a.id[:]) })
		for _, one := range together {
			block(out, one.id, one.content)
		}
	})
	return out.Flush()
}

func parallelSmall(count int, do func(int)) {
	var all sync.WaitGroup
	workers := runtime.GOMAXPROCS(0)
	for w := range workers {
		all.Go(func() {
			for i := w; i < count; i += workers {
				do(i)
			}
		})
	}
	all.Wait()
}

// ---- What is in a file

// Sum is the same for two files if they have the same blocks, in whatever order, and none twice. The commit is apart: whoever takes a repository in signs it anew.
type Sum struct {
	Blocks, Bytes int64
	sum           [4]uint64
	Root          string
}

// Read goes through a file, and checks each block against its CID.
func Read(from io.Reader) (Sum, error) {
	in := bufio.NewReaderSize(from, 1<<20)
	var sum Sum
	size, err := binary.ReadUvarint(in)
	if err != nil {
		return sum, err
	}
	header := make([]byte, size)
	if _, err := io.ReadFull(in, header); err != nil {
		return sum, err
	}
	// {"roots": [one link], "version": 1}: the digest ends 10 bytes before the end.
	at := bytes.Index(header, cidHead)
	if at < 0 || at+36 > len(header) {
		return sum, fmt.Errorf("no root in %x", header)
	}
	root := cid(header[at+4 : at+36])
	sum.Root = root.String()
	type piece struct{ blocks []byte }
	work := make(chan piece, 64)
	var lock sync.Mutex
	var bad error
	var all sync.WaitGroup
	for range min(8, runtime.GOMAXPROCS(0)) {
		all.Go(func() {
			for it := range work {
				var part Sum
				var wrong error
				rest := it.blocks
				for len(rest) > 0 {
					size, n := binary.Uvarint(rest)
					one := rest[n : n+int(size)]
					rest = rest[n+int(size):]
					digest := sha256.Sum256(one[4:][32:])
					if !bytes.Equal(one[:4], cidHead) || !bytes.Equal(digest[:], one[4:36]) {
						wrong = fmt.Errorf("a block isn't what its CID says: %x", one[:36])
						continue
					}
					if cid(digest) == root {
						continue
					}
					part.Blocks++
					part.Bytes += int64(size) + int64(n)
					for i := range part.sum {
						part.sum[i] += binary.LittleEndian.Uint64(digest[8*i:])
					}
				}
				lock.Lock()
				sum.Blocks += part.Blocks
				sum.Bytes += part.Bytes
				for i := range part.sum {
					sum.sum[i] += part.sum[i]
				}
				if wrong != nil {
					bad = wrong
				}
				lock.Unlock()
			}
		})
	}
	var blocks []byte
	flush := func() {
		if len(blocks) > 0 {
			work <- piece{blocks}
		}
		blocks = make([]byte, 0, 1<<20+1<<16)
	}
	flush()
	for {
		size, err := binary.ReadUvarint(in)
		if err == io.EOF {
			break
		}
		if err == nil && size < 36 {
			err = fmt.Errorf("a block of %d bytes", size)
		}
		if err != nil {
			close(work)
			return sum, err
		}
		blocks = binary.AppendUvarint(blocks, size)
		from := len(blocks)
		blocks = slices.Grow(blocks, int(size))[:from+int(size)]
		if _, err := io.ReadFull(in, blocks[from:]); err != nil {
			close(work)
			return sum, err
		}
		if len(blocks) > 1<<20 {
			flush()
		}
	}
	flush()
	close(work)
	all.Wait()
	return sum, bad
}

func (s Sum) Same(other Sum) bool {
	return s.Blocks == other.Blocks && s.Bytes == other.Bytes && s.sum == other.sum
}
