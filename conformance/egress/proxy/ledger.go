package proxy

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
)

// ledger has when each thing went out of which only so many may. With a file it is on the disk before anything goes, so a proxy that is ended, by whatever fills its memory
// or by its keeper, and starts anew counts on where the last one was.
//
// The file has a line for each: what it was, when in Unix seconds, and for whom, if that counts too.
type ledger struct {
	path string // "": only for as long as this process lives

	mu   sync.Mutex
	kept []entry // the oldest first
	// The file is there and can't be read. Then as much went out as may until that is too long ago to count.
	lost  time.Time
	fails bool // the last time that it was to be written, and then nothing goes
}

// ofLoss is the line that says when the file couldn't be read, for whoever starts after that.
const ofLoss = "lost"

type entry struct {
	what string
	at   time.Time
	whom string // or nothing
}

// bound is how often in this time.
type bound struct {
	most   int
	within time.Duration
}

// longest is how long an entry can count.
const longest = 24 * time.Hour

func openLedger(path string, now time.Time) (*ledger, error) {
	l := &ledger{path: path}
	if path == "" {
		return l, nil
	}
	text, err := os.ReadFile(path)
	if err == nil {
		l.kept, err = readEntries(string(text), now)
	}
	if err == nil {
		l.kept = slices.DeleteFunc(l.kept, func(e entry) bool {
			if e.what == ofLoss {
				l.lost = e.at
			}
			return e.what == ofLoss
		})
	} else if errors.Is(err, fs.ErrNotExist) {
		err = nil
	} else {
		l.lost = now
		err = fmt.Errorf("%s can't be read, so nobody knows how much went out lately: %w. Until that is long enough ago nothing goes that has a limit", path, err)
	}
	// Whoever runs this hears now if it can't be written, and not when somebody wants to sign up.
	if wrong := l.save(); wrong != nil {
		err = errors.Join(err, fmt.Errorf("%s CAN'T BE WRITTEN, AND UNTIL IT CAN NOTHING GOES OUT THAT HAS A LIMIT: %w", path, wrong))
	}
	return l, err
}

func readEntries(text string, now time.Time) (all []entry, err error) {
	for line := range strings.Lines(text) {
		words := strings.Fields(line)
		if len(words) != 2 && len(words) != 3 || !strings.HasSuffix(line, "\n") {
			return nil, errors.New("a line isn't one of ours")
		}
		seconds, err := strconv.ParseInt(words[1], 10, 64)
		if err != nil {
			return nil, errors.New("a time isn't one")
		}
		one := entry{what: words[0], at: time.Unix(seconds, 0)}
		if len(words) == 3 {
			one.whom = words[2]
		}
		// The clock was ahead then. It mustn't count for longer than others.
		if one.at.After(now) {
			one.at = now
		}
		all = append(all, one)
	}
	return all, nil
}

// take writes down one more, and says which it is by the first of these bounds. If one of them is reached it is 0, and in how long the next may go. An error means that it can't be written down, and then
// nothing may go either.
func (l *ledger) take(what, whom string, now time.Time, bounds []bound) (nth int, wait time.Duration, err error) {
	return l.takeFor(what, whom, now, bounds, nil)
}

// takeFor also looks at how many went to the same one.
func (l *ledger) takeFor(what, whom string, now time.Time, bounds, each []bound) (nth int, wait time.Duration, err error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	reached := func(bounds []bound, whom string) (first int) {
		for i, one := range bounds {
			if !l.lost.IsZero() && now.Sub(l.lost) < one.within {
				wait = max(wait, one.within-now.Sub(l.lost))
				continue
			}
			count, oldest := 0, now
			for _, e := range l.kept {
				if e.what == what && (whom == "" || e.whom == whom) && now.Sub(e.at) < one.within {
					if count == 0 {
						oldest = e.at
					}
					count++
				}
			}
			if count >= one.most {
				wait = max(wait, one.within-now.Sub(oldest))
			}
			if i == 0 {
				first = count + 1
			}
		}
		return first
	}
	nth = reached(bounds, "")
	reached(each, whom)
	if wait > 0 {
		return 0, wait.Round(time.Second), nil
	}
	was := l.kept
	l.kept = append(l.recent(now), entry{what, now, whom})
	if err := l.save(); err != nil {
		l.kept = was
		return 0, 0, err
	}
	return nth, 0, nil
}

// recent are those that can still count, in a slice of their own.
func (l *ledger) recent(now time.Time) (all []entry) {
	for _, e := range l.kept {
		if now.Sub(e.at) < longest {
			all = append(all, e)
		}
	}
	return all
}

// giveBack forgets the one that was taken at this moment, as it surely hasn't gone out.
func (l *ledger) giveBack(what, whom string, at time.Time) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for i, e := range l.kept {
		if e.what == what && e.whom == whom && e.at.Equal(at) {
			l.kept = append(append([]entry(nil), l.kept[:i]...), l.kept[i+1:]...)
			// If this fails, the one that comes after us counts it.
			l.save()
			return
		}
	}
}

// says is how it is with the file, in a word.
func (l *ledger) says() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.fails {
		l.save() // The disk may have room again.
	}
	switch {
	case l.path == "":
		return "none"
	case l.fails:
		return "can't be written"
	}
	return "kept"
}

func (l *ledger) count(what string, now time.Time, within time.Duration) (count int) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, e := range l.kept {
		if e.what == what && now.Sub(e.at) < within {
			count++
		}
	}
	return count
}

// save puts all of it into the place of what there was, and is back when that is on the disk.
func (l *ledger) save() (err error) {
	if l.path == "" {
		return nil
	}
	defer func() { l.fails = err != nil }()
	var b bytes.Buffer
	if !l.lost.IsZero() {
		fmt.Fprintf(&b, "%s %d\n", ofLoss, l.lost.Unix())
	}
	for _, e := range l.kept {
		fmt.Fprintf(&b, "%s %d", e.what, e.at.Unix())
		if e.whom != "" {
			b.WriteString(" " + e.whom)
		}
		b.WriteByte('\n')
	}
	f, err := os.OpenFile(l.path+".new", os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o600)
	if err != nil {
		return err
	}
	_, err = f.Write(b.Bytes())
	if err := errors.Join(err, f.Sync(), f.Close()); err != nil {
		return err
	}
	if err := os.Rename(l.path+".new", l.path); err != nil {
		return err
	}
	folder, err := os.Open(filepath.Dir(l.path))
	if err != nil {
		return err
	}
	defer folder.Close()
	return folder.Sync()
}
