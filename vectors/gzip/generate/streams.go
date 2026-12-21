// Writes what Go's compress/gzip and compress/zlib, and klauspost/compress at the version that cocoon has, make of
// ../inputs, for our decoder, in the format of bodies.mjs.
//
// Run it in a module that requires github.com/klauspost/compress v1.19.2:
//
//	go run streams.go INPUTS > ../go.txt
//
// With `read FOLDER` it instead decodes what crates/gzip wrote. Each NAME.gz there has to give NAME.
package main

import (
	"bytes"
	stdgzip "compress/gzip"
	stdzlib "compress/zlib"
	"encoding/base64"
	"fmt"
	"hash/crc32"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/klauspost/compress/gzip"
)

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func read(folder string) {
	paths := must(filepath.Glob(folder + "/*.gz"))
	for _, path := range paths {
		want := must(os.ReadFile(strings.TrimSuffix(path, ".gz")))
		packed := must(os.ReadFile(path))
		for _, open := range []func(io.Reader) (io.Reader, error){
			func(r io.Reader) (io.Reader, error) { return stdgzip.NewReader(r) },
			func(r io.Reader) (io.Reader, error) { return gzip.NewReader(r) },
		} {
			source := bytes.NewReader(packed)
			got := must(io.ReadAll(must(open(source))))
			if !bytes.Equal(got, want) || source.Len() != 0 {
				panic(path + " gives something else")
			}
		}
	}
	fmt.Println("compress/gzip and klauspost/compress decode", len(paths), "files to what went in")
}

func main() {
	if os.Args[1] == "read" {
		read(os.Args[2])
		return
	}
	for _, path := range must(filepath.Glob(os.Args[1] + "/*")) {
		content := must(os.ReadFile(path))
		write := func(name string, open func(io.Writer) (io.WriteCloser, error)) {
			var body bytes.Buffer
			w := must(open(&body))
			must(w.Write(content))
			if err := w.Close(); err != nil {
				panic(err)
			}
			fmt.Printf("%s %d %s # %d %08x\n", name, len(content), base64.StdEncoding.EncodeToString(body.Bytes()), len(content), crc32.ChecksumIEEE(content))
		}
		levels := []int{-2, 1, 5, 9}
		if len(content) > 5000 {
			levels = []int{1}
		}
		for _, level := range levels {
			write("gzip", func(w io.Writer) (io.WriteCloser, error) { return stdgzip.NewWriterLevel(w, level) })
			write("gzip", func(w io.Writer) (io.WriteCloser, error) { return gzip.NewWriterLevel(w, level) })
			write("deflate", func(w io.Writer) (io.WriteCloser, error) { return stdzlib.NewWriterLevel(w, level) })
		}
	}
}
