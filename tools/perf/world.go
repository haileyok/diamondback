package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/base32"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"math/rand/v2"
	"net/url"
	"slices"
	"strings"
	"sync"
	"time"
)

const (
	posts    = "app.bsky.feed.post"
	likes    = "app.bsky.feed.like"
	follows  = "app.bsky.graph.follow"
	profiles = "app.bsky.actor.profile"
	files    = "zz.conf.perf.files" // a type that no server knows
	password = "a password for measuring"
	crowd    = 16 // clients at once, each with an account of its own
)

// A World is what all servers have to agree on.
type World struct {
	big, small, each, divide int
	repos                    []Repo // that are exported
	picture                  []byte
	cids                     map[string]string // what a record's CID was at the server that was asked first, by its key and content
	roots                    map[string]string // likewise the tree's root, by the number of its records
	random                   *rand.Rand
	lock                     sync.Mutex
}

// A Repo is one with `big` records. How they came decides where the tree's nodes lie: those of one commit are together. Most accounts write one record
// with each commit, and into several collections, whose records are far from each other in the tree.
type Repo struct {
	account, of string // of: what the kinds of request with it say
	each        int    // records with a commit
}

var repos = []Repo{{"big", "", 200}, {"single", ", one commit each", 1}, {"mixed", ", mixed", 1}}

func (r Repo) export() string     { return "getRepo of 10,000 records" + r.of }
func (r Repo) afterWrite() string { return "getRepo after a write" + r.of }

func newWorld(isSmall bool) *World {
	w := &World{big: 10000, small: 1000, each: 100, divide: 1, cids: map[string]string{}, roots: map[string]string{}, random: rand.New(rand.NewPCG(7, 7))}
	if isSmall {
		w.big, w.divide = 1000, 10
	}
	// 100 KB that look like a PNG at the start, since the reference looks there for the type.
	w.picture = append([]byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x01\x00\x00\x00\x01\x00\x08\x02\x00\x00\x00"), make([]byte, 100_000-29)...)
	for i := 29; i < len(w.picture); i++ {
		w.picture[i] = byte(w.random.Uint32())
	}
	return w
}

// key is a record's key: a TID, so that it grows with n.
func key(n int) string {
	const digits = "234567abcdefghijklmnopqrstuvwxyz"
	value := uint64(1_760_000_000_000_000+n*1000) << 10
	var text [13]byte
	for i := 12; i >= 0; i-- {
		text[i] = digits[value&31]
		value >>= 5
	}
	return string(text[:])
}

type object = map[string]any

func post(n, version int) object {
	sum := sha256.Sum256(fmt.Appendf(nil, "%d %d", n, version))
	return object{
		"$type":     posts,
		"text":      fmt.Sprintf("Post %d in version %d says %x, and a few more words, since most posts have about as many as this one.", n, version, sum[:16]),
		"langs":     []string{"en"},
		"createdAt": time.Unix(1_760_000_000+int64(n), 0).UTC().Format("2006-01-02T15:04:05.000Z"),
	}
}

// record is the n-th one that an account has, and its name in `cids`. Of ten in a mixed repo six are likes, three posts and one a follow, all in the
// order of their keys.
func (a *Account) record(n int) (collection string, value object, name string) {
	made := post(n, 0)
	if !a.isMixed || n%10 == 2 || n%10 == 5 || n%10 == 8 {
		return posts, made, fmt.Sprintf("%d 0", n)
	}
	sum := sha256.Sum256(fmt.Appendf(nil, "liked or followed %d", n))
	did := "did:plc:" + strings.ToLower(base32.StdEncoding.EncodeToString(sum[:15]))
	if n%10 == 9 {
		return follows, object{"$type": follows, "subject": did, "createdAt": made["createdAt"]}, fmt.Sprintf("follow %d", n)
	}
	subject := object{"uri": "at://" + did + "/" + posts + "/" + key(n-1), "cid": recordCID(sum)}
	return likes, object{"$type": likes, "subject": subject, "createdAt": made["createdAt"]}, fmt.Sprintf("like %d", n)
}

// agree compares a CID with what the other servers had for the same content.
func (w *World) agree(n, version int, cid string) error {
	return w.same(w.cids, fmt.Sprintf("%d %d", n, version), cid)
}

func (w *World) same(known map[string]string, name, value string) error {
	if value == "" {
		return fmt.Errorf("%s: nothing", name)
	}
	if first, found := known[name]; found && first != value {
		return fmt.Errorf("%s: %s, but another answer was %s", name, value, first)
	}
	known[name] = value
	return nil
}

type written struct {
	URI, CID string
	Commit   struct{ CID, Rev string }
}

func (w *World) create(s *Server, a *Account, n, version int) (int64, error) {
	var out written
	size, err := s.post("com.atproto.repo.createRecord", a.Access, object{"repo": a.DID, "collection": posts, "rkey": key(n), "record": post(n, version)}, &out)
	if err != nil {
		return 0, err
	}
	if out.URI != "at://"+a.DID+"/"+posts+"/"+key(n) || out.Commit.Rev == "" {
		return 0, fmt.Errorf("createRecord answered %+v", out)
	}
	w.lock.Lock()
	defer w.lock.Unlock()
	return size, w.agree(n, version, out.CID)
}

// apply creates or deletes the records from..from+count.
func (w *World) apply(s *Server, a *Account, isCreate bool, from, count int) (int64, error) {
	writes := make([]object, count)
	for i := range writes {
		collection, record, _ := a.record(from + i)
		writes[i] = object{"$type": "com.atproto.repo.applyWrites#delete", "collection": collection, "rkey": key(from + i)}
		if isCreate {
			writes[i]["$type"], writes[i]["value"] = "com.atproto.repo.applyWrites#create", record
		}
	}
	var out struct {
		Commit  struct{ CID, Rev string }
		Results []struct{ URI, CID string }
	}
	size, err := s.post("com.atproto.repo.applyWrites", a.Access, object{"repo": a.DID, "writes": writes}, &out)
	if err != nil {
		return 0, err
	}
	if out.Commit.Rev == "" || len(out.Results) != count {
		return 0, fmt.Errorf("applyWrites answered %d results, commit %q", len(out.Results), out.Commit.Rev)
	}
	w.lock.Lock()
	defer w.lock.Unlock()
	for i, result := range out.Results {
		if isCreate {
			_, _, name := a.record(from + i)
			if err := w.same(w.cids, name, result.CID); err != nil {
				return 0, err
			}
		}
	}
	return size, nil
}

func (w *World) prepare(s *Server) error {
	names := []string{"writer"}
	for _, repo := range w.repos {
		names = append(names, repo.account)
	}
	for i := range crowd {
		names = append(names, fmt.Sprintf("crowd%d", i))
	}
	for _, name := range names {
		a := &Account{Handle: "perf-" + name + "." + s.Host, isMixed: name == "mixed"}
		var out struct{ Did, AccessJwt, RefreshJwt string }
		body := object{"handle": a.Handle, "email": "perf-" + name + "@conf.zz", "password": password}
		if _, err := s.post("com.atproto.server.createAccount", "", body, &out); err != nil {
			return err
		}
		a.DID, a.Access, a.Refresh = out.Did, out.AccessJwt, out.RefreshJwt
		s.accounts[name] = a
		count, each := w.each, 200
		if name == "writer" {
			count = w.small
		}
		for _, repo := range w.repos {
			if name == repo.account {
				count, each = w.big, repo.each
			}
		}
		for from := 0; from < count; from += each {
			if _, err := w.apply(s, a, true, from, min(each, count-from)); err != nil {
				return err
			}
		}
	}
	a := s.accounts["writer"]
	answer, err := s.raw("POST", "/xrpc/com.atproto.repo.uploadBlob", a.Access, "image/png", w.picture)
	if err != nil {
		return err
	}
	var blob struct{ Blob any }
	if err := json.Unmarshal(answer, &blob); err != nil {
		return err
	}
	record := object{"$type": profiles, "displayName": "Perf", "avatar": blob.Blob}
	var out written
	if _, err := s.post("com.atproto.repo.putRecord", a.Access, object{"repo": a.DID, "collection": profiles, "rkey": "self", "record": record}, &out); err != nil {
		return err
	}
	if err := w.same(w.cids, "profile", out.CID); err != nil {
		return err
	}
	return w.prepareMore(s)
}

// ---- Kinds of requests

// alone sends requests one after the other.
func alone(count int, send func(s *Server, round, i int) (int64, error)) func(*Server, int) (int64, error) {
	return func(s *Server, round int) (sum int64, err error) {
		for i := range count {
			size, err := send(s, round, i)
			if err != nil {
				return 0, err
			}
			sum += size
		}
		return sum, nil
	}
}

// together does the same with a client for each account of the crowd.
func together(count int, send func(s *Server, a *Account, round, i int) (int64, error)) func(*Server, int) (int64, error) {
	return func(s *Server, round int) (int64, error) {
		var wait sync.WaitGroup
		var sums [crowd]int64
		var errs [crowd]error
		for c := range crowd {
			wait.Go(func() {
				for i := range count / crowd {
					size, err := send(s, s.accounts[fmt.Sprintf("crowd%d", c)], round, i)
					if err != nil {
						errs[c] = err
						return
					}
					sums[c] += size
				}
			})
		}
		wait.Wait()
		var sum int64
		for _, size := range sums {
			sum += size
		}
		return sum, errors.Join(errs[:]...)
	}
}

// Records that a round makes and removes again start here, above all that stay.
// Warm-up rounds have numbers below 1.
func fresh(round, i int) int { return 200_000 + round*1000 + i }

// pick jumps about in what is there.
func pick(round, i int) int { return (round+1000)*7919 + i*6151 }

func (w *World) groups() [][]Kind {
	n := func(count int) int { return max(1, count/w.divide) }
	writer := func(s *Server) *Account { return s.accounts["writer"] }
	clear := func(count int) func(*Server, int) error {
		return func(s *Server, round int) error {
			for from := 0; from < count; from += 200 {
				if _, err := w.apply(s, writer(s), false, fresh(round, from), min(200, count-from)); err != nil {
					return err
				}
			}
			return nil
		}
	}
	creates := func(s *Server, round, i int) (int64, error) { return w.create(s, writer(s), fresh(round, i), 0) }
	// Not the writer, whose collections are looked at
	uploader, uploads := func(s *Server) *Account { return s.accounts["crowd0"] }, map[*Server][]object{}
	writes, crowded, missed := n(200), max(crowd, n(320)), max(crowd, n(992))
	// The same for a client for each account of the crowd
	crowdCreates := func(count int) func(*Server, int) (int64, error) {
		return together(count, func(s *Server, a *Account, round, i int) (int64, error) { return w.create(s, a, fresh(round, i), 0) })
	}
	crowdClear := func(count int) func(*Server, int) error {
		return func(s *Server, round int) error {
			for c := range crowd {
				if _, err := w.apply(s, s.accounts[fmt.Sprintf("crowd%d", c)], false, fresh(round, 0), count/crowd); err != nil {
					return err
				}
			}
			return nil
		}
	}

	kinds := [][]Kind{
		{
			{name: "createRecord", requests: writes, isNeeded: true, run: alone(writes, creates)},
			{name: "putRecord", requests: writes, run: alone(writes, func(s *Server, round, i int) (int64, error) {
				a, n := writer(s), fresh(round, i)
				var out written
				size, err := s.post("com.atproto.repo.putRecord", a.Access, object{"repo": a.DID, "collection": posts, "rkey": key(n), "record": post(n, 1)}, &out)
				if err != nil {
					return 0, err
				}
				if out.CID == w.cids[fmt.Sprintf("%d 0", n)] {
					return 0, errors.New("putRecord changed nothing")
				}
				return size, w.agree(n, 1, out.CID)
			})},
			{name: "deleteRecord", requests: writes, isNeeded: true, run: alone(writes, func(s *Server, round, i int) (int64, error) {
				a := writer(s)
				var out written
				size, err := s.post("com.atproto.repo.deleteRecord", a.Access, object{"repo": a.DID, "collection": posts, "rkey": key(fresh(round, i))}, &out)
				if err == nil && out.Commit.Rev == "" {
					err = fmt.Errorf("deleteRecord answered %+v", out)
				}
				return size, err
			}), after: func(s *Server, round int) error {
				for _, i := range []int{0, writes / 2, writes - 1} {
					status, answer, err := s.send("GET", recordPath(writer(s), fresh(round, i)), "", "", nil)
					if err != nil || status != 400 || !strings.Contains(string(answer), "RecordNotFound") {
						return fmt.Errorf("a deleted record: %d %.200s %v", status, answer, err)
					}
				}
				return nil
			}},
		},
		{{name: "applyWrites of 10", requests: n(40), run: alone(n(40), func(s *Server, round, i int) (int64, error) {
			return w.apply(s, writer(s), true, fresh(round, 10*i), 10)
		}), after: clear(10 * n(40))}},
		{{name: "applyWrites of 200", requests: n(5), run: alone(n(5), func(s *Server, round, i int) (int64, error) {
			return w.apply(s, writer(s), true, fresh(round, 200*i), 200)
		}), after: clear(200 * n(5))}},
		{{name: "applyWrites of 200 deletes", requests: n(5), before: func(s *Server, round int) error {
			for i := range n(5) {
				if _, err := w.apply(s, writer(s), true, fresh(round, 200*i), 200); err != nil {
					return err
				}
			}
			return nil
		}, run: alone(n(5), func(s *Server, round, i int) (int64, error) {
			return w.apply(s, writer(s), false, fresh(round, 200*i), 200)
		})}},
		{{name: "createRecord, 16 clients", requests: crowded / crowd * crowd, run: crowdCreates(crowded), after: crowdClear(crowded)}},
		{{name: "getRecord", requests: n(1000), run: alone(n(1000), func(s *Server, round, i int) (int64, error) {
			return w.read(s, s.accounts["big"], pick(round, i)%w.big)
		})}},
		{{name: "getRecord, 16 clients", requests: n(1600) / crowd * crowd, run: together(n(1600), func(s *Server, a *Account, round, i int) (int64, error) {
			return w.read(s, a, pick(round, i)%w.each)
		})}},
		{{name: "listRecords of 100", requests: n(100), run: alone(n(100), func(s *Server, round, i int) (int64, error) {
			return w.list(s, 100+pick(round, i)%(w.big-100))
		})}},
		{{name: "describeRepo", requests: n(300), run: alone(n(300), func(s *Server, round, i int) (int64, error) {
			var out struct {
				Handle, Did     string
				Collections     []string
				HandleIsCorrect bool
				DidDoc          object
			}
			a := writer(s)
			size, err := s.get("/xrpc/com.atproto.repo.describeRepo?repo="+a.DID, &out)
			slices.Sort(out.Collections)
			if err == nil && (out.Did != a.DID || out.Handle != a.Handle || !out.HandleIsCorrect || out.DidDoc["id"] != a.DID || !slices.Equal(out.Collections, []string{profiles, posts})) {
				err = fmt.Errorf("describeRepo answered %+v", out)
			}
			return size, err
		})}},
		{{name: "getLatestCommit", requests: n(1000), run: alone(n(1000), func(s *Server, round, i int) (int64, error) {
			var out struct{ CID, Rev string }
			a := s.accounts["big"]
			size, err := s.get("/xrpc/com.atproto.sync.getLatestCommit?did="+a.DID, &out)
			if err == nil {
				err = w.same(w.roots, s.Name+" latest commit", out.CID+" "+out.Rev)
			}
			return size, err
		})}},
		// Each time another one, or a server might only see that it has it. A record then refers to the round's uploads, in place of the round's
		// before: ours keeps at most 100 MB for an account that no record refers to, and the disk needn't fill.
		{{name: "uploadBlob of 1 MB", requests: n(10), run: alone(n(10), func(s *Server, round, i int) (int64, error) {
			blob := bytes.Repeat(w.picture, 10)
			binary.BigEndian.PutUint64(blob[len(blob)-8:], uint64(fresh(round, i)))
			answer, err := s.raw("POST", "/xrpc/com.atproto.repo.uploadBlob", uploader(s).Access, "image/png", blob)
			if err != nil {
				return 0, err
			}
			var out struct {
				Blob struct {
					Ref struct {
						Link string `json:"$link"`
					}
					MimeType string
					Size     int
				}
			}
			err = json.Unmarshal(answer, &out)
			if err == nil && (out.Blob.Ref.Link != rawCID(sha256.Sum256(blob)) || out.Blob.Size != len(blob) || out.Blob.MimeType != "image/png") {
				err = fmt.Errorf("uploadBlob answered %s", answer)
			}
			uploads[s] = append(uploads[s], object{"$type": "blob", "ref": object{"$link": out.Blob.Ref.Link}, "mimeType": out.Blob.MimeType, "size": out.Blob.Size})
			return int64(len(answer)), err
		}), after: func(s *Server, _ int) error {
			a, record := uploader(s), object{"$type": files, "files": uploads[s]}
			uploads[s] = nil
			_, err := s.post("com.atproto.repo.putRecord", a.Access, object{"repo": a.DID, "collection": files, "rkey": "self", "record": record}, &written{})
			return err
		}}},
		{{name: "getBlob of 100 KB", requests: n(300), run: alone(n(300), func(s *Server, round, i int) (int64, error) {
			sum := sha256.Sum256(w.picture)
			answer, err := s.raw("GET", "/xrpc/com.atproto.sync.getBlob?did="+writer(s).DID+"&cid="+rawCID(sum), "", "", nil)
			if err == nil && !bytes.Equal(answer, w.picture) {
				err = errors.New("another blob came back")
			}
			return int64(len(answer)), err
		})}},
		// Each refresh leaves the old session for two hours, so the accounts get more and more of them. Ours looks through some of them each time.
		{{name: "refreshSession, few sessions", requests: 3 * crowd, run: alone(3*crowd, func(s *Server, round, i int) (int64, error) {
			return refresh(s, s.accounts[fmt.Sprintf("crowd%d", i%crowd)])
		})}},
		{{name: "refreshSession, many sessions", requests: n(200), run: alone(n(200), func(s *Server, round, i int) (int64, error) {
			return refresh(s, writer(s))
		})}},
		// By turns, since cocoon lets an account sign in 30 times in 5 minutes, and that can't be turned off.
		{{name: "createSession", requests: n(20), run: alone(n(20), func(s *Server, round, i int) (int64, error) {
			a := s.accounts[fmt.Sprintf("crowd%d", ((round+1000)*n(20)+i)%crowd)]
			var out struct{ Did, AccessJwt, RefreshJwt string }
			size, err := s.post("com.atproto.server.createSession", "", object{"identifier": a.Handle, "password": password}, &out)
			if err == nil && (out.Did != a.DID || out.AccessJwt == "" || out.RefreshJwt == "") {
				err = fmt.Errorf("createSession answered %+v", out)
			}
			return size, err
		})}},
		{w.hose("commit to 1 consumer", 1, n(200), alone(n(200), creates), clear(n(200)))},
		{w.hose("commit to 100 consumers", 100, n(100), alone(n(100), creates), clear(n(100)))},
		{w.hose("commit to 1,000 consumers", 1000, n(50), alone(n(50), creates), clear(n(50)))},
		{w.hose("commit of 16 clients to 100 consumers", 100, crowded/crowd*crowd, crowdCreates(crowded), crowdClear(crowded))},
		{w.catchUp("catch-up, per commit", missed/crowd*crowd, crowdCreates(missed), crowdClear(missed))},
	}
	kinds = append(kinds, w.more()...)
	for _, repo := range w.repos {
		export := func(s *Server, _, _ int) (size int64, err error) {
			s.export, err = s.raw("GET", "/xrpc/com.atproto.sync.getRepo?did="+s.accounts[repo.account].DID, "", "", nil)
			return int64(len(s.export)), err
		}
		kinds = append(kinds, []Kind{{name: repo.export(), requests: 3, run: alone(3, export), after: func(s *Server, _ int) error {
			return w.checkExport(s, s.accounts[repo.account])
		}}}, []Kind{{name: repo.afterWrite(), requests: 1, run: alone(1, export), before: func(s *Server, round int) error {
			_, err := w.apply(s, s.accounts[repo.account], true, fresh(round, 0), 1)
			return err
		}, after: func(s *Server, round int) error {
			if err := w.checkExport(s, s.accounts[repo.account], fresh(round, 0)); err != nil {
				return err
			}
			delete(w.roots, s.Name+" latest commit")
			_, err := w.apply(s, s.accounts[repo.account], false, fresh(round, 0), 1)
			return err
		}}})
	}
	return kinds
}

func refresh(s *Server, a *Account) (int64, error) {
	var out struct{ Did, AccessJwt, RefreshJwt string }
	size, err := s.post("com.atproto.server.refreshSession", a.Refresh, nil, &out)
	if err != nil {
		return 0, err
	}
	if out.Did != a.DID || out.AccessJwt == "" || out.RefreshJwt == "" || out.RefreshJwt == a.Refresh {
		return 0, fmt.Errorf("refreshSession answered %+v", out)
	}
	a.Access, a.Refresh = out.AccessJwt, out.RefreshJwt
	return size, nil
}

func recordPath(a *Account, n int) string {
	return "/xrpc/com.atproto.repo.getRecord?" + url.Values{"repo": {a.DID}, "collection": {posts}, "rkey": {key(n)}}.Encode()
}

func (w *World) read(s *Server, a *Account, n int) (int64, error) {
	var out struct {
		CID   string
		Value struct{ Text, CreatedAt string }
	}
	size, err := s.get(recordPath(a, n), &out)
	if err != nil {
		return 0, err
	}
	want := post(n, 0)
	if out.Value.Text != want["text"] || out.Value.CreatedAt != want["createdAt"] || out.CID != w.cids[fmt.Sprintf("%d 0", n)] {
		return 0, fmt.Errorf("getRecord answered %+v for record %d", out, n)
	}
	return size, nil
}

// list asks for the hundred records before n, which come with the newest first.
func (w *World) list(s *Server, n int) (int64, error) {
	var out struct {
		Records []struct {
			URI, CID string
			Value    struct{ Text string }
		}
	}
	a := s.accounts["big"]
	size, err := s.get("/xrpc/com.atproto.repo.listRecords?limit=100&repo="+a.DID+"&collection="+posts+"&cursor="+key(n), &out)
	if err != nil {
		return 0, err
	}
	if len(out.Records) != 100 {
		return 0, fmt.Errorf("listRecords gave %d records", len(out.Records))
	}
	for i, record := range out.Records {
		n := n - 1 - i
		if record.URI != "at://"+a.DID+"/"+posts+"/"+key(n) || record.CID != w.cids[fmt.Sprintf("%d 0", n)] || record.Value.Text != post(n, 0)["text"] {
			return 0, fmt.Errorf("listRecords gave %+v where record %d belongs", record, n)
		}
	}
	return size, nil
}

// ---- Exports

func rawCID(sum [32]byte) string    { return cid(0x55, sum[:]) }
func recordCID(sum [32]byte) string { return cid(0x71, sum[:]) }

func cid(codec byte, sum []byte) string {
	text := base32.StdEncoding.WithPadding(base32.NoPadding).EncodeToString(append([]byte{1, codec, 0x12, 0x20}, sum...))
	return "b" + strings.ToLower(text)
}

// checkExport reads the last export, of this account: each block has to have its CID, all records have to be there, and the tree's root has to be the
// other servers'.
func (w *World) checkExport(s *Server, a *Account, extra ...int) error {
	rest := s.export
	next := func() ([]byte, error) {
		size, n := binary.Uvarint(rest)
		if n <= 0 || uint64(len(rest)-n) < size {
			return nil, errors.New("the export ends in the middle")
		}
		part := rest[n : n+int(size)]
		rest = rest[n+int(size):]
		return part, nil
	}
	if _, err := next(); err != nil {
		return err
	}
	blocks := map[string]bool{}
	root := ""
	for len(rest) > 0 {
		part, err := next()
		if err != nil {
			return err
		}
		if len(part) < 36 {
			return errors.New("a block without a CID")
		}
		sum := sha256.Sum256(part[36:])
		if !bytes.Equal(part[:36], append([]byte{1, 0x71, 0x12, 0x20}, sum[:]...)) {
			return errors.New("a block doesn't fit its CID")
		}
		blocks[recordCID(sum)] = true
		// The commit is the only block with a signature.
		if at := bytes.Index(part, append([]byte("\x64data\xd8\x2a\x58\x25\x00"), 1, 0x71, 0x12, 0x20)); at > 0 && bytes.Contains(part, []byte("\x63sig")) {
			root = hex.EncodeToString(part[at+14 : at+46])
		}
	}
	has := func(n int) error {
		if _, _, name := a.record(n); !blocks[w.cids[name]] {
			return fmt.Errorf("the export has no record %q", name)
		}
		return nil
	}
	for n := range w.big {
		if err := has(n); err != nil {
			return err
		}
	}
	for _, n := range extra {
		if err := has(n); err != nil {
			return err
		}
	}
	return w.same(w.roots, fmt.Sprint("root with ", a.isMixed, extra), root)
}
