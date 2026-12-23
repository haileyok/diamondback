package main

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

// The next rotation key, until somebody says that they have a copy of it.
const nextRotationKey = "rotation-key.next"

// Those of which somebody has said that no DID names them any more. The server isn't told of this file. It could read it, like all of this folder, so it is to go one day.
const keysThatAreOver = "rotation-keys-over"

// newKey puts another key into the place of one, in the container of setup, which is the only one that may write there: docker compose run --rm setup new-key NAME. The server takes it when it starts.
func newKey(words []string) error {
	usage := errors.New("setup new-key session-secret | admin-password | backup-key | rotation-key [--copied | --done]")
	if len(words) == 0 || !slices.Contains(allKeys, words[0]) || len(words) > 2 || len(words) == 2 && words[0] != "rotation-key" {
		return usage
	}
	name, step := words[0], strings.Join(words[1:], "")
	defer alone(keysFolder)()
	switch name {
	case "session-secret", "admin-password":
		if err := replaceKey(keysFolder, name); err != nil {
			return err
		}
		if name == "session-secret" {
			log.Print("there is a new session-secret. With it everybody has to sign in again, and all app passwords end")
		} else {
			log.Print("there is a new admin-password")
		}
	case "backup-key":
		if err := newBackupKey(keysFolder); err != nil {
			return err
		}
		log.Print("there is a new backup-key. The backups until now can be read only with the old one, which is in backup-keys-before now. The backup begins anew with this one, and wants a place of its own, as it takes what the old key has written for a stranger's: another " + prefix +
			"BACKUP_PREFIX in .env for the bucket, and another, empty BACKUP_FOLDER for a folder. Whoever has both needs both. Until the new one is whole there is only the old one")
	case "rotation-key":
		return newRotationKey(keysFolder, step, usage)
	}
	return goOn()
}

// newBackupKey: only once the old one is kept there may be another in its place.
func newBackupKey(folder string) error {
	if err := addTo(folder, "backup-keys-before", "backup-key"); err != nil {
		return fmt.Errorf("the old backup-key can't be kept, so it stays the one: %w", err)
	}
	return replaceKey(folder, "backup-key")
}

func goOn() error {
	log.Print("Now copy the keys once more, and then: docker compose up -d && docker compose restart server")
	return nil
}

// newRotationKey: nobody can make this one anew, and once the DIDs name it, it is the only one that can change them. So it is shown first, and only used when somebody says that they have a copy.
func newRotationKey(folder, step string, usage error) error {
	next, before := filepath.Join(folder, nextRotationKey), filepath.Join(folder, "rotation-keys-before")
	switch step {
	case "":
		if !exists(next) {
			if err := makeKey(next); err != nil {
				return err
			}
			if err := inOrder(func() error { return os.Chown(next, owner, owner) }, func() error { return syncFolder(folder) }); err != nil {
				return err
			}
		}
		text, err := os.ReadFile(next)
		if err != nil {
			return err
		}
		fmt.Printf("%s\n", bytes.TrimSpace(text))
		log.Print("this will be the new rotation-key, and nobody uses it yet. COPY IT to where you have the others. Whoever loses it can never again change the DIDs that name it. Then: docker compose run --rm setup new-key rotation-key --copied")
		return nil
	case "--copied":
		if !exists(next) {
			return errors.New("there is no new one yet: docker compose run --rm setup new-key rotation-key")
		}
		if err := addTo(folder, "rotation-keys-before", "rotation-key"); err != nil {
			return err
		}
		if err := inOrder(func() error { return os.Rename(next, filepath.Join(folder, "rotation-key")) }, func() error { return syncFolder(folder) }, func() error { return remember(remembersAt, folder) }); err != nil {
			return err
		}
		log.Print("the server signs with the new one from its next start on, and with the old one where a DID doesn't know the new one yet. That each DID gets to know it is the next step: \"Other keys\" in docs/DOCKER.md")
		log.Print("Now: docker compose restart server")
		return nil
	case "--done":
		if !exists(before) {
			return errors.New("there is no rotation key from before")
		}
		// Only the server can say whether a DID still names one of them, and nobody can ask it from here. So they are put where it doesn't look, and nothing is lost if this came too early.
		if err := addTo(folder, keysThatAreOver, "rotation-keys-before"); err != nil {
			return err
		}
		if err := os.Remove(before); err != nil {
			return err
		}
		log.Print("the server forgets the old rotation keys with its next start: docker compose restart server. They are in " + keysThatAreOver + " now. If an account is `locked` then, this came too early: " +
			"give that file the name rotation-keys-before again, and restart the server. Remove it once no DID names one of them")
		return syncFolder(folder)
	}
	return usage
}

// addTo keeps what is in the file `name` in the file of those from before, one on each line, and each only once.
func addTo(folder, file, name string) error {
	present, err := os.ReadFile(filepath.Join(folder, name))
	if errors.Is(err, fs.ErrNotExist) {
		return nil // It is lost.
	} else if err != nil {
		return err
	}
	path := filepath.Join(folder, file)
	was, err := os.ReadFile(path)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	keys := strings.Fields(strings.ReplaceAll(string(was), ",", " "))
	for _, one := range slices.Backward(strings.Fields(strings.ReplaceAll(string(present), ",", " "))) {
		if !slices.Contains(keys, one) {
			keys = append([]string{one}, keys...)
		}
	}
	return inOrder(func() error { return writeWhole(path, []byte(strings.Join(keys, "\n")+"\n"), 0o400) }, func() error { return os.Chown(path, owner, owner) })
}

func replaceKey(folder, name string) error {
	path := filepath.Join(folder, name)
	made := path + ".made"
	os.Remove(made)
	if err := makeKey(made); err != nil {
		return err
	}
	return inOrder(func() error { return os.Chown(made, owner, owner) }, func() error { return os.Rename(made, path) }, func() error { return syncFolder(folder) })
}
