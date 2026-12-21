// Command wrong is what a bad new version of the server could be, for deploy/check-update. The linker says which: -X main.what=ends.
package main

import (
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
)

var what string

func main() {
	// The scripts ask each server which settings it knows, and it answers as the real one does (unknown_settings in common.sh).
	if os.Getenv("DIAMONDBACK_ZZZ_ASKED_ONLY") != "" {
		fmt.Fprintln(os.Stderr, "diamondback: there is no setting DIAMONDBACK_ZZZ_ASKED_ONLY")
		os.Exit(1)
	}
	switch what {
	case "ends":
		fmt.Fprintln(os.Stderr, "wrong: the store doesn't open")
		os.Exit(1)
	case "silent":
		time.Sleep(time.Hour)
	case "loses":
		// It destroys whatever it finds, and then all seems to be well but for the accounts.
		filepath.Walk("/data", func(path string, info os.FileInfo, err error) error {
			if err == nil && info.Mode().IsRegular() {
				os.WriteFile(path, []byte("rubbish"), 0o600)
			}
			return nil
		})
		fmt.Fprintln(os.Stderr, "wrong: all is destroyed")
		http.ListenAndServe(os.Getenv("DIAMONDBACK_LISTEN"), http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("Content-Type", "application/json")
			if strings.HasSuffix(r.URL.Path, "describeServer") {
				fmt.Fprintf(w, `{"did":"did:web:%s","availableUserDomains":[]}`, os.Getenv("DIAMONDBACK_HOSTNAME"))
			} else {
				fmt.Fprint(w, `{"repos":[]}`)
			}
		}))
	}
}
