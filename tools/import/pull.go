package main

import (
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"time"
)

func init() { ways["pull"] = pull }

const ours = "at.hailey.diamondback."

// pull has the server fetch the file from the account's old PDS, which this program plays. That one has no blobs.
func pull(world *World, client *Client, path string, size int64) error {
	world.Old = func(out http.ResponseWriter, r *http.Request) {
		file, err := os.Open(path)
		if r.URL.Path != "/xrpc/com.atproto.sync.getRepo" || err != nil {
			out.Header().Set("Content-Type", "application/json")
			http.Error(out, `{"error":"BlobNotFound","message":"Blob not found"}`, 400)
			return
		}
		defer file.Close()
		out.Header().Set("Content-Type", "application/vnd.ipld.car")
		out.Header().Set("Content-Length", strconv.FormatInt(size, 10))
		io.Copy(out, file)
	}
	begun, err := client.Post(ours+"startPull", nil)
	if err == nil {
		err = begun.Is(200)
	}
	for err == nil {
		var now Answer
		if now, err = client.Get(ours+"getPull", url.Values{}); err != nil {
			break
		}
		how := struct {
			State, Problem string
			Repository     struct{ IsHere bool }
		}{}
		if err = now.Into(&how); err != nil {
			break
		}
		if how.Repository.IsHere {
			// What follows is about the repository.
			stopped, err := client.Post(ours+"stopPull", nil)
			if err != nil {
				return err
			}
			return stopped.Is(200)
		}
		if how.State != "running" || how.Problem != "" {
			return fmt.Errorf("it is %s: %s", how.State, how.Problem)
		}
		time.Sleep(20 * time.Millisecond)
	}
	return err
}
