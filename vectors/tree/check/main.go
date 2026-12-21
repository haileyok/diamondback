// Command check verifies events as relays and appviews do: check FILE..., where tools/tree's tests wrote the files.
//
// A file has events, each after its length in four bytes. Each #commit has to pass atmos's Sync 1.1 verifier (the chain of
// commits, the signature, that undoing the ops gives prevData, that the tree has them) with no leniency, and indigo's
// VerifyCommitMessage. What either library writes for the event has to be the same bytes. Each #sync has to pass indigo's
// VerifySyncMessage. A commit that replaces a whole tree goes by atmos alone: see isAllNew.
//
// With -list first, it only says for each #commit what undoing it gives. None may be the first of its repository then.
package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"log/slog"
	"os"
	"strings"

	"github.com/bluesky-social/indigo/api/atproto"
	icrypto "github.com/bluesky-social/indigo/atproto/atcrypto"
	iidentity "github.com/bluesky-social/indigo/atproto/identity"
	irepo "github.com/bluesky-social/indigo/atproto/repo"
	"github.com/bluesky-social/indigo/atproto/syntax"
	"github.com/jcalabro/atmos"
	"github.com/jcalabro/atmos/api/comatproto"
	"github.com/jcalabro/atmos/cbor"
	"github.com/jcalabro/atmos/crypto"
	"github.com/jcalabro/atmos/identity"
	"github.com/jcalabro/atmos/mst"
	"github.com/jcalabro/atmos/repo"
	"github.com/jcalabro/atmos/sync"
	"github.com/jcalabro/gt"
)

const did = "did:plc:ewvi7nxzyoun6zhxrhs64oiz"

type resolver struct{ key string }

func (r resolver) ResolveDID(_ context.Context, id atmos.DID) (*identity.DIDDocument, error) {
	method := identity.VerificationMethod{ID: did + "#atproto", Type: "Multikey", Controller: did, PublicKeyMultibase: r.key}
	return &identity.DIDDocument{ID: string(id), VerificationMethod: []identity.VerificationMethod{method}}, nil
}

func (r resolver) ResolveHandle(context.Context, atmos.Handle) (atmos.DID, error) {
	return "", fmt.Errorf("no handles")
}

func must[T any](value T, err error) T {
	if err != nil {
		log.Fatal(err)
	}
	return value
}

// isAllNew says whether the commit created every key of its tree. Undoing it then leaves an empty tree on the way. For
// such a commit atmos's word is enough.
func isAllNew(event *comatproto.SyncSubscribeRepos_Commit) bool {
	created := map[string]bool{}
	for _, op := range event.Ops {
		created[op.Path] = op.Action == "create"
	}
	store, root, err := repo.LoadBlocksFromCAR(bytes.NewReader(event.Blocks))
	if err != nil {
		log.Fatal(err)
	}
	commit := must(repo.DecodeCommitCBOR(must(store.GetBlock(root))))
	isAll := true
	err = mst.LoadTree(store, commit.Data).Walk(func(key string, _ cbor.CID) error {
		isAll = isAll && created[key]
		return nil
	})
	return err == nil && isAll
}

func main() {
	slog.SetDefault(slog.New(slog.DiscardHandler)) // which takes log's output with it
	log.SetOutput(os.Stderr)
	log.SetFlags(log.Lshortfile)
	ctx := context.Background()
	private := must(crypto.ParsePrivateK256(bytes.Repeat([]byte{0x11}, 32)))
	key := private.PublicKey().Multibase()
	directory := &identity.Directory{Resolver: resolver{key}, SkipHandleVerification: true}
	mock := iidentity.NewMockDirectory()
	must(icrypto.ParsePublicMultibase(key))
	mock.Insert(iidentity.Identity{DID: syntax.DID(did), Handle: "a.test", Keys: map[string]iidentity.VerificationMethod{
		"atproto": {Type: "Multikey", PublicKeyMultibase: key},
	}})
	commits, inverted, tolerated, ops, syncs := 0, 0, 0, 0, 0
	list := os.Args[1] == "-list"
	if list {
		os.Args = os.Args[1:]
	}
	for _, name := range os.Args[1:] {
		file := bytes.NewReader(must(os.ReadFile(name)))
		var verifier *sync.Verifier
		for {
			var n uint32
			if err := binary.Read(file, binary.BigEndian, &n); err == io.EOF {
				break
			} else if err != nil {
				log.Fatal(err)
			}
			frame := make([]byte, n)
			must(io.ReadFull(file, frame))
			if body, isSync := bytes.CutPrefix(frame, []byte("\xa2\x61t\x65#sync\x62op\x01")); isSync {
				var event atproto.SyncSubscribeRepos_Sync
				if err := event.UnmarshalCBOR(bytes.NewReader(body)); err != nil {
					log.Fatal(err)
				}
				commit := must(irepo.VerifySyncMessage(ctx, mock, &event))
				if commit.Rev != event.Rev || event.Did != did {
					log.Fatal("#sync: ", event)
				}
				var ours comatproto.SyncSubscribeRepos_Sync
				if err := ours.UnmarshalCBOR(body); err != nil {
					log.Fatal(err)
				}
				if !bytes.Equal(must(ours.MarshalCBOR()), body) {
					log.Fatal("atmos writes another #sync")
				}
				syncs++
				continue
			}
			body, isCommit := bytes.CutPrefix(frame, []byte("\xa2\x61t\x67#commit\x62op\x01"))
			if !isCommit {
				log.Fatalf("%x", frame[:20])
			}
			var event comatproto.SyncSubscribeRepos_Commit
			if err := event.UnmarshalCBOR(body); err != nil {
				log.Fatal(err)
			}
			if !bytes.Equal(must(event.MarshalCBOR()), body) {
				log.Fatalf("atmos writes %x, not %x", must(event.MarshalCBOR()), body)
			}
			if event.Repo != did || !strings.HasPrefix(event.Time, "2026-12-18T") || event.Seq <= 1<<32 {
				log.Fatal("#commit: ", event)
			}
			if list {
				var old atproto.SyncSubscribeRepos_Commit
				if err := old.UnmarshalCBOR(bytes.NewReader(body)); err != nil {
					log.Fatal(err)
				}
				data, err := sync.InvertCommit(&event)
				ours := "right"
				if err != nil || data.String() != event.PrevData.Val().Link {
					ours = fmt.Sprint(data, " ", err)
				}
				_, err = irepo.VerifyCommitMessage(ctx, &old)
				fmt.Printf("%d: atmos: %s, indigo: %v\n", event.Seq-1<<32, ours, err)
				continue
			}
			if !event.Since.HasVal() { // the first of a repository
				verifier = must(sync.NewVerifier(sync.VerifierOptions{
					Directory: directory, StateStore: sync.NewMemStateStore(), Policy: gt.Some(sync.PolicyError),
					LenientInversion:      gt.Some(false),
					OnVerificationFailure: gt.Some(func(_ atmos.DID, err error) { log.Fatal(err) }),
				}))
			}
			verified := verifier.Stats().EventsVerified
			must(verifier.VerifyCommit(ctx, &event))
			if verifier.Stats().EventsVerified != verified+1 {
				log.Fatalf("atmos passed over %s", event.Rev)
			}
			if event.PrevData.HasVal() {
				if data := must(sync.InvertCommit(&event)); data.String() != event.PrevData.Val().Link {
					log.Fatalf("undoing %s gives %s", event.Rev, data)
				}
				inverted++
			}
			var old atproto.SyncSubscribeRepos_Commit
			if err := old.UnmarshalCBOR(bytes.NewReader(body)); err != nil {
				log.Fatal(err)
			}
			if _, err := irepo.VerifyCommitMessage(ctx, &old); err != nil && isAllNew(&event) {
				tolerated++
			} else if err != nil {
				var list []string
				for _, op := range event.Ops {
					list = append(list, op.Action+" "+op.Path)
				}
				log.Fatalf("indigo: %v, %s, commit %d of %s, %s", err, event.Rev, commits, name, strings.Join(list, ", "))
			}
			commits, ops = commits+1, ops+len(event.Ops)
		}
	}
	if list {
		return
	}
	fmt.Printf("%d commits, %d of them undone, with %d ops, and %d syncs. %d went by atmos alone\n",
		commits, inverted, ops, syncs, tolerated)
}
