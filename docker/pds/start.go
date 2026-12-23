package main

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"net"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

// network puts up the fence and then holds the network that the others are in. It lives as long as that does, so the fence is there whenever the network is, also after a restart of the machine,
// when nothing but Docker starts the containers. It reads nothing that anybody sends it.
func network([]string) error {
	e := environment()
	its, err := e.fence()
	if err != nil {
		return fmt.Errorf("HOME_ADDRESSES %w", err)
	}
	says := "the fence stands"
	if err := its.put(); err != nil {
		says = fmt.Sprintf("THERE IS NO FENCE: %v. All the rest holds. But a server or a tunnel that somebody has taken over could reach this machine's own network, "+
			"and a wrong address in the tunnel's settings could open the egress proxy to everybody", err)
	}
	// It has done what it needed rights for.
	if err := dropRights(); err != nil {
		return fmt.Errorf("the rights can't be given back: %w", err)
	}
	l, err := net.Listen("tcp4", fmt.Sprintf("127.0.0.1:%d", fencePort))
	if err != nil {
		return err
	}
	log.Print(says)
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGTERM, syscall.SIGINT)
	go func() { <-stop; os.Exit(0) }()
	for {
		c, err := l.Accept()
		if err != nil {
			time.Sleep(100 * time.Millisecond)
			continue
		}
		c.SetDeadline(time.Now().Add(5 * time.Second))
		io.WriteString(c, says+"\n")
		c.Close()
	}
}

// dropRights takes all capabilities from all threads of this process.
func dropRights() error {
	head := struct {
		version uint32
		pid     int32
	}{0x20080522, 0}
	var none [2]struct{ effective, permitted, inheritable uint32 }
	if _, _, e := syscall.AllThreadsSyscall(syscall.SYS_CAPSET, uintptr(unsafe.Pointer(&head)), uintptr(unsafe.Pointer(&none)), 0); e != 0 {
		return e
	}
	return nil
}

// fenceSays is the line that the network's container has for everybody in there.
func fenceSays() (string, error) {
	c, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", fencePort), 2*time.Second)
	if err != nil {
		return "", err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(2 * time.Second))
	line, err := bufio.NewReader(c).ReadString('\n')
	return strings.TrimSpace(line), err
}

// waitForFence: when Docker starts everything after a restart of the machine, it doesn't wait until the one is ready before it starts the next.
func waitForFence() error {
	var err error
	for range patience * 5 {
		if _, err = fenceSays(); err == nil {
			return nil
		}
		time.Sleep(200 * time.Millisecond)
	}
	return fmt.Errorf("the container of the network says nothing (%w). It has to run before this one: docker compose up -d", err)
}

// confined becomes /confine, which becomes this program's keeper: a list of system calls, and as much of Landlock as the kernel has.
func confined(e env, environment []string, walls []string, program ...string) error {
	arguments := []string{"/confine", "-landlock", "any"}
	if cpus := e["PROCESSORS"]; cpus != "" {
		arguments = append(arguments, "-cpus", cpus)
	}
	arguments = append(append(append(arguments, walls...), "--"), program...)
	return fmt.Errorf("/confine: %w", syscall.Exec("/confine", arguments, environment))
}

func port16(n uint16) string { return strconv.Itoa(int(n)) }

func egress([]string) error {
	e := environment()
	if err := waitForFence(); err != nil {
		return err
	}
	also, err := e.also()
	if err != nil {
		return fmt.Errorf("HOME_ADDRESSES %w", err)
	}
	walls := []string{"-filter", "go", "-ro", "/etc", "-rw", ledgerFolder, "-listen", strconv.Itoa(egressPort), "-connect", "443", "-connect", "53"}
	if n := e.mailPort(); n != 0 {
		walls = append(walls, "-connect", port16(n))
	}
	for _, one := range also {
		walls = append(walls, "-connect", port16(one.Port()))
	}
	mail, err := e.mailURL()
	if err != nil {
		return fmt.Errorf("SMTP_HOST %w", err)
	}
	its := []string{"EGRESS_SMTP_URL=" + mail}
	if file := e["SSL_CERT_FILE"]; file != "" {
		its = append(its, "SSL_CERT_FILE="+file)
		walls = append(walls, "-ro", file)
	}
	return confined(e, its, walls, append([]string{"/egress"}, e.egressArguments()...)...)
}

func (e env) serverWalls() []string {
	walls := []string{"-filter", "server", "-rw", dataFolder, "-ro", keysFolder, "-connect", strconv.Itoa(egressPort)}
	if e["BACKUP_FOLDER"] != "" {
		walls = append(walls, "-rw", backupFolder)
	}
	return walls
}

func server([]string) error {
	e := environment()
	if err := waitForFence(); err != nil {
		return err
	}
	if err := isAtHome(e); err != nil {
		return err
	}
	if err := begins(e); err != nil {
		return err
	}
	if e["BACKUP_FOLDER"] != "" && !isOwn(backupFolder) {
		// The server goes on without it, and says so all the time.
		log.Printf("BACKUP_FOLDER (%s) DOESN'T BELONG TO THE SERVER'S USER, SO THERE IS NO BACKUP IN IT. Is its disk there? Once it is: docker compose restart server", e["BACKUP_FOLDER"])
	}
	environment := e.serverEnvironment(exists(keysFolder + "/rotation-keys-before"))
	return confined(e, environment, append(e.serverWalls(), "-listen", strconv.Itoa(serverPort)), "/diamondback")
}

// isAtHome: whether the data folder is the one that setup has made ready. After a restart of the machine setup doesn't run, and if the disk isn't there yet Docker puts an empty folder in its place.
// A server that began anew in there would have the name and the keys of this one, and no account.
func isAtHome(e env) error {
	var disk syscall.Statfs_t
	if err := syscall.Statfs(dataFolder, &disk); err != nil {
		return err
	}
	its, _ := mounted(dataFolder)
	data := folder{dataFolder, "DATA_FOLDER", e["DATA_FOLDER"]}
	if _, why := data.kind(int64(uint32(disk.Type)), its); why != "" && e["ANY_FILE_SYSTEM"] != "true" {
		return errors.New(why)
	}
	if !isOwn(dataFolder) {
		return fmt.Errorf("DATA_FOLDER (%s) doesn't belong to the server's user. Is its disk there? If it is: docker compose up -d, which puts that right", data.at)
	}
	if exists(hadData) && !exists(dataFolder+"/store") {
		return fmt.Errorf("DATA_FOLDER (%s) is empty, and this server has had data, or its keys are older than this folder. IS THE DISK THERE? If the data are lost: docker compose run --rm do restore. If you mean to begin anew with these keys: remove the file %s in KEYS_FOLDER",
			data.at, filepath.Base(hadData))
	}
	return nil
}

func isOwn(folder string) bool {
	var its syscall.Stat_t
	return syscall.Stat(folder, &its) == nil && int(its.Uid) == os.Getuid()
}

// byHand runs one of the program's own commands about backups in the server's place. Those that change the data want a server that is stopped, and find out themselves if it isn't: it has the store locked.
func byHand(words []string) error {
	e := environment()
	if len(words) == 0 {
		return errors.New("which command? back, to the data from before an update (docs/DOCKER.md) | restore [--before 2026-12-22T03:12:00Z] .. | check-backup | clean-backup | renumber .. | refetch [ACCOUNT ..] (docs/BACKUPS.md)")
	}
	if words[0] != "renumber" && words[0] != "back" && !e.hasBackup() {
		return errors.New(".env names no backup: BACKUP_FOLDER, or DIAMONDBACK_BACKUP_BUCKET and what goes with it")
	}
	if err := waitForFence(); err != nil {
		return err
	}
	switch words[0] {
	case "back":
		return back(e, words[1:])
	case "restore":
		return restore(e, words[1:])
	case "renumber", "refetch":
		if err := begins(e); err != nil {
			return err
		}
		// The folder is always the same here.
		words = append([]string{words[0], dataFolder}, words[1:]...)
		if words[0] == "renumber" {
			words = append(append([]string{"renumber"}, words[2:]...), dataFolder)
		}
	}
	return confined(e, e.serverEnvironment(false), e.serverWalls(), append([]string{"/diamondback"}, words...)...)
}

// What a restore has said at its end, from before it begins until somebody has been told: its status and its last line. The data may only be put where they belong by the next try.
const restoreSaid = dataFolder + "/restore-said"

// restore makes the data anew from the backup, in an empty data folder. If it is cut off the same command goes on. The last line and the status say whether all is there.
func restore(e env, words []string) error {
	const coming = dataFolder + "/restored"
	if exists(coming) || exists(restoreSaid) && exists(theStore) {
		return lift(coming, dataFolder)
	}
	entries, err := os.ReadDir(dataFolder)
	if err != nil {
		return err
	}
	for _, one := range entries {
		if name := one.Name(); name != "restored.unfinished" && name != "lost+found" && name != filepath.Base(lastStart) && name != filepath.Base(restoreSaid) && name != filepath.Base(restoreSaid)+".new" {
			return fmt.Errorf("DATA_FOLDER (%s) has data already, and a backup is restored into an empty one, so that nothing is lost. If a server still runs with it, leave it as it is. Name another one in .env, such as DATA_FOLDER=./data-restored", e["DATA_FOLDER"])
		}
	}
	// If this is cut off right behind the program's end, nobody has heard how that was.
	if err := writeWhole(restoreSaid, []byte("cut off\n"), 0o600); err != nil {
		return err
	}
	arguments := []string{"-landlock", "any"}
	arguments = append(append(arguments, e.serverWalls()...), "--", "/diamondback", "restore")
	c := exec.Command("/confine", append(append(arguments, words...), coming)...)
	c.Env = e.serverEnvironment(false)
	var said bytes.Buffer
	c.Stdout, c.Stderr = io.MultiWriter(os.Stdout, &said), io.MultiWriter(os.Stderr, &said)
	err = c.Run()
	var ended *exec.ExitError
	status := 0
	if errors.As(err, &ended) {
		status = ended.ExitCode()
	} else if err != nil {
		return err
	}
	switch status {
	case 0, 2, 4:
		if err := writeWhole(restoreSaid, fmt.Appendf(nil, "%d %s\n", status, lastLine(said.String())), 0o600); err != nil {
			return err
		}
	case 3:
		// They are good for a look, and no server may begin with them.
		const early = dataFolder + "/restored-too-early"
		if err := os.Rename(coming, early); err != nil {
			return err
		}
		return fmt.Errorf("THE OLD SERVER STILL RUNS. What has come is in %s, for a look. Stop the old one for good. Then empty DATA_FOLDER, and do this once more", early)
	default:
		return errors.New("nothing is restored yet, and the last line says why. The same command goes on with what has come")
	}
	// The first start then sees if this one has another name.
	if was := regexp.MustCompile(`IS THERE, as (\S+) was at`).FindSubmatch(said.Bytes()); was != nil {
		if err := (last{hostname: string(was[1])}).write(lastStart); err != nil {
			return err
		}
	}
	return lift(coming, dataFolder)
}

func lastLine(text string) string {
	text = strings.TrimSpace(text)
	return strings.TrimPrefix(strings.TrimSpace(text[strings.LastIndexByte(text, '\n')+1:]), "restore: ")
}

// lift puts what has come into the data folder itself, where the server looks for it, and says how the restore was. A folder that Docker has mounted can't be replaced.
func lift(from, data string) error {
	if exists(from) {
		entries, err := os.ReadDir(from)
		if err != nil {
			return err
		}
		for _, one := range entries {
			if err := rename(filepath.Join(from, one.Name()), filepath.Join(data, one.Name())); err != nil {
				return err
			}
		}
		if err := inOrder(func() error { return os.Remove(from) }, func() error { return syncFolder(data) }); err != nil {
			return err
		}
	}
	log.Print("the data are where they belong")
	note := filepath.Join(data, filepath.Base(restoreSaid))
	text, err := os.ReadFile(note)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	status, line, _ := strings.Cut(strings.TrimSpace(string(text)), " ")
	const then = "To go on with them as they are: docker compose up -d"
	switch status {
	case "0":
		log.Print("ALL IS THERE. Now: docker compose up -d")
		err = nil
	case "2":
		err = withStatus{fmt.Errorf("A KEY ISN'T THE ONE THAT THE OLD SERVER HAD. The lines above say which, and what it is for. Look for the right one before you go on (%s). %s", line, then), 2}
	case "4":
		err = withStatus{fmt.Errorf("NOT ALL IS THERE: %s. docs/BACKUPS.md, \"At three in the morning\", says what that means. %s", strings.TrimSuffix(line, "."), then), 4}
	default:
		err = withStatus{errors.New("NOBODY KNOWS WHETHER ALL IS THERE, as this was cut off just when it was about to say so. To hear it, restore once more into another empty DATA_FOLDER. " + then), 4}
	}
	// Whoever comes later is about to do something else.
	if wrong := os.Remove(note); wrong != nil && !errors.Is(wrong, fs.ErrNotExist) {
		return errors.Join(err, wrong)
	}
	return err
}

func checkBackup(words []string) error {
	e := environment()
	if !e.hasBackup() {
		return errors.New("there is no backup: BACKUP_FOLDER, or DIAMONDBACK_BACKUP_BUCKET and what goes with it, in .env")
	}
	return confined(e, e.serverEnvironment(false), e.serverWalls(), append([]string{"/diamondback", "check-backup"}, words...)...)
}
