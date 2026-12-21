package main

import (
	"fmt"
	"log"
	"time"
)

// Does a write get dearer the more writes there were before it?
//
// One account makes a record and deletes it again, over and over. In the first way that is the same record each time, as with a like that is given and
// taken back, so its repository is in the same two states again and again. In the second each record has a key and a text of its own, and the one from
// fifty rounds ago goes, so no state comes back. For each tenth of the writes there is what one of them cost.

func (w *World) toggle(s *Server, writes int) error {
	a := s.accounts["writer"]
	write := func(isCreate bool, n int) error {
		body, method := object{"repo": a.DID, "collection": posts, "rkey": key(n)}, "com.atproto.repo.deleteRecord"
		if isCreate {
			body["record"], method = post(n, 0), "com.atproto.repo.createRecord"
		}
		var out written
		_, err := s.post(method, a.Access, body, &out)
		if err == nil && out.Commit.Rev == "" {
			err = fmt.Errorf("%s answered %+v", method, out)
		}
		return err
	}
	for _, isSame := range []bool{false, true} {
		first := fresh(0, 0)
		if !isSame {
			for n := range behind {
				if err := write(true, first+n); err != nil {
					return err
				}
			}
		}
		costs := ""
		for part := range 10 {
			s.settle()
			s.pin()
			cpu := s.cpu()
			for i := range writes / 20 {
				made, gone := first+500, first+500
				if !isSame {
					at := part*(writes/20) + i
					made, gone = first+behind+at, first+at
				}
				if err := write(true, made); err != nil {
					return err
				}
				if err := write(false, gone); err != nil {
					return err
				}
			}
			s.settle()
			costs += fmt.Sprintf(" %6.0f", float64((s.cpu()-cpu)/time.Microsecond)/float64(writes/20*2))
		}
		if !isSame {
			if _, err := w.apply(s, a, false, first+writes/2, behind); err != nil {
				return err
			}
		}
		log.Printf("%-12s same record: %-5v us per write, for each tenth of %d writes:%s", s.Name, isSame, writes, costs)
	}
	return nil
}
