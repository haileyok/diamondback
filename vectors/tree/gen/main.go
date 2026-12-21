// Command gen writes sequences of commits with what atmos makes of them: gen SEED COUNT | node ref.mjs > sequences.jsonl
//
// Each line is a repository, from its first commit with a record on. A write is [action, key, n], where the record is {"n": n}. A commit
// has the tree's root after it, and the SHA-256 of the list of the nodes that are new in it, sorted, with a line for each.
package main

import (
	"bufio"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"log"
	"math/rand/v2"
	"os"
	"slices"
	"strconv"
	"strings"

	"github.com/jcalabro/atmos/cbor"
	"github.com/jcalabro/atmos/mst"
)

type write [3]any

type commit struct {
	Writes []write `json:"writes"`
	Root   string  `json:"root"`
	Nodes  string  `json:"nodes"`
	Keys   int     `json:"keys"`
}

func record(n int) ([]byte, cbor.CID) {
	b := cbor.AppendUint([]byte{0xa1, 0x61, 'n'}, uint64(n))
	return b, cbor.ComputeCID(cbor.CodecDagCBOR, b)
}

const tid = "234567abcdefghijklmnopqrstuvwxyz"

// keys returns a function that makes keys of one of several kinds.
func keys(rng *rand.Rand) func() string {
	word := func(alphabet string, n int) string {
		b := make([]byte, n)
		for i := range b {
			b[i] = alphabet[rng.IntN(len(alphabet))]
		}
		return string(b)
	}
	atLayer := func(want int, make func() string) string {
		for {
			if k := make(); int(mst.HeightForKey(k)) == want {
				return k
			}
		}
	}
	collections := []string{"app.bsky.feed.post", "app.bsky.feed.like", "app.bsky.graph.follow", "app.bsky.actor.profile", "com.example.record"}
	switch rng.IntN(5) {
	case 0: // records as they come, each after all others of its collection
		at := uint64(1) << 52
		return func() string {
			at += rng.Uint64N(1 << 30)
			b := make([]byte, 13)
			for i := range b {
				b[i] = tid[at>>(5*(12-i))&31]
			}
			return collections[rng.IntN(3)] + "/" + string(b)
		}
	case 1: // few keys, so that writes meet
		n := 4 + rng.IntN(40)
		return func() string { return "com.example.record/" + strconv.Itoa(rng.IntN(n)) }
	case 2: // as many keys in high layers as in low ones, so that nodes without keys are common
		var pool []string
		for range 3 + rng.IntN(20) {
			pool = append(pool, atLayer(rng.IntN(6), func() string { return "a.b.c/" + word(tid, 4) }))
		}
		return func() string { return pool[rng.IntN(len(pool))] }
	case 3: // keys that begin other keys
		return func() string { return "a.b." + word("ab", 1+rng.IntN(2)) + "/" + word("ab~", 1+rng.IntN(5)) }
	default:
		return func() string { return collections[rng.IntN(len(collections))] + "/" + word(tid, 13) }
	}
}

func nodes(store mst.BlockStore, root cbor.CID, into map[string]bool) {
	b, err := store.GetBlock(root)
	if err != nil {
		log.Fatal(err)
	}
	n, err := mst.DecodeNodeData(b)
	if err != nil {
		log.Fatal(err)
	}
	into[root.String()] = true
	if n.Left.HasVal() {
		nodes(store, n.Left.Val(), into)
	}
	for _, e := range n.Entries {
		if e.Right.HasVal() {
			nodes(store, e.Right.Val(), into)
		}
	}
}

func main() {
	seed, err := strconv.ParseUint(os.Args[1], 10, 64)
	if err != nil {
		log.Fatal(err)
	}
	count, err := strconv.Atoi(os.Args[2])
	if err != nil {
		log.Fatal(err)
	}
	out := bufio.NewWriter(os.Stdout)
	defer out.Flush()
	for run := range count {
		rng := rand.New(rand.NewPCG(seed, uint64(run)))
		store := mst.NewMemBlockStore()
		tree := mst.NewTree(store)
		key := keys(rng)
		have := map[string]bool{}
		present := func() string {
			all := make([]string, 0, len(have))
			for k := range have {
				all = append(all, k)
			}
			slices.Sort(all)
			return all[rng.IntN(len(all))]
		}
		// It begins with an empty tree, which has a node.
		empty, err := tree.WriteBlocks(store)
		if err != nil {
			log.Fatal(err)
		}
		n, old := 0, map[string]bool{empty.String(): true}
		var commits []commit
		for i := range 2 + rng.IntN(12) {
			size := 1 // most commits write one record
			if i == 0 {
				size = 1 + rng.IntN(1+rng.IntN(300))
			} else if rng.IntN(3) == 0 {
				size = 1 + rng.IntN(1+rng.IntN(40))
			}
			var c commit
			for range size {
				// Records repeat at times, so the same block is at two keys.
				if n++; rng.IntN(20) == 0 {
					n = max(1, n-rng.IntN(4))
				}
				k, action := key(), "create"
				if len(have) > 0 && rng.IntN(5) < 2 {
					k = present()
				}
				if have[k] {
					action = []string{"update", "delete"}[rng.IntN(2)]
				}
				c.Writes = append(c.Writes, write{action, k, n})
				if action == "delete" {
					err = tree.Remove(k)
				} else {
					b, v := record(n)
					if err := store.PutBlock(v, b); err != nil {
						log.Fatal(err)
					}
					err = tree.Insert(k, v)
				}
				if err != nil {
					log.Fatal(err)
				}
				if have[k] = action != "delete"; !have[k] {
					delete(have, k)
				}
			}
			root, err := tree.WriteBlocks(store)
			if err != nil {
				log.Fatal(err)
			}
			now := map[string]bool{}
			nodes(store, root, now)
			var added []string
			for node := range now {
				if !old[node] {
					added = append(added, node)
				}
			}
			slices.Sort(added)
			c.Nodes = fmt.Sprintf("%x", sha256.Sum256([]byte(strings.Join(added, "\n"))))
			c.Root, c.Keys, old = root.String(), len(have), now
			commits = append(commits, c)
			if rng.IntN(4) == 0 {
				tree = mst.LoadTree(store, root)
			}
		}
		b, err := json.Marshal(map[string]any{"commits": commits})
		if err != nil {
			log.Fatal(err)
		}
		fmt.Fprintf(out, "%s\n", b)
	}
}
