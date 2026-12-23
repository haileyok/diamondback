package main

import "testing"

// A kernel that knows less holds less, and never something that a later one doesn't.
func TestKnown(t *testing.T) {
	last := attributes{}
	for version := range 9 {
		all, missing := known(version)
		if all.files&last.files != last.files || all.net&last.net != last.net || all.scoped&last.scoped != last.scoped {
			t.Errorf("%d has %v, and the one before %v", version, all, last)
		}
		if whole := all == (attributes{allFiles, bindTCP | connectTCP, scopes}); whole != (missing == "") || whole != (version >= 6) {
			t.Errorf("%d: %v, and %q is missing", version, all, missing)
		}
		if (version < 2) != (all == (attributes{})) {
			t.Errorf("%d: %v", version, all)
		}
		last = all
	}
}
