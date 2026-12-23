package main

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

// Where the folders of the host are in here.
const (
	dataFolder   = "/data"
	keysFolder   = "/keys"
	backupFolder = "/backup"
	ledgerFolder = "/ledger" // only the egress proxy has it: when what has a limit went out
	clientHeader = "CF-Connecting-IP"
)

// folder is one of these.
type folder struct {
	path string // in here
	name string // the setting that says where it is on the host
	at   string // what that says
}

// mount is what /proc/self/mountinfo says of it.
type mount struct{ within, kind, source string }

func mounted(path string) (found mount, ok bool) {
	text, _ := os.ReadFile("/proc/self/mountinfo")
	return findMount(string(text), path)
}

func findMount(text, path string) (found mount, ok bool) {
	for line := range strings.Lines(text) {
		before, after, _ := strings.Cut(line, " - ")
		its, kind := strings.Fields(before), strings.Fields(after)
		if len(its) > 4 && len(kind) > 1 && its[4] == path {
			found, ok = mount{unescaped(its[3]), kind[0], kind[1]}, true
		}
	}
	return found, ok
}

// unescaped: a space in a path is \040 there.
func unescaped(text string) string {
	return strings.NewReplacer(`\040`, " ", `\011`, "\t", `\012`, "\n", `\134`, `\`).Replace(text)
}

// The file systems by their numbers (linux/magic.h), and what isn't one for the server's data.
var good = map[int64]string{0xEF53: "ext4", 0x58465342: "xfs", 0x9123683E: "btrfs", 0x2FC12FC1: "zfs", 0xF2F52010: "f2fs", 0xCA451A4E: "bcachefs"}
var bad = map[int64]string{
	0x01021994: "in memory (tmpfs)", 0x858458F6: "in memory (ramfs)", 0x6969: "on another machine (NFS)", 0x517B: "on another machine (SMB)", 0xFF534D42: "on another machine (SMB)", 0xFE534D42: "on another machine (SMB)",
	0x01021997: "on another machine (9P)", 0x00C36400: "on other machines (Ceph)", 0x4D44: "FAT, which has no owners and no rights", 0x2011BAB0: "exFAT, which has no owners and no rights", 0x7366746E: "NTFS", 0x5346544E: "NTFS",
	0x794C7630: "a container's own layer (overlay), and gone with that",
}

const fuse = 0x65735546

// owner is whose the folders and the keys are to be. A test isn't root, and has its own number here.
var owner = serverUser

// lchown is another one in a test, which may not give anything away.
var lchown = os.Lchown

// kind says what this folder is on, and why it won't do, if it won't.
func (f folder) kind(number int64, its mount) (what, why string) {
	if text, ok := good[number]; ok {
		return text, ""
	}
	if f.path == backupFolder && (number == fuse || strings.HasPrefix(bad[number], "on ")) {
		// Another machine is a good place for a backup, and nobody waits for it.
		return orElse(bad[number], orElse(strings.TrimPrefix(its.kind, "fuse."), "FUSE")+" (FUSE)"), ""
	}
	if number != fuse {
		if text, ok := bad[number]; ok {
			if strings.HasPrefix(text, "in memory") {
				return text, fmt.Sprintf("%s (%s) is %s, so all of it would be gone with the next restart of this machine. Is the disk there that you mean? On Unraid /mnt/cache is in memory if there is no pool of that name", f.name, f.at, text)
			}
			return text, fmt.Sprintf("%s (%s) is %s. The server wants a disk of this machine, as nothing else promises that what was written is there after a power cut", f.name, f.at, text)
		}
		return fmt.Sprintf("a file system that this program doesn't know (%#x)", number), ""
	}
	if its.kind == "fuse.shfs" {
		below := its.within
		return "Unraid's /mnt/user (FUSE)", fmt.Sprintf("%s (%s) is on Unraid's /mnt/user, where a program (shfs) stands between the server and the disk. Nobody can say whether what the server has synced is on the disk then, a second server "+
			"on the same folder isn't kept out if it comes by the disk's own path, and each read has to wait for a thread. Name the same folder by its pool or its disk: %s=/mnt/cache%s, or /mnt/disk1%s. "+
			"And let its share have no secondary storage (Shares, the share, Secondary storage: None), or Unraid's mover takes files away from there", f.name, f.at, f.name, below, below)
	}
	what = orElse(strings.TrimPrefix(its.kind, "fuse."), "FUSE") + " (FUSE)"
	return what, fmt.Sprintf("%s (%s) is on %s, where a program stands between the server and the disk, and nobody can say whether what the server has synced is on the disk then. Name a folder that is on a disk itself", f.name, f.at, what)
}

// check looks at a folder and gives it to the server's user. It never touches one that has something else in it. `any` takes whatever file system it is on.
func (f folder) check(any bool) (says string, err error) {
	var disk syscall.Statfs_t
	if err := syscall.Statfs(f.path, &disk); err != nil {
		return "", fmt.Errorf("%s (%s) isn't there: %w", f.name, f.at, err)
	}
	its, _ := mounted(f.path)
	kind, why := f.kind(int64(uint32(disk.Type)), its)
	if f.path == keysFolder && !strings.Contains(why, "gone with") {
		why = "" // They are written once.
	}
	if why != "" && !any {
		return "", errors.New(why + ". (If you know better: ANY_FILE_SYSTEM=true in .env)")
	}
	if disk.Flags&syscall.MS_RDONLY != 0 {
		return "", fmt.Errorf("%s (%s) can only be read. Its disk may be mounted read-only, as after an error: look at that first", f.name, f.at)
	}
	if err := f.take(); err != nil {
		return "", err
	}
	if err := try(f.path, f.path != backupFolder); err != nil {
		return "", fmt.Errorf("%s (%s) can't be written as the server has to: %w", f.name, f.at, err)
	}
	says = fmt.Sprintf("%s: %s, %d GB free", orElse(f.at, f.path), kind, int64(disk.Bavail)*disk.Bsize/1e9)
	if why != "" {
		says += ". It isn't what the server wants, and you have said that it will do"
	}
	return says, nil
}

// take makes the server's user the owner of the folder and of all in it, and lets nobody else look in.
func (f folder) take() error {
	entries, err := os.ReadDir(f.path)
	if err != nil {
		return fmt.Errorf("%s (%s) can't be read: %w", f.name, f.at, err)
	}
	if other := f.strange(entries); other != "" {
		return fmt.Errorf("%s (%s) has something else in it already, such as %q. The server wants a folder of its own: name an empty one, or one that isn't there yet", f.name, f.at, other)
	}
	isOurs := func(path string) (bool, error) {
		info, err := os.Lstat(path)
		if err != nil {
			return false, err
		}
		its := info.Sys().(*syscall.Stat_t)
		return int(its.Uid) == owner, nil
	}
	// What was copied by hand as another user shows in what stands on top. To look at each of a million files at every start would take too long.
	all := false
	entries = slices.DeleteFunc(entries, func(one os.DirEntry) bool { return !f.isKnown(one.Name()) })
	for _, one := range entries {
		ok, err := isOurs(filepath.Join(f.path, one.Name()))
		if err != nil {
			return err
		}
		below, _ := os.ReadDir(filepath.Join(f.path, one.Name()))
		for _, two := range below {
			its, err := isOurs(filepath.Join(f.path, one.Name(), two.Name()))
			if err != nil {
				return err
			}
			ok = ok && its
		}
		all = all || !ok
	}
	give := func(path string) error {
		if ok, err := isOurs(path); ok || err != nil {
			return err
		}
		return lchown(path, owner, owner)
	}
	// What is looked at above comes last, and what stands on top last of all. So if this is cut off, the next start sees that it isn't done.
	var last []string
	for _, one := range entries {
		if !all || err != nil {
			break
		}
		top := filepath.Join(f.path, one.Name())
		err = filepath.WalkDir(top, func(path string, _ fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if path == top || filepath.Dir(path) == top {
				last = append(last, path)
				return nil
			}
			return give(path)
		})
	}
	slices.SortStableFunc(last, func(a, b string) int { return strings.Count(b, "/") - strings.Count(a, "/") })
	for _, path := range append(last, f.path) {
		if err == nil {
			err = give(path)
		}
	}
	if err == nil {
		if info, wrong := os.Stat(f.path); wrong != nil || info.Mode().Perm() != 0o700 {
			err = os.Chmod(f.path, 0o700)
		}
	}
	if err != nil {
		return fmt.Errorf("%s (%s) can't be given to the server's user: %w. Do it on the host: chown -R %d:%d %s && chmod 700 %s", f.name, f.at, err, owner, owner, f.at, f.at)
	}
	return nil
}

// What may stand in each folder. The names in the backup's are those of crates/backup/src/names.rt.
var (
	inData   = []string{"store", "blobs", "restored", "restored.unfinished", "restored-too-early", filepath.Base(copies), filepath.Base(lastStart), filepath.Base(lastStart) + ".new", filepath.Base(restoreSaid), filepath.Base(restoreSaid) + ".new"}
	inKeys   = append([]string{"rotation-keys-before", nextRotationKey, keysThatAreOver, "backup-keys-before", filepath.Base(hadData)}, allKeys...)
	inBackup = []string{"claims", "alive", "things", "lists", "log", "index"}
	// The disk's own, and what `try` leaves if it is cut off.
	anywhere = []string{"lost+found", tried, tried + ".new"}
)

const tried = ".setup-tries-this"

// isKnown: whether something of this name is the server's or its keeper's, so that it may be given to the server's user.
func (f folder) isKnown(name string) bool {
	switch f.name {
	case "KEYS_FOLDER":
		return slices.Contains(inKeys, strings.TrimSuffix(strings.TrimSuffix(name, ".new"), ".made")) || slices.Contains(anywhere, name)
	case "BACKUP_FOLDER":
		return slices.Contains(inBackup, name) || strings.HasPrefix(name, ".unfinished-") || slices.Contains(anywhere, name)
	}
	// The server makes a few more. Where there is a store they are its own.
	return slices.Contains(inData, name) || slices.Contains(anywhere, name) || exists(f.path+"/store/LOCK")
}

// strange is the name of something that neither the server nor its keeper has put there, or "". A folder with such a thing in it is somebody else's, and to give that away can't be undone.
func (f folder) strange(entries []os.DirEntry) string {
	if f.name == "KEYS_FOLDER" && exists(f.path+"/rotation-key") {
		return "" // Whatever else somebody keeps beside the keys stays as it is.
	}
	for _, one := range entries {
		if !f.isKnown(one.Name()) {
			return one.Name()
		}
	}
	return ""
}

// try does once what the server does all the time. locks: also with its lock, which not every other machine has.
func try(folder string, locks bool) error {
	path := filepath.Join(folder, tried)
	defer os.Remove(path)
	defer os.Remove(path + ".new")
	os.Remove(path)
	os.Remove(path + ".new")
	// Never one that is there: this runs as root, and the server may have put a link in its place.
	f, err := os.OpenFile(path+".new", os.O_RDWR|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	defer f.Close()
	if _, err := f.WriteString("a try"); err != nil {
		return err
	}
	if err := f.Sync(); err != nil {
		return fmt.Errorf("sync: %w", err)
	}
	if locks {
		if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
			return fmt.Errorf("lock: %w", err)
		}
		again, err := os.Open(path + ".new")
		if err != nil {
			return err
		}
		defer again.Close()
		if syscall.Flock(int(again.Fd()), syscall.LOCK_EX|syscall.LOCK_NB) == nil {
			return errors.New("two programs can lock the same file at once")
		}
	}
	if err := os.Rename(path+".new", path); err != nil {
		return err
	}
	return syncFolder(folder)
}

func syncFolder(folder string) error {
	f, err := os.Open(folder)
	if err != nil {
		return err
	}
	defer f.Close()
	if err := f.Sync(); err != nil {
		return fmt.Errorf("sync of the folder: %w", err)
	}
	return nil
}
