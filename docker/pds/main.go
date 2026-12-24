// Command pds is what the containers of docker/compose.yaml start with, and what their keeper types:
//
//	pds setup                        looks at the settings and the folders, and makes the keys if there are none
//	pds network                      puts up the fence, and then holds the network that all others are in
//	pds server                       becomes the server, behind confine
//	pds egress                       becomes the egress proxy, behind confine
//	pds do COMMAND ..                one of the program's own commands about backups, with a server that is stopped (docs/BACKUPS.md),
//	                                 or `back`, to the data from before an update (copies.go)
//	pds new-key NAME ..              another key in the place of one, as after a break-in (newkey.go)
//
//	pds invite [USES]                makes an invite code
//	pds account HANDLE EMAIL         makes an account, and says its password
//	pds password HANDLE|DID          gives somebody a new password
//	pds yubikey [HANDLE|DID [--remove [KEY]]]  who has a YubiKey, or takes those away that somebody has lost
//	pds mail ADDRESS                 sends a mail, to see whether that works
//	pds state                        how all of it is, as far as it can be seen from here. The status is 1 if something needs somebody
//	pds check-backup ..              whether the backup could be restored now
//	pds keys                         the secrets, to keep a copy elsewhere
//	pds ask [METHOD] PATH [JSON]     one of the operator's requests: /operator/identities, or com.atproto.admin.getAccountInfo?did=..
//
//	pds health server|egress|network for Docker
package main

import (
	"errors"
	"fmt"
	"log"
	"os"
	"strings"
)

// The users of the containers, as compose.yaml has them. The fence knows them by their numbers.
const (
	serverUser = 10001
	egressUser = 10003
	tunnelUser = 65532
)

// The ports, all on loopback of the one network.
const (
	fencePort  = 2580
	serverPort = 2583
	egressPort = 2584
	tunnelPort = 20241 // where cloudflared says how it is
	edgePort   = 7844  // where it goes
)

// How long a program waits for the one before it.
const patience = 60

func main() {
	log.SetFlags(0)
	name, rest := "", []string(nil)
	if len(os.Args) > 1 {
		name, rest = os.Args[1], os.Args[2:]
	}
	log.SetPrefix(name + ": ")
	commands := map[string]func([]string) error{
		"setup": setup, "network": network, "server": server, "egress": egress, "do": byHand,
		"invite": invite, "account": account, "password": password, "yubikey": yubikey, "mail": mail, "state": state, "check-backup": checkBackup, "keys": keys, "health": health, "ask": askByHand, "new-key": newKey,
	}
	command, ok := commands[name]
	if !ok {
		fmt.Fprintln(os.Stderr, "pds invite [USES] | account HANDLE EMAIL | password HANDLE | yubikey [HANDLE [--remove [KEY]]] | mail ADDRESS | state | check-backup [--within MINUTES] [--all] | keys | ask [METHOD] PATH [JSON]")
		os.Exit(2)
	}
	if err := command(rest); err != nil {
		if !errors.Is(err, errSaid) {
			log.Print(err)
		}
		status := 1
		if its := (withStatus{}); errors.As(err, &its) {
			status = its.status
		}
		os.Exit(status)
	}
}

// withStatus is an error that whoever has started the command knows by its number, as BACKUPS.md has them.
type withStatus struct {
	error
	status int
}

// errSaid ends a command that has said already what is wrong.
var errSaid = errors.New("")

// env is what a container was told.
type env map[string]string

func environment() env {
	e := env{}
	for _, one := range os.Environ() {
		if name, value, _ := strings.Cut(one, "="); value != "" {
			e[name] = value
		}
	}
	return e
}
