package main

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"
)

// setup runs before the others at each `docker compose up`, as root, without any network and with the rights to give the folders to the server's user. It changes nothing that is right already.
func setup([]string) error {
	e := environment()
	bad := 0
	wrong := func(text string) { bad++; log.Print("WRONG  ", text) }
	named := map[string]bool{}
	for _, one := range e.problems() {
		named[one.name] = true
		wrong(one.name + " " + one.what)
	}
	if missing := missingFeatures(); len(missing) > 0 {
		wrong(fmt.Sprintf("this processor has no %s, and the server's program needs that: an Intel from Haswell on (2013), or an AMD from Zen on (2017)", strings.Join(missing, ", ")))
	}
	any := e["ANY_FILE_SYSTEM"] == "true"
	folders := []folder{{keysFolder, "KEYS_FOLDER", e["KEYS_FOLDER"]}, {dataFolder, "DATA_FOLDER", e["DATA_FOLDER"]}}
	if e["BACKUP_FOLDER"] != "" {
		folders = append(folders, folder{backupFolder, "BACKUP_FOLDER", e["BACKUP_FOLDER"]})
	}
	usable := true
	// Two at once would be in each other's way, and either could make the keys.
	defer alone(keysFolder)()
	isNew := isNewAndEmpty(dataFolder)
	// Before the folder is given to the server's user, as then nobody knows any more whether Docker has just made it.
	if was, err := readLast(lastStart); err == nil {
		if why := was.backupIsGone(e); why != "" {
			wrong(why)
			folders = folders[:2]
		}
	}
	for _, one := range folders {
		says, err := one.check(any)
		if err != nil {
			usable = false
			wrong(err.Error())
			continue
		}
		log.Print("ok     ", says)
	}
	if e["BACKUP_FOLDER"] != "" && usable && sameDisk(dataFolder, backupFolder) {
		log.Print("note   BACKUP_FOLDER is on the same disk as DATA_FOLDER. If that disk dies, both are gone")
	}
	was, err := readLast(lastStart)
	if usable && err != nil {
		wrong(err.Error())
	}
	if usable {
		if err := remembers(rememberedKey, keysFolder, dataFolder); err != nil {
			usable = false
			wrong(err.Error())
		}
	}
	if usable {
		made, err := makeKeys(keysFolder, dataFolder, e.hasBackup())
		switch {
		case err != nil:
			usable = false
			wrong(err.Error())
		case len(made) > 0:
			log.Printf("ok     made %s in %s. COPY THAT FOLDER TO ANOTHER PLACE NOW: whoever loses rotation-key can never change the accounts' DIDs again", strings.Join(made, ", "), e["KEYS_FOLDER"])
		default:
			log.Print("ok     the keys are there, and stay as they are")
		}
		if err == nil {
			if err := remember(rememberedKey, keysFolder); err != nil {
				wrong(err.Error())
			}
		}
		// The keys have been here before, and the folder for the data has just been made, by Docker as a rule. Either its disk isn't there, or somebody wants to restore a backup into it. In both cases no server may begin in there.
		isNew = isNew && err == nil && len(made) == 0
		if isNew && !exists(hadData) {
			log.Print("note   DATA_FOLDER is new and empty, and the keys are older. The server doesn't begin in there before a backup is restored (docs/DOCKER.md, \"What can go wrong\")")
		}
	}
	if usable && (isNew || exists(dataFolder+"/store")) && !exists(hadData) {
		if err := os.WriteFile(hadData, []byte("As long as this file is here, the server doesn't begin with an empty data folder. See docs/DOCKER.md, \"What can go wrong\"\n"), 0o444); err != nil {
			wrong(err.Error())
		}
	}
	if usable && exists(theStore) {
		if why := was.yubicoIsGone(e); why != "" {
			log.Print("note   ", why)
		}
		if why := was.renamed(e); why != "" {
			wrong(why)
		}
		if now := e.now(); was.program != "" && was.program != now.program && e["COPY_BEFORE_UPDATE"] != "false" {
			if takes, err := room(e, dataFolder); err != nil {
				wrong(fmt.Sprintf("IMAGE names another program than the one that the data were with, and there is no room for a copy of them before that begins: %v. Make some, or go on without a copy: COPY_BEFORE_UPDATE=false", err))
			} else {
				log.Printf("note   this is another program than the one that the data were with (%s). The server first makes a copy of them, %d MB", orElse(was.image, was.program), takes/1e6)
			}
		}
	}
	if err := giveLedger(); err != nil {
		wrong(err.Error())
	}
	// The server knows its settings best. It reads all of them, and ends at one that no program knows, before it looks at any data.
	if usable && e.server("HOSTNAME") != "" {
		says := askServer(e)
		if name, _, _ := strings.Cut(says, " "); says != "" && !named[name] {
			wrong(says)
		}
	}
	if bad > 0 {
		log.Printf("%d of these have to be mended first, in .env as a rule. Then once more: docker compose run --rm setup", bad)
		return errSaid
	}
	if info, err := os.Stat("/settings.env"); err == nil && info.Mode().Perm()&0o077 != 0 {
		log.Print("note   others on this machine can read .env, and it has secrets in it: chmod 600 .env")
	}
	if !e.hasBackup() {
		log.Print("note   THERE IS NO BACKUP. If this disk is lost, so is every account that lives here (BACKUP_FOLDER, DIAMONDBACK_BACKUP_BUCKET)")
	}
	if e["SMTP_HOST"] == "" {
		log.Print("note   no mail is sent (SMTP_HOST). Nobody can get a new password by mail, or the code without which an account can't move away")
	}
	if e.server("PLC_URL") != "" && !e.is("PLC_WRITES") {
		log.Print("note   nothing is written to the PLC directory (DIAMONDBACK_PLC_WRITES), so nobody gets a new did:plc here, and nobody can move away")
	}
	if !exists(theStore) {
		log.Print("Before the first start: whom this server will talk to, and what turns each of them off in .env")
		for _, one := range e.talks() {
			log.Print("       ", one)
		}
	}
	log.Print("all is ready for the server: docker compose up -d")
	return nil
}

// giveLedger: the volume where the egress proxy writes down what counts belongs to that and to nobody else.
func giveLedger() error {
	info, err := os.Stat(ledgerFolder)
	if err != nil {
		return err
	}
	if int(info.Sys().(*syscall.Stat_t).Uid) == egressUser && info.Mode().Perm() == 0o700 {
		return nil
	}
	return errors.Join(os.Chmod(ledgerFolder, 0o700), os.Chown(ledgerFolder, egressUser, egressUser))
}

// nobodys is a setting that no program knows, and that comes after all others in the alphabet.
const nobodys = prefix + "ZZZ_ASKED_ONLY"

// askServer has the server's program read its settings, and gives what it says if one of them is wrong.
func askServer(e env) string {
	c := exec.Command("/confine", "-landlock", "any", "-filter", "server", "-ro", keysFolder, "--", "/diamondback")
	c.Env = append(e.serverEnvironment(exists(keysFolder+"/rotation-keys-before")), nobodys+"=1")
	var said bytes.Buffer
	c.Stdout, c.Stderr = &said, &said
	done := make(chan error, 1)
	if err := c.Start(); err != nil {
		return fmt.Sprintf("the server's program doesn't start: %v", err)
	}
	go func() { done <- c.Wait() }()
	select {
	case <-done:
	case <-time.After(30 * time.Second):
		c.Process.Kill()
		return "the server's program says nothing about its settings"
	}
	last := ""
	lines := bufio.NewScanner(&said)
	for lines.Scan() {
		if text, ok := strings.CutPrefix(lines.Text(), "diamondback: "); ok {
			last = text
		} else if last == "" {
			last = lines.Text()
		}
	}
	if last == "there is no setting "+nobodys {
		return ""
	}
	return orElse(last, "the server's program ended without a word. "+c.ProcessState.String())
}

// hadData is there once the data folder has had something in it.
const hadData = keysFolder + "/there-are-data"

// rememberedKey is outside of KEYS_FOLDER, in a volume of Docker's own: which rotation key this project has. If the disk with the keys isn't there, Docker puts an empty folder in its place, and
// if the data are on that disk too, nothing else says that there ever was one.
const rememberedKey = "/remembers/rotation-key-sha256"

// remembersAt is that, and another place in a test.
var remembersAt = rememberedKey

func sumOfKey(folder string) (string, error) {
	text, err := os.ReadFile(filepath.Join(folder, "rotation-key"))
	sum := sha256.Sum256(bytes.TrimSpace(text))
	return hex.EncodeToString(sum[:]), err
}

// remembers says why no new rotation key may be made, if there was one before.
func remembers(file, folder, data string) error {
	// With data there makeKeys refuses it itself.
	if exists(folder+"/rotation-key") || !exists(file) || exists(data+"/store") {
		return nil
	}
	return errors.New("KEYS_FOLDER has no rotation-key, and this project had one. IS THE DISK THERE? If it is: bring back your copy of the keys. Nobody can make that one anew, and without it no account from here can ever move away. " +
		"If there never was an account here, and you mean to begin anew: docker compose down --volumes, which forgets it and touches neither data nor keys")
}

// remember writes down which one it is. One that somebody has put in its place on purpose is that from then on.
func remember(file, folder string) error {
	sum, err := sumOfKey(folder)
	if err != nil {
		return err
	}
	if was, _ := os.ReadFile(file); string(was) == sum+"\n" {
		return nil
	} else if len(was) > 0 {
		log.Print("note   rotation-key is another one than before. The DIDs of accounts that were made with the old one still name that")
	}
	if err := os.WriteFile(file, []byte(sum+"\n"), 0o644); err != nil {
		return err
	}
	return syncFolder(filepath.Dir(file))
}

// alone waits until no other setup is at these keys, for as long as the one before may take. Where a folder can't be locked it goes on without.
func alone(folder string) (end func()) {
	f, err := os.Open(folder)
	if err != nil {
		return func() {}
	}
	for range 100 {
		if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); !errors.Is(err, syscall.EWOULDBLOCK) {
			break
		}
		time.Sleep(200 * time.Millisecond)
	}
	return func() { f.Close() }
}

// isNewAndEmpty: whether nobody has given it to the server's user yet, and nothing is in it.
func isNewAndEmpty(path string) bool {
	info, err := os.Stat(path)
	entries, wrong := os.ReadDir(path)
	return err == nil && wrong == nil && len(entries) == 0 && int(info.Sys().(*syscall.Stat_t).Uid) != owner
}

func exists(path string) bool { _, err := os.Lstat(path); return err == nil }

func sameDisk(a, b string) bool {
	var one, two syscall.Stat_t
	return syscall.Stat(a, &one) == nil && syscall.Stat(b, &two) == nil && one.Dev == two.Dev
}

// missingFeatures are what a program from Rattle's compiler uses and this processor lacks (docs/MEMORY-SAFETY.md). It would end at the first of them, without a word.
func missingFeatures() (missing []string) {
	text, err := os.ReadFile("/proc/cpuinfo")
	if err != nil {
		return nil
	}
	for line := range strings.Lines(string(text)) {
		if name, flags, ok := strings.Cut(line, ":"); ok && strings.TrimSpace(name) == "flags" {
			has := strings.Fields(flags)
			for _, one := range [][2]string{{"pni", "SSE3"}, {"ssse3", "SSSE3"}, {"sse4_1", "SSE4.1"}, {"sse4_2", "SSE4.2"}, {"popcnt", "POPCNT"}, {"abm", "LZCNT"}, {"bmi1", "BMI1"}, {"bmi2", "BMI2"}, {"avx", "AVX"}, {"avx2", "AVX2"}, {"fma", "FMA"}} {
				if !slices.Contains(has, one[0]) {
					missing = append(missing, one[1])
				}
			}
			return missing
		}
	}
	return nil
}

// ---- The keys

// Each is 32 random bytes as hex. The first is the one that can't be made anew, so it is made first: if only that is there, a start was cut off, or somebody has brought their own.
var allKeys = []string{"rotation-key", "session-secret", "admin-password", "backup-key"}

// makeKeys makes those that are missing, if it does no harm that they are new, and never touches one that is there.
func makeKeys(folder, data string, hasBackup bool) (made []string, err error) {
	var there, missing []string
	for _, name := range allKeys {
		path := filepath.Join(folder, name)
		text, err := os.ReadFile(path)
		if errors.Is(err, fs.ErrNotExist) {
			missing = append(missing, name)
			continue
		} else if err != nil {
			return nil, err
		}
		if len(bytes.TrimSpace(text)) == 0 {
			return nil, fmt.Errorf("the file %s in KEYS_FOLDER is empty. Put your copy of it there", name)
		}
		there = append(there, name)
	}
	hasData := exists(filepath.Join(data, "store")) || exists(filepath.Join(data, "restored")) || exists(filepath.Join(data, "restored.unfinished"))
	for _, name := range missing {
		lost := ""
		switch {
		case name == "rotation-key" && (hasData || len(there) > 0):
			lost = "It speaks for the DIDs of all accounts here, and nobody can make it anew. Bring back your copy. If there is none, read \"The keys\" in docs/DOCKER.md before you do anything else"
		case name == "session-secret" && hasData:
			lost = "Bring back your copy. If there is none, a new one will do, but everybody has to sign in again and all app passwords end. docker compose run --rm setup new-key session-secret"
		case name == "backup-key" && hasData && hasBackup:
			lost = "Without it nobody can read the backup. Bring back your copy. If there is none, make a new one, and the backup begins anew, in the bucket with another DIAMONDBACK_BACKUP_PREFIX and in a folder with another BACKUP_FOLDER, which has to be empty. docker compose run --rm setup new-key backup-key"
		}
		if lost != "" {
			return nil, fmt.Errorf("KEYS_FOLDER has no %s, though %s. %s", name, reasonToWant(hasData, there), lost)
		}
	}
	for _, name := range missing {
		if err := makeKey(filepath.Join(folder, name)); err != nil {
			return made, err
		}
		made = append(made, name)
	}
	for _, one := range inKeys {
		// Also one that somebody has copied here by hand. What else is in there isn't ours.
		path := filepath.Join(folder, one)
		if info, err := os.Lstat(path); err != nil || !info.Mode().IsRegular() {
			continue
		} else if its := info.Sys().(*syscall.Stat_t); int(its.Uid) != owner || info.Mode().Perm()&0o077 != 0 {
			if err := errors.Join(os.Chmod(path, 0o400), os.Chown(path, owner, owner)); err != nil {
				return made, err
			}
		}
	}
	return made, syncFolder(folder)
}

func reasonToWant(hasData bool, there []string) string {
	if hasData {
		return "there are data"
	}
	return "it has " + strings.Join(there, ", ")
}

// makeKey writes a new one, whole or not at all.
func makeKey(path string) error {
	key := make([]byte, 32)
	rand.Read(key)
	key[0] &= 0x7f // as a number it is below the order of both curves
	os.Remove(path + ".new")
	f, err := os.OpenFile(path+".new", os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o400)
	if err != nil {
		return err
	}
	_, err = f.WriteString(hex.EncodeToString(key) + "\n")
	if err := errors.Join(err, f.Sync(), f.Close()); err != nil {
		return err
	}
	// Nobody else makes any, so none can have come there meanwhile. All the same it is looked at once more.
	if exists(path) {
		return fmt.Errorf("%s has just been made by somebody else", path)
	}
	return os.Rename(path+".new", path)
}
