// Command car reads repository exports with atmos, which is somebody else's code, and says what is in them.
//
// Each line of its input is the path of a CAR and the did:key that has to have signed it. Each line of its output is the DID, the rev, the commit's
// CID, how many records there are, and the SHA-256 of "<key> <cid>\n" for each of them in the tree's order. Or "error" and why.
package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"fmt"
	"os"
	"strings"

	"github.com/jcalabro/atmos/car"
	"github.com/jcalabro/atmos/cbor"
	"github.com/jcalabro/atmos/crypto"
	"github.com/jcalabro/atmos/mst"
	"github.com/jcalabro/atmos/repo"
)

func look(path, signer string) (string, error) {
	file, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	reader, err := car.NewReader(bytes.NewReader(file))
	if err != nil {
		return "", err
	}
	root := reader.Header().Roots[0]
	loaded, commit, err := repo.LoadCompleteFromCAR(bytes.NewReader(file))
	if err != nil {
		return "", err
	}
	key, err := crypto.ParsePublicDIDKey(signer)
	if err != nil {
		return "", err
	}
	if err := commit.VerifySignature(key); err != nil {
		return "", err
	}
	// The same records in a new tree have to give the same root, or the tree isn't the one that its records make.
	count, sum, tree := 0, sha256.New(), mst.NewTree(mst.NewMemBlockStore())
	err = loaded.Tree.Walk(func(key string, cid cbor.CID) error {
		count++
		fmt.Fprintf(sum, "%s %s\n", key, cid.String())
		return tree.Insert(key, cid)
	})
	if err != nil {
		return "", err
	}
	again, err := tree.RootCID()
	if err != nil {
		return "", err
	}
	if again != commit.Data {
		return "", fmt.Errorf("the tree's root is %s and the commit says %s", again.String(), commit.Data.String())
	}
	return fmt.Sprintf("%s %s %s %d %x", commit.DID, commit.Rev, root.String(), count, sum.Sum(nil)), nil
}

func main() {
	lines := bufio.NewScanner(os.Stdin)
	for lines.Scan() {
		path, signer, _ := strings.Cut(lines.Text(), " ")
		answer, err := look(path, signer)
		if err != nil {
			answer = "error " + strings.ReplaceAll(err.Error(), "\n", " ")
		}
		fmt.Println(answer)
	}
}
