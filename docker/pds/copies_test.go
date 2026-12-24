package main

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"
	"time"
)

const cid = "bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy"

func files(t *testing.T, base string, its map[string]string) {
	t.Helper()
	for name, text := range its {
		path := filepath.Join(base, name)
		os.MkdirAll(filepath.Dir(path), 0o700)
		if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
	}
}

func all(t *testing.T, base string) map[string]string {
	t.Helper()
	found := map[string]string{}
	filepath.Walk(base, func(path string, info os.FileInfo, err error) error {
		if err == nil && info.Mode().IsRegular() {
			rest, _ := filepath.Rel(base, path)
			found[rest] = read(t, path)
		}
		return err
	})
	return found
}

func TestCopy(t *testing.T) {
	data := t.TempDir()
	files(t, data, map[string]string{"store/LOCK": "", "store/log/1": "the log", "store/accounts/7": "seven", "blobs/7/" + cid: "a picture", "blobs/7/upload-x": "half a repository", "blobs/7/" + cid + ".ab": "half a picture", "blobs/passing/y": "gone"})
	then := time.Now().Add(-time.Hour).Truncate(time.Second)
	os.Chtimes(data+"/store/log/1", then, then)
	was, e := last{hostname: "pds.example.org", program: "0123456789abcdef", image: "diamondback:old"}, env{prefix + "KEEP_FREE": "1000"}
	first := time.Now().Add(-20 * 24 * time.Hour)
	if err := makeCopy(e, data, was, first); err != nil {
		t.Fatal(err)
	}
	names := copiesIn(data + "/before")
	if len(names) != 1 || !strings.HasSuffix(names[0], "Z-0123456789") {
		t.Fatal(names)
	}
	copied := all(t, data+"/before/"+names[0])
	want := []string{"blobs/7/" + cid, "blobs/7/upload-x", "last-start", "store/LOCK", "store/accounts/7", "store/log/1"}
	var got []string
	for one := range copied {
		got = append(got, one)
	}
	slices.Sort(got)
	if !slices.Equal(got, want) || copied["store/log/1"] != "the log" {
		t.Error(got)
	}
	if info, _ := os.Stat(data + "/before/" + names[0] + "/store/log/1"); !info.ModTime().Equal(then) {
		t.Error("another time: ", info.ModTime())
	}
	inode := func(path string) uint64 {
		var its syscall.Stat_t
		if err := syscall.Stat(path, &its); err != nil {
			t.Fatal(err)
		}
		return its.Ino
	}
	// A blob takes no room. A file that somebody still writes into has to be one of its own.
	for _, c := range []struct {
		name string
		same bool
	}{{"blobs/7/" + cid, true}, {"blobs/7/upload-x", false}, {"store/log/1", false}} {
		if same := inode(data+"/"+c.name) == inode(data+"/before/"+names[0]+"/"+c.name); same != c.same {
			t.Errorf("%s: the same file is %v", c.name, same)
		}
	}
	// The next one has the old one go, but nothing that was put aside.
	os.MkdirAll(data+"/before/aside-20200101T000000Z/store", 0o700)
	files(t, data, map[string]string{"store/log/1": "a longer log"})
	was.program = "fedcba9876543210"
	if err := makeCopy(e, data, was, time.Now()); err != nil {
		t.Fatal(err)
	}
	files(t, data, map[string]string{"before/way-back": "x aside aside\n"})
	prune(data+"/before", time.Now(), time.Minute)
	if names := copiesIn(data + "/before"); len(names) != 2 {
		t.Error("a way back has begun, and one of the copies went: ", names)
	}
	os.Remove(data + "/before/way-back")
	// Cut off at once, the old one is no copy any more, and the next goes on.
	prune(data+"/before", time.Now(), 0)
	if names := copiesIn(data + "/before"); len(names) != 1 || len(leftOvers(data)) != 1 {
		t.Error(names, leftOvers(data))
	}
	prune(data+"/before", time.Now(), time.Minute)
	if left := leftOvers(data); len(left) != 0 || !exists(data+"/blobs/7/"+cid) {
		t.Error(left)
	}
	if names := copiesIn(data + "/before"); len(names) != 1 || !strings.HasSuffix(names[0], "-fedcba9876") || !exists(data+"/before/aside-20200101T000000Z/store") {
		t.Error(names)
	}
	if one, err := copyOf(data+"/before", "fedcba9876543210"); err != nil || !strings.HasSuffix(one, "-fedcba9876") {
		t.Error(one, err)
	}
	if _, err := copyOf(data+"/before", "another"); err == nil || !strings.Contains(err.Error(), "IMAGE=diamondback:old") {
		t.Error(err)
	}

	// Not while a server runs, and not if there is no room.
	f, _ := os.Open(data + "/store/LOCK")
	syscall.Flock(int(f.Fd()), syscall.LOCK_EX)
	if err := makeCopy(e, data, was, time.Now().Add(time.Minute)); !errors.Is(err, errRuns) {
		t.Error(err)
	}
	f.Close()
	if err := makeCopy(env{prefix + "KEEP_FREE": "9000000000000000000"}, data, was, time.Now().Add(time.Minute)); err == nil || !strings.Contains(err.Error(), "KEEP_FREE") {
		t.Error(err)
	}
	if names := copiesIn(data + "/before"); len(names) != 1 {
		t.Error(names)
	}
}

// Whatever step of the way back is the last one that is done, the same command goes on, and nothing is lost.
func TestWayBack(t *testing.T) {
	for _, hasBlobs := range []bool{true, false} {
		for cut := 0; cut < 12; cut++ {
			data := t.TempDir()
			all_ := data + "/before"
			files(t, data, map[string]string{"store/a": "new", "blobs/1": "new", "last-start": "program new\n", "before/x/store/a": "old", "before/x/last-start": "program old\n"})
			os.MkdirAll(all_+"/aside", 0o700)
			if hasBlobs {
				files(t, data, map[string]string{"before/x/blobs/1": "old"})
			}
			// What is written down of it, and the moves, of which so many work
			kept, left := wayBack{from: "x", aside: "aside"}, cut
			run := func() (err error) {
				w := kept
				defer func() {
					if recover() != nil {
						err = errors.New("cut off")
					}
				}()
				rename = func(from, to string) error {
					if left == 0 {
						panic("cut off")
					}
					left--
					return os.Rename(from, to)
				}
				defer func() { rename = os.Rename }()
				return w.swap(data, all_, func() error {
					if left == 0 {
						panic("cut off")
					}
					left--
					kept = w
					return nil
				})
			}
			tries := 0
			for err := run(); err != nil; err = run() {
				if left, tries = 1, tries+1; tries > 20 {
					t.Fatal(err)
				}
			}
			has := all(t, data)
			want := map[string]string{"store/a": "old", "before/aside/store/a": "new", "before/aside/blobs/1": "new", "before/aside/last-start": "program new\n", "before/x/last-start": "program old\n"}
			if hasBlobs {
				want["blobs/1"] = "old"
			}
			if fmt.Sprint(has) != fmt.Sprint(want) {
				t.Errorf("cut off after %d: %v", cut, has)
			}
		}
	}
}

// A copy that was cut off, and then nobody updates any more.
func TestUnfinishedCopyGoes(t *testing.T) {
	data := t.TempDir()
	files(t, data, map[string]string{"store/LOCK": "", "before/unfinished/store/accounts/7": "seven", "before/aside-20261223T101500Z/store/x": "x"})
	end, err := lockStore(data + "/store")
	if err != nil {
		t.Fatal(err)
	}
	// Somebody is just making it.
	forgetUnfinished(data, time.Now())
	if !exists(data + "/before/unfinished/store/accounts/7") {
		t.Fatal("it was taken from whoever makes it")
	}
	end()
	forgetUnfinished(data, time.Now())
	prune(data+"/before", time.Now(), time.Minute)
	if entries, _ := os.ReadDir(data + "/before"); len(entries) != 1 || entries[0].Name() != "aside-20261223T101500Z" {
		t.Error(entries)
	}
}

func TestLastBack(t *testing.T) {
	all := t.TempDir()
	if when := lastBack(all); when != "" {
		t.Error(when)
	}
	files(t, all, map[string]string{"aside-20261223T101500Z/x": "", "aside-20261224T090000Z/x": "", "aside-z/x": "", "20261225T000000Z-ab/x": ""})
	if when := lastBack(all); when != "20261224T090000Z" {
		t.Error(when)
	}
	if err := back(env{}, []string{"--furhter"}); err == nil {
		t.Error("a word with a mistake in it is taken")
	}
}

func TestLastStart(t *testing.T) {
	path := t.TempDir() + "/last-start"
	if l, err := readLast(path); err != nil || l != (last{}) {
		t.Error(l, err)
	}
	was := last{"old.example.org", "abc", "diamondback:a-b", "/mnt/disk 2/backup", true}
	if err := was.write(path); err != nil {
		t.Fatal(err)
	}
	if l, err := readLast(path); err != nil || l != was {
		t.Error(l, err)
	}
	for _, c := range []struct {
		name, before string
		says         bool
	}{{"old.example.org", "", false}, {"new.example.org", "", true}, {"new.example.org", "older.example.org", true}, {"new.example.org", "older.example.org, old.example.org", false}} {
		text := was.renamed(env{prefix + "HOSTNAME": c.name, prefix + "HOSTNAMES_BEFORE": c.before})
		if (text != "") != c.says || c.says && (!strings.Contains(text, "HOSTNAMES_BEFORE=old.example.org") || !strings.Contains(text, "HOSTNAME is new.example.org")) {
			t.Errorf("%+v: %q", c, text)
		}
	}
	if text := (last{}).renamed(env{prefix + "HOSTNAME": "a.example.org"}); text != "" {
		t.Error(text)
	}
	os.WriteFile(path, []byte("image \x1b[31mevil\x07"+strings.Repeat("x", 9000)+"\n"), 0o600)
	if l, err := readLast(path); err != nil || len(l.image) > 4096 || !strings.HasPrefix(l.image, "?[31mevil?x") {
		t.Errorf("%q %v", l.image, err)
	}
	// Without the backup for a while, and then with it again. The path has something in it that isn't given back as it is.
	at := "/mnt/disk\u00a02/backup "
	if err := (last{}).next(env{"BACKUP_FOLDER": at}).write(path); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		l, err := readLast(path)
		if err != nil || l.backupFolder != asRead(at) || l.backupFolder == "" {
			t.Errorf("%q %v", l.backupFolder, err)
		}
		l.next(env{}).write(path)
	}
	if l := (last{backupFolder: "/one"}).next(env{"BACKUP_FOLDER": "/two"}); l.backupFolder != "/two" {
		t.Error(l)
	}
	// Whoever has taken over the server could put a link there, and setup reads this as root.
	os.Remove(path)
	os.Symlink("/etc/passwd", path)
	if l, err := readLast(path); err == nil {
		t.Error(l)
	}
}

func TestNewKeys(t *testing.T) {
	owner = os.Getuid()
	folder := t.TempDir()
	usage := errors.New("usage")
	files(t, folder, map[string]string{"rotation-key": "first\n", "backup-key": "old\n"})
	key := func(name string) string { return strings.TrimSpace(read(t, filepath.Join(folder, name))) }
	if err := newRotationKey(folder, "--copied", usage); err == nil {
		t.Error("nobody has seen the new one")
	}
	for range 2 {
		if err := newRotationKey(folder, "", usage); err != nil {
			t.Fatal(err)
		}
	}
	second := key(nextRotationKey)
	if key("rotation-key") != "first" || len(second) != 64 {
		t.Error(key("rotation-key"), second)
	}
	remembersAt = folder + "/sum"
	defer func() { remembersAt = rememberedKey }()
	// Cut off between the two files: the old key is there twice, and once is enough.
	if err := addTo(folder, "rotation-keys-before", "rotation-key"); err != nil {
		t.Fatal(err)
	}
	if err := newRotationKey(folder, "--copied", usage); err != nil {
		t.Fatal(err)
	}
	if key("rotation-key") != second || key("rotation-keys-before") != "first" || exists(filepath.Join(folder, nextRotationKey)) {
		t.Error(all(t, folder))
	}
	newRotationKey(folder, "", usage)
	if err := newRotationKey(folder, "--copied", usage); err != nil || key("rotation-keys-before") != second+"\nfirst" {
		t.Error(err, key("rotation-keys-before"))
	}
	// Whoever says so too early hasn't lost them.
	third := key("rotation-key")
	if err := newRotationKey(folder, "--done", usage); err != nil || exists(folder+"/rotation-keys-before") || key(keysThatAreOver) != second+"\nfirst" {
		t.Error(err, all(t, folder))
	}
	newRotationKey(folder, "", usage)
	if err := errors.Join(newRotationKey(folder, "--copied", usage), newRotationKey(folder, "--done", usage)); err != nil || key(keysThatAreOver) != third+"\n"+second+"\nfirst" {
		t.Error(err, key(keysThatAreOver))
	}
	// If a new one can't be given to the server, the old one stays.
	if was := key("backup-key"); os.Getuid() != 0 {
		owner = 0
		if err := replaceKey(folder, "backup-key"); err == nil || key("backup-key") != was {
			t.Error("the server can't read the new key: ", err)
		}
		owner = os.Getuid()
		os.Remove(folder + "/backup-key.made")
	}
	// If the old one can't be kept there is no new one.
	os.Mkdir(folder+"/backup-keys-before", 0o700)
	if err := newBackupKey(folder); err == nil || key("backup-key") != "old" {
		t.Error("the old key for the backups is lost: ", err, key("backup-key"))
	}
	os.Remove(folder + "/backup-keys-before")
	if err := newBackupKey(folder); err != nil || key("backup-keys-before") != "old" || len(key("backup-key")) != 64 {
		t.Error(err, all(t, folder))
	}
	for name := range all(t, folder) {
		if info, _ := os.Stat(filepath.Join(folder, name)); name != "sum" && info.Mode().Perm()&0o077 != 0 {
			t.Errorf("%s is %v", name, info.Mode())
		}
	}
	// If the rotation key is lost, this makes another one, but only when somebody says so.
	os.Remove(folder + "/rotation-key")
	newRotationKey(folder, "", usage)
	if err := newRotationKey(folder, "--copied", usage); err != nil || len(key("rotation-key")) != 64 || exists(folder+"/rotation-keys-before") {
		t.Error(err, all(t, folder))
	}
}

// Whoever starts it for the first time reads whom it talks to. Nothing that the proxy lets out may be missing there.
func TestTalks(t *testing.T) {
	e := example(t, "DIAMONDBACK_MODERATION", "did:web:mod.example.org", "SMTP_HOST", "smtp.example.org", "DIAMONDBACK_MAIL_FROM", "pds@example.org", "DIAMONDBACK_BACKUP_BUCKET", "https://s3.example.org/b")
	said := strings.Join(e.talks(), "\n")
	for _, one := range e.rules() {
		_, rest, isHost := strings.Cut(one.text, "https://")
		if host, _, _ := strings.Cut(rest, "/"); isHost && host != "*" && !strings.Contains(said, host) {
			t.Errorf("nobody is told of %s: %s", host, said)
		}
	}
	for _, one := range []string{"NOTHING THERE CAN EVER BE REMOVED", "smtp.example.org", "s3.example.org", "ANY_SERVICE=false", "OAUTH=false", "PULL=false", "MAY TAKE THINGS DOWN"} {
		if !strings.Contains(said, one) {
			t.Errorf("%q isn't in it", one)
		}
	}
	off := strings.Join(example(t, "DIAMONDBACK_PLC_WRITES", "false", "DIAMONDBACK_ANY_SERVICE", "false", "DIAMONDBACK_APPVIEW", "", "DIAMONDBACK_CRAWLERS", "", "DIAMONDBACK_REPORTS", "", "DIAMONDBACK_REPORTS_URL", "", "DIAMONDBACK_OAUTH", "false", "DIAMONDBACK_PULL", "false").talks(), "\n")
	if strings.Count(off, "\n") != 2 || strings.Contains(off, "bsky") {
		t.Error(off)
	}
}

func leftOvers(data string) []string {
	names, _ := filepath.Glob(data + "/before/goes-*")
	return names
}

// Whoever restores hears at the end whether all is there, and so does whatever has started the command. Also if it was cut off before the data were in their place.
func TestRestoreSays(t *testing.T) {
	defer func() { rename = os.Rename }()
	for _, c := range []struct {
		note   string
		status int
		says   string
	}{
		{"0 3 ACCOUNTS ARE THERE", 0, ""}, {"2 all is there", 2, "A KEY ISN'T"}, {"4 THESE DATA ARE THERE, BUT NOT THE NEWEST", 4, "NOT ALL IS THERE: THESE DATA ARE THERE, BUT NOT THE NEWEST"},
		{"4 THE POSTS ARE ALL THERE, 3 PICTURES OR VIDEOS ARE NOT. A server can be started", 4, "NOT ALL IS THERE: THE POSTS ARE ALL THERE, 3 PICTURES OR VIDEOS ARE NOT. A server can be started. docs/BACKUPS.md"},
		{"cut off", 4, "NOBODY KNOWS"}, {"", 4, "NOBODY KNOWS"},
	} {
		for _, isCut := range []bool{false, true} {
			data := t.TempDir()
			files(t, data, map[string]string{"restored/store/a": "a", "restored/blobs/1/b": "b", "restore-said": c.note + "\n"})
			if c.note == "" {
				os.Remove(data + "/restore-said")
			}
			if isCut {
				moves := 0
				rename = func(from, to string) error {
					if moves++; moves > 1 {
						return errors.New("cut off")
					}
					return os.Rename(from, to)
				}
				if err := lift(data+"/restored", data); err == nil || err.Error() != "cut off" {
					t.Error(err)
				}
				rename = os.Rename
			}
			err := lift(data+"/restored", data)
			status := 0
			if its := (withStatus{}); errors.As(err, &its) {
				status = its.status
			} else if err != nil {
				t.Error(err)
			}
			if status != c.status || err != nil && !strings.HasPrefix(err.Error(), c.says) {
				t.Errorf("%q: %d %v", c.note, status, err)
			}
			if got := fmt.Sprint(all(t, data)); got != "map[blobs/1/b:b store/a:a]" {
				t.Error(got)
			}
		}
	}
	if line := lastLine("one\nrestore: two \n\n"); line != "two" {
		t.Errorf("%q", line)
	}
}
