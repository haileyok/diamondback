package main

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"syscall"
	"time"
)

// Before another program begins with the data there is a copy of them, so that there is a way back also if the new one spoils something. Nobody has to think of it: the server makes it itself, at the first
// start with that program, when no other one runs. `do back` goes back to it.
const (
	copies = dataFolder + "/before"
	// What a way back that isn't at its end has written down: which copy, and where the newer data go.
	underWay = copies + "/way-back"
	// Then a copy goes. It has the keys of all accounts, also of those that somebody has deleted since.
	oldCopy = 14 * 24 * time.Hour
)

// 20261223T101500Z-2cbca3d472, by the program that the data were with
var copyName = regexp.MustCompile(`^\d{8}T\d{6}Z-[0-9a-z]{1,10}$`)

// A blob that is whole has its CID for a name. Nobody ever writes into such a file again (crates/server/src/files.rt), so the copy can have the same one by another name, and takes no room.
var wholeBlob = regexp.MustCompile(`^[a-z0-9]{20,}$`)

// lockStore: whether nobody else has the store open, and nobody can until the end.
func lockStore(store string) (end func(), err error) {
	f, err := os.OpenFile(filepath.Join(store, "LOCK"), os.O_RDWR|syscall.O_NOFOLLOW, 0)
	if errors.Is(err, fs.ErrNotExist) {
		return func() {}, nil
	} else if err != nil {
		return nil, err
	}
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		f.Close()
		if errors.Is(err, syscall.EWOULDBLOCK) {
			return nil, errRuns
		}
		return nil, err
	}
	return func() { f.Close() }, nil
}

var errRuns = errors.New("a server runs on these data. First: docker compose stop server")

// begins is for whoever is about to begin with the data: it makes a copy if they were with another program, and writes down with which one they are now.
func begins(e env) error {
	was, err := readLast(lastStart)
	if err != nil {
		return err
	}
	if exists(underWay) {
		return errors.New("a way back to an older copy of the data has begun and isn't at its end: docker compose run --rm do back")
	}
	if why := was.renamed(e); why != "" && exists(theStore) {
		return errors.New(why)
	}
	os.Remove(restoreSaid)
	forgetUnfinished(dataFolder, time.Now())
	prune(copies, time.Now(), time.Minute)
	now := was.next(e)
	if was.program != "" && was.program != now.program && exists(theStore) {
		if e["COPY_BEFORE_UPDATE"] == "false" {
			log.Print("another program than before, and no copy of the data, as COPY_BEFORE_UPDATE is false")
		} else if err := makeCopy(e, dataFolder, was, time.Now()); err != nil {
			return fmt.Errorf("another program than before, and the data can't be copied first, so it doesn't begin: %w. The one before is IMAGE=%s. Without a copy: COPY_BEFORE_UPDATE=false", err, orElse(was.image, "?"))
		}
	}
	return now.write(lastStart)
}

// room says how much a copy takes, and whether that much is free.
func room(e env, data string) (takes int64, err error) {
	err = filepath.WalkDir(filepath.Join(data, "store"), func(_ string, one fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if info, err := one.Info(); err == nil && info.Mode().IsRegular() {
			takes += info.Sys().(*syscall.Stat_t).Blocks * 512
		}
		return nil
	})
	if err != nil {
		return 0, err
	}
	var disk syscall.Statfs_t
	if err := syscall.Statfs(data, &disk); err != nil {
		return takes, err
	}
	free := int64(disk.Bavail) * disk.Bsize
	if free-takes < keepFree(e) {
		return takes, fmt.Errorf("the copy takes %d MB, and with %d MB free there would be less left than %sKEEP_FREE says", takes/1e6, free/1e6, prefix)
	}
	return takes, nil
}

func makeCopy(e env, data string, was last, now time.Time) error {
	end, err := lockStore(filepath.Join(data, "store"))
	if err != nil {
		return err
	}
	defer end()
	takes, err := room(e, data)
	if err != nil {
		return err
	}
	all := filepath.Join(data, filepath.Base(copies))
	name := now.UTC().Format("20060102T150405Z") + "-" + was.program[:min(10, len(was.program))]
	log.Printf("another program than before. First a copy of the data, %d MB: %s in DATA_FOLDER", takes/1e6, filepath.Join(filepath.Base(copies), name))
	unfinished := filepath.Join(all, "unfinished")
	if err := inOrder(func() error { return os.RemoveAll(unfinished) }, func() error { return os.MkdirAll(unfinished, 0o700) }); err != nil {
		return err
	}
	if err := copyTree(filepath.Join(data, "store"), filepath.Join(unfinished, "store"), nil); err != nil {
		return err
	}
	if blobs := filepath.Join(data, "blobs"); exists(blobs) {
		if err := copyTree(blobs, filepath.Join(unfinished, "blobs"), blobIn); err != nil {
			return err
		}
	}
	if err := was.write(filepath.Join(unfinished, filepath.Base(lastStart))); err != nil {
		return err
	}
	if err := syncAll(unfinished); err != nil {
		return err
	}
	if err := inOrder(func() error { return os.Rename(unfinished, filepath.Join(all, name)) }, func() error { return syncFolder(all) }, func() error { return syncFolder(data) }); err != nil {
		return err
	}
	log.Print("the copy is whole. The way back to it is in docs/DOCKER.md, \"An update, and the way back\"")
	return nil
}

// What is to be removed has this in front of its name.
const going = "goes-"

// forgetUnfinished has a copy go that was cut off. Without another update nobody else would, and it has the keys of accounts as a whole one has. Whoever is just making one has the store locked.
func forgetUnfinished(data string, now time.Time) {
	unfinished := filepath.Join(data, filepath.Base(copies), "unfinished")
	if !exists(unfinished) {
		return
	}
	end, err := lockStore(filepath.Join(data, "store"))
	if err != nil {
		return
	}
	defer end()
	if err := os.Rename(unfinished, filepath.Join(filepath.Dir(unfinished), going+"unfinished-"+now.UTC().Format("20060102T150405Z"))); err != nil {
		log.Print(err)
	}
}

// prune removes the copies that are older than two weeks, as far as it gets in this time. The server's start does it, and then Docker's question for its health, as a server can run for a year.
func prune(all string, now time.Time, most time.Duration) {
	if exists(filepath.Join(all, filepath.Base(underWay))) {
		return
	}
	for _, one := range copiesIn(all) {
		if made, err := time.Parse("20060102T150405Z", strings.SplitN(one, "-", 2)[0]); err == nil && now.Sub(made) > oldCopy {
			log.Printf("the copy of the data %s is older than two weeks, and goes", one)
			// Under its own name it is whole.
			if err := os.Rename(filepath.Join(all, one), filepath.Join(all, going+one)); err != nil {
				log.Print(err)
			}
		}
	}
	until := time.Now().Add(most)
	entries, _ := os.ReadDir(all)
	for _, one := range entries {
		if strings.HasPrefix(one.Name(), going) {
			if err := removeUntil(filepath.Join(all, one.Name()), until); err != nil {
				log.Print(err)
			}
		}
	}
}

// removeUntil goes on where another one has stopped, as what is removed isn't there any more.
func removeUntil(folder string, until time.Time) error {
	entries, err := os.ReadDir(folder)
	if err != nil {
		return err
	}
	for _, one := range entries {
		if time.Now().After(until) {
			return nil
		}
		path := filepath.Join(folder, one.Name())
		if one.IsDir() {
			err = removeUntil(path, until)
		} else {
			err = os.Remove(path)
		}
		if err != nil {
			return err
		}
	}
	if time.Now().After(until) {
		return nil
	}
	return os.Remove(folder)
}

// copiesIn are those that are whole, the oldest first.
func copiesIn(all string) (names []string) {
	entries, _ := os.ReadDir(all)
	for _, one := range entries {
		if copyName.MatchString(one.Name()) {
			names = append(names, one.Name())
		}
	}
	return names
}

type how int

const (
	toCopy how = iota
	toLink
	toLeave
)

// blobIn: what becomes of a file among the blobs, by its path from there.
func blobIn(path string) how {
	folder, name := filepath.Split(path)
	switch {
	case folder == "passing/", strings.Contains(name, "."):
		return toLeave // of a request that has ended with its server
	case wholeBlob.MatchString(name) && folder != "":
		return toLink
	}
	return toCopy
}

func copyTree(from, to string, of func(path string) how) error {
	return filepath.WalkDir(from, func(path string, one fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rest, _ := filepath.Rel(from, path)
		target := filepath.Join(to, rest)
		if one.IsDir() {
			return os.MkdirAll(target, 0o700)
		}
		if !one.Type().IsRegular() {
			return fmt.Errorf("%s is no file", path)
		}
		if of != nil {
			switch of(rest) {
			case toLeave:
				return nil
			case toLink:
				if os.Link(path, target) == nil {
					return nil // Not every file system can.
				}
			}
		}
		return copyFile(path, target)
	})
}

func copyFile(from, to string) error {
	in, err := os.OpenFile(from, os.O_RDONLY|syscall.O_NOFOLLOW, 0)
	if err != nil {
		return err
	}
	defer in.Close()
	info, err := in.Stat()
	if err != nil {
		return err
	}
	out, err := os.OpenFile(to, os.O_WRONLY|os.O_CREATE|os.O_EXCL, info.Mode().Perm())
	if err != nil {
		return err
	}
	// The kernel does it, and on XFS and Btrfs both have the same blocks until one of them is written.
	_, err = io.Copy(out, in)
	// `renumber` goes by the times of the log's files.
	return errors.Join(err, out.Close(), os.Chtimes(to, info.ModTime(), info.ModTime()))
}

// syncAll waits until all that was written to this file system is on the disk.
func syncAll(folder string) error {
	f, err := os.Open(folder)
	if err != nil {
		return err
	}
	defer f.Close()
	if _, _, e := syscall.Syscall(306, f.Fd(), 0, 0); e != 0 { // syncfs
		return e
	}
	return nil
}

// ---- And back

// back puts the newest copy that is from this program into the place of the data. Those aren't lost, but put aside. If it is cut off, the same command goes on.
// Once it is at its end, the same command would find the copy before that one. Whoever types it twice, as they aren't sure whether it has ended, doesn't mean that: it wants --further.
func back(e env, words []string) error {
	if len(words) > 1 || len(words) == 1 && words[0] != "--further" {
		return errors.New("do back [--further]")
	}
	end, err := lockStore(theStore)
	if err != nil {
		return err
	}
	way, err := readWay()
	if err != nil {
		return err
	}
	if way.from == "" {
		if way.from, err = copyOf(copies, e.now().program); err != nil {
			return err
		}
		if last := lastBack(copies); len(words) == 0 && way.from[:len(copyTime)] < last {
			return fmt.Errorf("the data went back at %s already, and no other program has begun with them since. So this is done: docker compose up -d. There is an older copy, %s. To go back to that, and put aside what was written since: do back --further", last, way.from)
		}
		// Not by a name that a copy has: this one never goes by itself.
		way.aside = aside + time.Now().UTC().Format(copyTime)
		log.Printf("the data go back to how they were at %s. What was written since goes to before/%s in DATA_FOLDER", way.from, way.aside)
		if err := inOrder(func() error { return os.MkdirAll(filepath.Join(copies, way.aside), 0o700) }, way.write); err != nil {
			return err
		}
	}
	if err := way.swap(dataFolder, copies, func() error { return way.write() }); err != nil {
		return err
	}
	// Or the program couldn't open it.
	end()
	c := exec.Command("/confine", append(append([]string{"-landlock", "any"}, e.serverWalls()...), "--", "/diamondback", "renumber", "--old-has-ended", dataFolder)...)
	c.Env, c.Stdout, c.Stderr = e.serverEnvironment(exists(keysFolder+"/rotation-keys-before")), os.Stdout, os.Stderr
	if err := c.Run(); err != nil {
		return fmt.Errorf("the data are back, but no server may begin with them yet. The last line says why, and the same command goes on (%w)", err)
	}
	if err := inOrder(func() error { return e.now().write(lastStart) }, func() error { return os.Remove(underWay) }, func() error { return os.RemoveAll(filepath.Join(copies, way.from)) },
		func() error { return syncFolder(copies) }); err != nil {
		return err
	}
	log.Printf("ready. Now: docker compose up -d. Everybody has to sign in again, and app passwords, passwords and YubiKeys are those that the copy has. An account that was made since the copy is in before/%s and nowhere else, with the keys that sign for it. No server may ever start with those data, and once you need nothing of them, remove that folder", way.aside)
	return nil
}

const (
	copyTime = "20060102T150405Z"
	aside    = "aside-"
)

// lastBack is when the data last went back to a copy, by what was put aside then, or "".
func lastBack(all string) (when string) {
	entries, _ := os.ReadDir(all)
	for _, one := range entries {
		if at, ok := strings.CutPrefix(one.Name(), aside); ok && len(at) == len(copyTime) {
			when = max(when, at)
		}
	}
	return when
}

// copyOf is the newest copy of data that were with this program.
func copyOf(all, program string) (string, error) {
	names := copiesIn(all)
	for _, one := range slices.Backward(names) {
		if its, err := readLast(filepath.Join(all, one, filepath.Base(lastStart))); err == nil && its.program == program && exists(filepath.Join(all, one, "store")) {
			return one, nil
		}
	}
	if len(names) == 0 {
		return "", errors.New("there is no copy of the data. One is made when another program begins with them")
	}
	var there []string
	for _, one := range names {
		its, _ := readLast(filepath.Join(all, one, filepath.Base(lastStart)))
		there = append(there, fmt.Sprintf("%s (IMAGE=%s)", one, orElse(its.image, "?")))
	}
	return "", fmt.Errorf("no copy is from the program that IMAGE names now. Write the older one there first. There are: %s", strings.Join(there, ", "))
}

// wayBack is one that has begun: which copy it goes to, where the newer data go, and whether they are all there.
type wayBack struct {
	from, aside string
	isAside     bool
}

func readWay() (w wayBack, err error) {
	text, err := os.ReadFile(underWay)
	if errors.Is(err, fs.ErrNotExist) {
		return w, nil
	} else if err != nil {
		return w, err
	}
	words := strings.Fields(string(text))
	if len(words) != 3 {
		return w, fmt.Errorf("%s can't be understood", underWay)
	}
	return wayBack{words[0], words[1], words[2] == "up"}, nil
}

func (w wayBack) write() error {
	return writeWhole(underWay, fmt.Appendf(nil, "%s %s %s\n", w.from, w.aside, ifElse(w.isAside, "up", "aside")), 0o600)
}

// rename is another one in a test, which cuts it off.
var rename = os.Rename

// swap moves the data aside and then the copy into their place. In each half every step looks whether it is done, so it goes on wherever it was cut off.
func (w *wayBack) swap(data, all string, halfway func() error) error {
	move := func(from, to string, names ...string) error {
		for _, one := range names {
			if here := filepath.Join(from, one); exists(here) {
				if err := rename(here, filepath.Join(to, one)); err != nil {
					return err
				}
			}
		}
		return errors.Join(syncFolder(to), syncFolder(from))
	}
	if !w.isAside {
		if err := move(data, filepath.Join(all, w.aside), "blobs", "store", filepath.Base(lastStart)); err != nil {
			return err
		}
		w.isAside = true
		if err := halfway(); err != nil {
			return err
		}
	}
	return move(filepath.Join(all, w.from), data, "blobs", "store")
}
