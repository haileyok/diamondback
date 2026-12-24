package main

import (
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"syscall"
	"unicode"
)

// last is what the server's last start was with. It is among the data, so it goes with them: to a copy, and to nobody who begins with other data. The server's user writes it, and so whoever has
// taken over the server can change it. Nothing here is a wall against them.
type last struct {
	hostname     string
	program      string // its SHA-256
	image        string
	backupFolder string
	hasYubico    bool // now, or at some time before
}

const (
	lastStart = dataFolder + "/last-start"
	theStore  = dataFolder + "/store"
)

func readLast(path string) (l last, err error) {
	// setup reads it as root, and there could be a link in its place.
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			err = nil
		}
		return l, err
	}
	defer f.Close()
	text, err := io.ReadAll(io.LimitReader(f, 64<<10))
	if err != nil {
		return l, err
	}
	for line := range strings.Lines(string(text)) {
		name, value, _ := strings.Cut(strings.TrimSpace(line), " ")
		value = printable(value)
		switch name {
		case "hostname":
			l.hostname = value
		case "program":
			l.program = value
		case "image":
			l.image = value
		case "backup-folder":
			l.backupFolder = value
		case "yubico":
			l.hasYubico = value == "true"
		}
	}
	return l, nil
}

// asRead is how readLast gives this value.
func asRead(value string) string { return printable(strings.TrimSpace(value)) }

// printable: these words come to stand in what setup says, and whoever has taken over the server can write them. No control character of theirs reaches a terminal, and no long text.
func printable(text string) string {
	if len(text) > 4096 {
		text = text[:4096]
	}
	return strings.Map(func(r rune) rune {
		if !unicode.IsPrint(r) {
			return '?'
		}
		return r
	}, text)
}

func (l last) write(path string) error {
	text := fmt.Sprintf("hostname %s\nprogram %s\nimage %s\nbackup-folder %s\nyubico %t\n", l.hostname, l.program, l.image, l.backupFolder, l.hasYubico)
	return writeWhole(path, []byte(text), 0o600)
}

// inOrder does one after the other, and none behind one that has failed. (errors.Join would do them all, as its arguments are there before it.)
func inOrder(steps ...func() error) error {
	for _, step := range steps {
		if err := step(); err != nil {
			return err
		}
	}
	return nil
}

// writeWhole puts a file into the place of another one, which is there until the new one is on the disk.
func writeWhole(path string, text []byte, mode os.FileMode) error {
	os.Remove(path + ".new")
	f, err := os.OpenFile(path+".new", os.O_WRONLY|os.O_CREATE|os.O_EXCL, mode)
	if err != nil {
		return err
	}
	_, err = f.Write(text)
	if err := errors.Join(err, f.Sync(), f.Close()); err != nil {
		return err
	}
	if err := os.Rename(path+".new", path); err != nil {
		return err
	}
	return syncFolder(path[:strings.LastIndexByte(path, '/')])
}

// now is what a server that starts here is with.
func (e env) now() last {
	return last{hostname: e.server("HOSTNAME"), program: ownProgram(), image: e["IMAGE"], backupFolder: asRead(e["BACKUP_FOLDER"]), hasYubico: e.hasYubico()}
}

// next is what comes after this one. A backup's folder that somebody has taken out of .env stays known, as they may go on without it only until its disk is there again. So does it that this server has asked Yubico.
func (l last) next(e env) last {
	now := e.now()
	now.backupFolder = orElse(now.backupFolder, l.backupFolder)
	now.hasYubico = now.hasYubico || l.hasYubico
	return now
}

// ownProgram is the SHA-256 of the server's program in this image, as docker/build has written it down.
func ownProgram() string {
	text, _ := os.ReadFile("/program")
	for line := range strings.Lines(string(text)) {
		if sum, ok := strings.CutPrefix(line, "sha256 "); ok {
			return strings.TrimSpace(sum)
		}
	}
	return "unknown"
}

// renamed says what it means that the server has another name than before, unless somebody means it.
func (l last) renamed(e env) string {
	name := e.server("HOSTNAME")
	before := strings.FieldsFunc(e.server("HOSTNAMES_BEFORE"), func(r rune) bool { return r == ',' || r == ' ' })
	if l.hostname == "" || l.hostname == name || slices.Contains(before, l.hostname) {
		return ""
	}
	return fmt.Sprintf("%sHOSTNAME is %s, and until now this server was %s. The directory has the old name for each account here, and so have the relays: with another one nobody finds these accounts any more, until each DID was changed. "+
		"If that is a mistake, write the old one. If you mean it, write %sHOSTNAMES_BEFORE=%s as well, and go on with \"Another address\" in docs/DOCKER.md", prefix, name, l.hostname, prefix, l.hostname)
}

// yubicoIsGone: accounts may have YubiKeys that this server can't check any more. They don't fall back to the password.
func (l last) yubicoIsGone(e env) string {
	if !l.hasYubico || e.hasYubico() {
		return ""
	}
	return fmt.Sprintf("%sYUBICO_ID and %sYUBICO_KEY aren't set, and they were. WHOEVER HAS A YUBIKEY CAN'T SIGN IN until they are again. Who that is: docker exec diamondback pds yubikey", prefix, prefix)
}

// backupIsGone: the last server had its backups in this folder, and now that is empty and belongs to nobody of ours: Docker has made it, as the disk isn't there.
func (l last) backupIsGone(e env) string {
	at := e["BACKUP_FOLDER"]
	if at == "" || l.backupFolder != asRead(at) || !isNewAndEmpty(backupFolder) {
		return ""
	}
	return fmt.Sprintf("BACKUP_FOLDER (%s) is empty, and this server's backup was there. IS THE DISK THERE? Without it a new backup would begin on the disk beneath, and fill that. "+
		"If you mean to begin a new one in there: chown %d:%d %s", at, serverUser, serverUser, at)
}
