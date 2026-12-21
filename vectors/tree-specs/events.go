// Writes events as atmos does: a line of JSON for each #commit or #sync, on the standard input, gives its frame in hex.
// It is built in vectors/tree, whose go.mod names atmos: make.sh does so.
package main

import (
	"bufio"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"log"
	"os"

	"github.com/jcalabro/atmos/api/comatproto"
	"github.com/jcalabro/atmos/cbor"
)

type event interface {
	UnmarshalJSON([]byte) error
	MarshalCBOR() ([]byte, error)
}

func main() {
	lines := bufio.NewScanner(os.Stdin)
	lines.Buffer(nil, 1<<24)
	for lines.Scan() {
		var kind struct {
			Commit json.RawMessage `json:"commit"`
		}
		if err := json.Unmarshal(lines.Bytes(), &kind); err != nil {
			log.Fatal(err)
		}
		var it event = &comatproto.SyncSubscribeRepos_Commit{}
		name := "#commit"
		if kind.Commit == nil {
			it, name = &comatproto.SyncSubscribeRepos_Sync{}, "#sync"
		}
		if err := it.UnmarshalJSON(lines.Bytes()); err != nil {
			log.Fatal(err)
		}
		body, err := it.MarshalCBOR()
		if err != nil {
			log.Fatal(err)
		}
		// The header, which atmos only reads: {"t": name, "op": 1}
		frame := cbor.AppendTextKey(append([]byte{}, 0xa2), "t")
		frame = cbor.AppendText(frame, name)
		frame = cbor.AppendUint(cbor.AppendTextKey(frame, "op"), 1)
		fmt.Println(hex.EncodeToString(append(frame, body...)))
	}
}
