package main

import (
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"strings"
)

// The ways in which a file gets to the server.
var ways = map[string]func(*World, *Client, string, int64) error{
	"plain":  func(_ *World, client *Client, path string, size int64) error { return plain(client, path, size) },
	"pieces": func(_ *World, client *Client, path string, size int64) error { return pieces(client, path, size) },
}

func plain(client *Client, path string, size int64) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	answer, err := read(client.Ask("POST", "com.atproto.repo.importRepo", file, size, "application/vnd.ipld.car"))
	if err != nil {
		return err
	}
	fmt.Printf("the limit that is nearest: %s of %s left\n", answer.Header.Get("RateLimit-Remaining"), answer.Header.Get("RateLimit-Policy"))
	return answer.Is(200)
}

// PIECE is what goes through a proxy that takes 100 MB at once.
const PIECE = 90_000_000

// pieces sends the file in several requests, as draft-ietf-httpbis-resumable-upload has it. An empty first one asks for the place.
func pieces(client *Client, path string, size int64) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	place := client.base + "com.atproto.repo.importRepo"
	send := func(method string, from, length int64, kind string, more map[string]string) (Answer, error) {
		request, err := http.NewRequest(method, place, io.NewSectionReader(file, from, length))
		if err != nil {
			return Answer{}, err
		}
		request.ContentLength = length
		for name, value := range map[string]string{"X-Forwarded-For": client.address, "Authorization": "Bearer " + client.Token, "Content-Type": kind, "Upload-Draft-Interop-Version": "11"} {
			request.Header.Set(name, value)
		}
		for name, value := range more {
			request.Header.Set(name, value)
		}
		return read(client.http.Do(request))
	}
	begun, err := send("POST", 0, 0, "application/vnd.ipld.car", map[string]string{"Upload-Complete": "?0", "Upload-Length": strconv.FormatInt(size, 10)})
	if err != nil {
		return err
	}
	if err := begun.Is(201); err != nil {
		return err
	}
	place = strings.TrimSuffix(client.base, "/xrpc/") + begun.Header.Get("Location")
	for from := int64(0); ; {
		length := min(PIECE, size-from)
		is, wanted := "?0", 204
		if from+length == size {
			is, wanted = "?1", 200
		}
		answer, err := send("PATCH", from, length, "application/partial-upload", map[string]string{"Upload-Complete": is, "Upload-Offset": strconv.FormatInt(from, 10)})
		if err != nil {
			return err
		}
		if err := answer.Is(wanted); err != nil {
			return err
		}
		if from += length; from == size {
			return nil
		}
		if here := answer.Header.Get("Upload-Offset"); here != strconv.FormatInt(from, 10) {
			return fmt.Errorf("%d bytes were sent, and it has %s", from, here)
		}
	}
}
