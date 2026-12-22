package main

import (
	"bufio"
	"encoding/binary"
	"fmt"
	"math/rand/v2"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

// The rule that this tries to break: whatever a file holds, an import never has more than BOUND in memory beside its index, which takes INDEXED for each block of the file and for each record that the
// account has and the file leaves out (crates/server/DESIGN.md, "What an import has in memory"). Nobody who writes such a file may choose what it costs others.
const INDEXED = 24

// The edges in crates/server/src/large.rt: how many records are looked for together, how many bytes these have, how much is read at once, and how far two may be apart for that.
var edges = struct{ records, bytes, once, gap int }{4096, 4 << 20, 1 << 20, 16 << 10}

// LONGEST is what a record may have.
const LONGEST = 2_000_000

type stored struct {
	id   cid
	data []byte
	// The account has it already, and the file leaves it out.
	isLeft bool
}

type named struct {
	leaf
	isLeft bool
}

// A kind of records in such a file.
type kind struct {
	// How many of them, how long each is about, by how many keys each is named, how often each stands in the file, and how many blobs each names
	count, size, keys, copies, blobs int
	// How long the keys are, and whether the file leaves these records out if the account has them.
	key    int
	isLeft bool
}

func (k kind) String() string {
	text := fmt.Sprintf("%d of %d B x %d keys of %d B x %d copies", k.count, k.size, k.keys, k.key, k.copies)
	if k.blobs > 0 {
		text += fmt.Sprintf(", %d blobs each", k.blobs)
	}
	if k.isLeft {
		text += ", left out"
	}
	return text
}

// A repository of such kinds, and how its file is laid out.
type odd struct {
	kinds []kind
	// `sorted`, `mixed`, or `spread` with so many bytes between two blocks
	layout  string
	between int
	isLate  bool
	leaves  []named
	blocks  []stored
	// The first record and a short block have digests that begin with the same 44 bits, by which the index of this program once found its blocks.
	alike bool
}

// alike gives a record of 2 MB and a block of five bytes whose digests begin with the same 44 bits. Two numbers were looked for once, which takes some seconds.
func alike() (long, short []byte) {
	long = append(head(text(head(nil, 5, 1), "a"), 2, 1_990_000), make([]byte, 1_990_000)...)
	binary.BigEndian.PutUint64(long[len(long)-8:], 651_760)
	return long, binary.BigEndian.AppendUint32([]byte{0x44}, 4_456_330)
}

func near(r *rand.Rand, edge int) int { return max(1, edge+r.IntN(9)-4) }

func pick[T any](r *rand.Rand, of ...T) T { return of[r.IntN(len(of))] }

func record(collection, text string, blobs int, r *rand.Rand) []byte {
	members := uint64(2)
	if blobs > 0 {
		members++
	}
	out := head(nil, 5, members)
	if blobs > 0 {
		out = head(append(head(out, 3, 4), "many"...), 4, uint64(blobs))
		for range blobs {
			// The old way to name a blob, which is the shortest
			out = textual(out, r)
		}
	}
	out = append(head(append(head(out, 3, 4), "text"...), 3, uint64(len(text))), text...)
	return append(head(append(head(out, 3, 5), "$type"...), 3, uint64(len(collection))), collection...)
}

func textual(out []byte, r *rand.Rand) []byte {
	id := cidOf(binary.LittleEndian.AppendUint64(nil, r.Uint64()))
	out = head(out, 5, 2)
	out = text(text(out, "cid"), textOf(0x55, id[:]))
	return text(text(out, "mimeType"), "image/png")
}

func (o *odd) make(r *rand.Rand) {
	collections := []string{"com.example.note", "app.bsky.feed.like", strings.Repeat("a", 60) + "." + strings.Repeat("b", 60) + "." + strings.Repeat("c", 60) + ".note"}
	for number, k := range o.kinds {
		collection := pick(r, collections...)
		for i := range k.count {
			data := record(collection, fmt.Sprintf("%d %d %x%s", number, i, r.Uint64(), strings.Repeat("x", max(0, k.size-60-k.blobs*85))), k.blobs, r)
			if len(data) > LONGEST {
				data = record(collection, fmt.Sprintf("%d %d %x", number, i, r.Uint64()), 0, r)
			}
			if o.alike && number == 0 && i == 0 {
				var short []byte
				data, short = alike()
				o.blocks = append(o.blocks, stored{cidOf(short), short, false})
			}
			one := stored{cidOf(data), data, k.isLeft}
			for range k.copies {
				o.blocks = append(o.blocks, one)
			}
			for j := range k.keys {
				// In the order of the keys those of one record are far from each other, or one behind the other.
				name := fmt.Sprintf("%08d%05d", i, j)
				if number%2 == 1 {
					name = fmt.Sprintf("%05d%08d", j, i)
				}
				key := fmt.Sprintf("%s/%d%s", collection, number, name)
				if padding := strings.Repeat("k", max(0, k.key-len(key))); o.isLate {
					// Then two that follow on each other have nearly all in common, and only a whole key says which comes first.
					key = fmt.Sprintf("%s/%d%s%s", collection, number, padding, name)
				} else {
					key += padding
				}
				o.leaves = append(o.leaves, named{leaf{key: key, value: one.id, layer: layerOf(key)}, k.isLeft})
			}
		}
	}
	slices.SortFunc(o.leaves, func(a, b named) int { return strings.Compare(a.key, b.key) })
}

// write makes the file. `isFirst`: the one that gives the account what the real one leaves out, and nothing else. Gives how many blocks it has.
func (o *odd) write(path, did string, isFirst bool, r *rand.Rand) (int, error) {
	var leaves []leaf
	var layer uint8
	for _, one := range o.leaves {
		if one.isLeft || !isFirst {
			leaves = append(leaves, one.leaf)
			layer = max(layer, one.layer)
		}
	}
	var made tree
	data, _ := made.grow(leaves, layer)
	commit := Spec{DID: did, Records: 1 + len(leaves)}.commit(data)
	file, err := os.Create(path)
	if err != nil {
		return 0, err
	}
	defer file.Close()
	out := bufio.NewWriterSize(file, 1<<20)
	header := head(text(head(nil, 5, 2), "roots"), 4, 1)
	header = head(text(cidOf(commit).link(header), "version"), 0, 1)
	var size [10]byte
	out.Write(size[:binary.PutUvarint(size[:], uint64(len(header)))])
	out.Write(header)
	block(out, cidOf(commit), commit)
	blocks := make([]stored, 0, len(made.nodes)+len(o.blocks))
	for _, one := range made.nodes {
		blocks = append(blocks, stored{one.id, one.block, false})
	}
	for _, one := range o.blocks {
		if one.isLeft == isFirst {
			blocks = append(blocks, one)
		}
	}
	if o.layout != "sorted" {
		r.Shuffle(len(blocks), func(i, j int) { blocks[i], blocks[j] = blocks[j], blocks[i] })
	}
	count := len(blocks)
	for i, one := range blocks {
		block(out, one.id, one.data)
		if o.layout == "spread" && !isFirst {
			// Some bytes that nobody names
			filler := head(nil, 2, uint64(max(9, o.between-45)))
			filler = append(filler, make([]byte, max(9, o.between-45))...)
			binary.LittleEndian.PutUint64(filler[len(filler)-8:], uint64(i))
			block(out, cidOf(filler), filler)
			count++
		}
	}
	return count, out.Flush()
}

// Files of which it is known that they once took more: a record of 2 MB under many keys, and a short one that stands in the file many times.
func known() []odd {
	return []odd{
		{kinds: []kind{{1, 1_990_000, 1500, 1, 0, 30, false}}, layout: "sorted", alike: true},
		{kinds: []kind{{1, 100, 2000, 50_000, 0, 30, false}, {40, 1_000_000, 1, 1, 0, 30, false}}, layout: "mixed"},
		{kinds: []kind{{20_000, 100, 1, 1, 0, 30, true}, {40_000, 1300, 1, 1, 0, 30, false}}, layout: "sorted"},
	}
}

// kindsOf reads a file as `count,size,keys,copies,blobs,length of a key` for each kind, with `,left` if the file leaves it out, and spaces between them.
func kindsOf(text string) (odd, error) {
	file := odd{layout: "mixed", between: 50}
	for one := range strings.FieldsSeq(text) {
		if one == "late" {
			file.isLate = true
			continue
		}
		var k kind
		one, k.isLeft = strings.CutSuffix(one, ",left")
		if _, err := fmt.Sscanf(one, "%d,%d,%d,%d,%d,%d", &k.count, &k.size, &k.keys, &k.copies, &k.blobs, &k.key); err != nil {
			return file, fmt.Errorf("%q: %w", one, err)
		}
		file.kinds = append(file.kinds, k)
	}
	return file, nil
}

func randomly(r *rand.Rand) odd {
	var o odd
	room, work := 60_000_000, 4_000_000_000
	for range 1 + r.IntN(3) {
		k := kind{size: pick(r, 40, 60, 100, 300, 1000, 4096, 15_000, near(r, edges.gap), 100_000, near(r, edges.once), edges.once-36, 1_999_000), copies: 1, keys: 1, key: pick(r, 30, 30, 60, 400, 820)}
		k.isLeft = r.IntN(4) == 0
		if r.IntN(3) == 0 {
			k.copies = pick(r, 2, 4, 5, 12, 1000, 100_000)
		}
		if r.IntN(2) == 0 {
			k.keys = pick(r, 2, 40, near(r, edges.records), 3*edges.records, 60_000)
		}
		if r.IntN(4) == 0 && k.size > 1000 {
			k.blobs = min(k.size/85, pick(r, 1, 20, 1000, 20_000))
		}
		k.copies = min(k.copies, max(1, room/2/(k.size+40)))
		// By the edge of what a batch holds, or as many as there is room for
		k.count = pick(r, 1, 3, near(r, edges.records), max(1, edges.bytes/(k.size+36)), 1+edges.bytes/(k.size+36), 200_000)
		k.count = max(1, min(k.count, room/((k.size+40)*k.copies)))
		k.keys = max(1, min(k.keys, 300_000/k.count, work/(k.count*(k.size+k.key*(1+k.blobs)))))
		room = max(1, room-k.count*k.copies*(k.size+40))
		work = max(1, work-k.count*k.keys*(k.size+k.key*(1+k.blobs)))
		o.kinds = append(o.kinds, k)
	}
	o.layout = pick(r, "sorted", "mixed", "mixed", "spread")
	o.isLate = r.IntN(2) == 0
	o.between = pick(r, 50, edges.gap, near(r, edges.gap), edges.gap-100, edges.gap/2)
	total := 0
	for _, k := range o.kinds {
		total += k.count * k.copies
	}
	if o.layout == "spread" && total*o.between > 400_000_000 {
		o.between = 400_000_000 / total
	}
	return o
}

// search sends one file after the other, each to a server that has just started, and says which took more than `most` MB. With `rounds` 0 it goes on until somebody ends it.
// `one`: this file alone, as `kindsOf` reads it. `accounts`: so many send it at once.
func search(program, folder, one string, seed uint64, rounds, most, accounts int, set []string) error {
	if program == "" {
		return fmt.Errorf("-program is missing")
	}
	program, err := filepath.Abs(program)
	if err != nil {
		return err
	}
	if folder == "" {
		if folder, err = os.MkdirTemp("", "import-search-"); err != nil {
			return err
		}
		defer os.RemoveAll(folder)
	} else if err := os.MkdirAll(folder, 0o700); err != nil {
		return err
	}
	// An older server doesn't know this setting: -set none.
	if slices.Equal(set, []string{"none"}) {
		set = nil
	} else {
		set = append([]string{"DIAMONDBACK_ACCOUNT_DATA=6000000000"}, set...)
	}
	path := filepath.Join(folder, "odd.car")
	bad, largest, refused := 0, 0.0, 0
	first := known()
	if one != "" {
		file, err := kindsOf(one)
		if err != nil {
			return err
		}
		first, rounds = []odd{file}, 1
	}
	for round := 0; rounds == 0 || round < rounds; round++ {
		r := rand.New(rand.NewPCG(seed, uint64(round)))
		var file odd
		if round < len(first) {
			file = first[round]
		} else {
			file = randomly(r)
		}
		if len(file.kinds) == 0 {
			continue
		}
		file.make(r)
		took, said, err := file.send(program, folder, path, accounts, set, r)
		if err != nil {
			return fmt.Errorf("round %d, %v, %s: %w", round, file.kinds, file.layout, err)
		}
		largest = max(largest, took)
		word := ""
		if took > float64(most) {
			bad++
			word = "TOO MUCH: "
		}
		if said != "" {
			refused++
		}
		fmt.Printf("%s%d: %.0f MB beside the index. %v, %s %d, late %v%s\n", word, round, took, file.kinds, file.layout, file.between, file.isLate, said)
	}
	fmt.Printf("%d files, %d refused, %.0f MB at the most\n", rounds, refused, largest)
	if bad > 0 {
		return fmt.Errorf("%d of them took more than %d MB", bad, most)
	}
	return nil
}

// Gives how many MB it took beside its index at the most, and what the server said if it refused it.
func (o *odd) send(program, folder, path string, accounts int, set []string, r *rand.Rand) (float64, string, error) {
	world, err := NewWorld(mover)
	if err != nil {
		return 0, "", err
	}
	if err := os.RemoveAll(filepath.Join(folder, "data")); err != nil {
		return 0, "", err
	}
	server := &Server{folder: folder, set: set}
	if err := server.Start(program, world); err != nil {
		return 0, "", err
	}
	defer server.Stop(syscall.SIGTERM)
	client := server.Client("10.1.0.1")
	client.Token = world.token("com.atproto.server.createAccount")
	made, err := client.Post("com.atproto.server.createAccount", map[string]string{"handle": "mover." + host, "email": "mover@mail.test", "password": "the mover's password", "did": mover})
	if err == nil {
		err = made.Is(200)
	}
	if err != nil {
		return 0, "", err
	}
	client.Token = made.Text("accessJwt")

	type mover struct {
		client    *Client
		did, path string
	}
	all := []mover{{client, made.Text("did"), path}}
	for i := 1; i < accounts; i++ {
		// One that was made here, and isn't active either
		next := server.Client(fmt.Sprintf("10.1.0.%d", i+1))
		made, err := next.Post("com.atproto.server.createAccount", map[string]string{"handle": fmt.Sprintf("mover%d.%s", i, host), "email": fmt.Sprintf("mover%d@mail.test", i), "password": "the mover's password"})
		if err == nil {
			err = made.Is(200)
		}
		if err != nil {
			return 0, "", err
		}
		next.Token = made.Text("accessJwt")
		if _, err := next.Post("com.atproto.server.deactivateAccount", map[string]string{}); err != nil {
			return 0, "", err
		}
		all = append(all, mover{next, made.Text("did"), fmt.Sprintf("%s.%d", path, i)})
	}
	here, count := 0, 0
	if slices.ContainsFunc(o.kinds, func(k kind) bool { return k.isLeft }) {
		for _, one := range all {
			blocks, err := o.write(one.path, one.did, true, r)
			if err != nil {
				return 0, "", err
			}
			here += blocks
			said, err := post(one.client, one.path)
			if err != nil {
				return 0, "", fmt.Errorf("what it leaves out: %w", err)
			}
			if said != "" {
				return 0, said, nil
			}
		}
	}
	for _, one := range all {
		blocks, err := o.write(one.path, one.did, false, r)
		if err != nil {
			return 0, "", err
		}
		defer os.Remove(one.path)
		count += blocks
	}
	server.Forget()
	before, _ := server.Memory()
	type heard struct {
		said string
		err  error
	}
	answers := make(chan heard)
	for _, one := range all {
		go func() {
			said, err := post(one.client, one.path)
			answers <- heard{said, err}
		}()
	}
	var said string
	for range all {
		answer := <-answers
		if answer.err != nil {
			err = answer.err
		}
		said = max(said, answer.said)
	}
	_, peak := server.Memory()
	if err != nil {
		return 0, "", err
	}
	if said == "" {
		// All of it has to be there, and nothing else.
		for _, one := range all {
			if err := o.isThere(one.client, one.did); err != nil {
				return 0, "", err
			}
		}
	}
	return float64(peak-before-int64(INDEXED*(count+here))) / 1e6, said, nil
}

// post gives what the server says if it refuses the file for its size or its price. Any other answer but a 200 is an error.
func post(client *Client, path string) (string, error) {
	file, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return "", err
	}
	answer, err := read(client.Ask("POST", "com.atproto.repo.importRepo", file, info.Size(), "application/vnd.ipld.car"))
	if err == nil && (answer.Status == 413 || answer.Status == 429 || answer.Status == 503) {
		return fmt.Sprintf(", refused: %d %s", answer.Status, answer.Text("message")), nil
	}
	if err == nil {
		err = answer.Is(200)
	}
	return "", err
}

func (o *odd) isThere(client *Client, did string) error {
	response, err := client.Ask("GET", "com.atproto.sync.getRepo?"+url.Values{"did": {did}}.Encode(), nil, 0, "")
	if err != nil {
		return err
	}
	defer response.Body.Close()
	found, err := Read(response.Body)
	if err != nil {
		return err
	}
	different := map[cid]int{}
	var bytes int64
	for _, one := range o.blocks {
		if _, had := different[one.id]; !had && !(o.alike && len(one.data) == 5) {
			different[one.id] = len(one.data)
			size := uint64(36 + len(one.data))
			bytes += int64(size) + int64(len(binary.AppendUvarint(nil, size)))
		}
	}
	var made tree
	var leaves []leaf
	var layer uint8
	for _, one := range o.leaves {
		leaves = append(leaves, one.leaf)
		layer = max(layer, one.layer)
	}
	made.grow(leaves, layer)
	for _, one := range made.nodes {
		size := uint64(36 + len(one.block))
		bytes += int64(size) + int64(len(binary.AppendUvarint(nil, size)))
	}
	if wanted := int64(len(different) + len(made.nodes)); found.Blocks != wanted || found.Bytes != bytes {
		return fmt.Errorf("the export has %d blocks and %d bytes, and has to have %d and %d", found.Blocks, found.Bytes, wanted, bytes)
	}
	return nil
}
