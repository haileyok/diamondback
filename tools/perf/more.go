package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"time"
)

// Kinds that came after the first measurements: what an app asks for all day beside records, and requests that carry an app's proof.

const (
	manyBlobs = 500
	scope     = "atproto transition:generic"
)

// The preferences of somebody with a few feeds and labelers, 1.6 KB.
func preferences(round, i int) object {
	feeds := []object{{"id": "3l0000000000a", "type": "timeline", "value": "following", "pinned": true}}
	for n := range 6 {
		feeds = append(feeds, object{"id": "3l0000000000" + string(rune('b'+n)), "type": "feed", "pinned": n%2 == 0,
			"value": "at://did:plc:z72i7hdynmk6r22z27h6tvur/app.bsky.feed.generator/feed-" + key(n)})
	}
	labels := []object{}
	for _, name := range []string{"porn", "sexual", "nudity", "graphic-media"} {
		labels = append(labels, object{"$type": "app.bsky.actor.defs#contentLabelPref", "label": name, "visibility": "warn"})
	}
	return object{"preferences": append(labels,
		object{"$type": "app.bsky.actor.defs#savedFeedsPrefV2", "items": feeds},
		object{"$type": "app.bsky.actor.defs#adultContentPref", "enabled": false},
		object{"$type": "app.bsky.actor.defs#interestsPref", "tags": []string{"science", "art", "books", fmt.Sprint(round, " ", i)}},
		object{"$type": "app.bsky.actor.defs#threadViewPref", "sort": "hotness"},
	)}
}

func (s *Server) ask(path, token string, into any) (int64, error) {
	answer, err := s.raw("GET", path, token, "", nil)
	if err != nil {
		return 0, err
	}
	return int64(len(answer)), json.Unmarshal(answer, into)
}

// prepareMore makes what these kinds need beyond the first ones.
func (w *World) prepareMore(s *Server) error {
	a := s.accounts["crowd1"]
	refs := []object{}
	for i := range max(20, manyBlobs/w.divide) {
		answer, err := s.raw("POST", "/xrpc/com.atproto.repo.uploadBlob", a.Access, "text/plain", fmt.Appendf(nil, "a small blob, number %d", i))
		if err != nil {
			return err
		}
		var out struct{ Blob object }
		if err := json.Unmarshal(answer, &out); err != nil {
			return err
		}
		refs = append(refs, out.Blob)
	}
	if _, err := s.post("com.atproto.repo.putRecord", a.Access, object{"repo": a.DID, "collection": files, "rkey": "self", "record": object{"$type": files, "files": refs}}, &written{}); err != nil {
		return err
	}
	s.blobs = len(refs)
	if err := s.letIn(s.accounts["writer"]); err != nil {
		s.app = nil
		fmt.Printf("%s lets no app in: %v\n", s.Name, err)
	}
	return nil
}

func (w *World) more() [][]Kind {
	n := func(count int) int { return max(1, count/w.divide) }
	writer := func(s *Server) *Account { return s.accounts["writer"] }
	session := func(s *Server, size int64, err error, out struct{ Did, Handle string }) (int64, error) {
		if a := writer(s); err == nil && (out.Did != a.DID || out.Handle != a.Handle) {
			err = fmt.Errorf("getSession answered %+v", out)
		}
		return size, err
	}
	saved := map[*Server]object{}
	return [][]Kind{
		{{name: "getSession", requests: n(1000), run: alone(n(1000), func(s *Server, _, _ int) (int64, error) {
			var out struct{ Did, Handle string }
			size, err := s.ask("/xrpc/com.atproto.server.getSession", writer(s).Access, &out)
			return session(s, size, err, out)
		})}},
		{{name: "getSession, OAuth with DPoP", requests: n(200), run: alone(n(200), func(s *Server, _, _ int) (int64, error) {
			var out struct{ Did, Handle string }
			if s.app == nil {
				return 0, errors.New("MethodNotImplemented: it lets no app in")
			}
			answer, err := s.app.ask(s, "GET", "/xrpc/com.atproto.server.getSession", "", s.app.access)
			if err == nil {
				err = json.Unmarshal(answer, &out)
			}
			return session(s, int64(len(answer)), err, out)
		})}},
		{{name: "resolveHandle", requests: n(1000), run: alone(n(1000), func(s *Server, _, _ int) (int64, error) {
			var out struct{ Did string }
			size, err := s.get("/xrpc/com.atproto.identity.resolveHandle?handle="+writer(s).Handle, &out)
			if err == nil && out.Did != writer(s).DID {
				err = fmt.Errorf("resolveHandle answered %+v", out)
			}
			return size, err
		})}},
		{{name: "listBlobs of 500", requests: n(50), run: alone(n(50), func(s *Server, _, _ int) (int64, error) {
			var out struct{ Cids []string }
			size, err := s.get("/xrpc/com.atproto.sync.listBlobs?limit=500&did="+s.accounts["crowd1"].DID, &out)
			if err == nil && len(out.Cids) != s.blobs {
				err = fmt.Errorf("listBlobs gave %d of %d", len(out.Cids), s.blobs)
			}
			return size, err
		})}},
		{
			{name: "putPreferences", requests: n(100), isNeeded: true, run: alone(n(100), func(s *Server, round, i int) (int64, error) {
				saved[s] = preferences(round, i)
				return s.post("app.bsky.actor.putPreferences", writer(s).Access, saved[s], nil)
			})},
			{name: "getPreferences", requests: n(300), run: alone(n(300), func(s *Server, _, _ int) (int64, error) {
				var out struct{ Preferences []object }
				size, err := s.ask("/xrpc/app.bsky.actor.getPreferences", writer(s).Access, &out)
				if want := saved[s]["preferences"].([]object); err == nil && (len(out.Preferences) != len(want) || fmt.Sprint(out.Preferences[6]["tags"]) != fmt.Sprint(want[6]["tags"])) {
					err = fmt.Errorf("getPreferences answered %+v", out)
				}
				return size, err
			})},
		},
		// The harness's AppView says what it was asked. Another thing each time, though ours keeps no answers.
		{{name: "a request to the AppView", requests: n(200), run: alone(n(200), func(s *Server, round, i int) (int64, error) {
			var out struct{ Path, Query string }
			query := fmt.Sprintf("actor=%s&n=%d", writer(s).DID, fresh(round, i))
			size, err := s.ask("/xrpc/app.bsky.actor.getProfile?"+query, writer(s).Access, &out)
			if err == nil && (out.Path != "/xrpc/app.bsky.actor.getProfile" || !strings.Contains(out.Query, fmt.Sprint(fresh(round, i)))) {
				err = fmt.Errorf("the AppView answered %+v", out)
			}
			return size, err
		})}},
		{{name: "listRecords of 100, compressed", requests: n(50), run: alone(n(50), func(s *Server, round, i int) (int64, error) {
			req, err := http.NewRequest("GET", s.URL+"/xrpc/com.atproto.repo.listRecords?limit=100&repo="+s.accounts["big"].DID+"&collection="+posts+"&cursor="+key(100+pick(round, i)%(w.big-100)), nil)
			if err != nil {
				return 0, err
			}
			req.Host = s.Host
			req.Header.Set("X-Forwarded-For", "192.0.2.1")
			req.Header.Set("Accept-Encoding", "gzip")
			res, err := s.client.Do(req)
			if err != nil {
				return 0, err
			}
			defer res.Body.Close()
			answer, err := io.ReadAll(res.Body)
			if err == nil && (res.StatusCode != 200 || res.Header.Get("Content-Encoding") != "gzip" || len(answer) > 30_000) {
				err = fmt.Errorf("listRecords answered %d with %q, %d bytes", res.StatusCode, res.Header.Get("Content-Encoding"), len(answer))
			}
			return int64(len(answer)), err
		})}},
	}
}

// ---- An app that somebody lets in by OAuth, without a document of its own, as a program on their computer

type App struct {
	key                               *ecdsa.PrivateKey
	id, redirect, access, nonce, addr string
	jar                               map[string]string
}

func b64(bytes []byte) string { return base64.RawURLEncoding.EncodeToString(bytes) }

func packed(value any) string {
	text, _ := json.Marshal(value)
	return b64(text)
}

func s256(text string) string {
	sum := sha256.Sum256([]byte(text))
	return b64(sum[:])
}

func (app *App) proof(s *Server, method, path, access string) (string, error) {
	path, _, _ = strings.Cut(path, "?")
	claims := object{"jti": rand.Text(), "htm": method, "htu": "https://" + s.Host + path, "iat": time.Now().Unix()}
	if app.nonce != "" {
		claims["nonce"] = app.nonce
	}
	if access != "" {
		claims["ath"] = s256(access)
	}
	point := app.key.PublicKey
	jwk := object{"kty": "EC", "crv": "P-256", "x": b64(point.X.FillBytes(make([]byte, 32))), "y": b64(point.Y.FillBytes(make([]byte, 32)))}
	text := packed(object{"typ": "dpop+jwt", "alg": "ES256", "jwk": jwk}) + "." + packed(claims)
	sum := sha256.Sum256([]byte(text))
	r, t, err := ecdsa.Sign(rand.Reader, app.key, sum[:])
	if err != nil {
		return "", err
	}
	return text + "." + b64(append(r.FillBytes(make([]byte, 32)), t.FillBytes(make([]byte, 32))...)), nil
}

// ask sends a request with a proof, and again if the server wants its newest nonce in it.
func (app *App) ask(s *Server, method, path, form, access string) ([]byte, error) {
	for try := 0; ; try++ {
		proof, err := app.proof(s, method, path, access)
		if err != nil {
			return nil, err
		}
		head := http.Header{"Dpop": {proof}}
		if access != "" {
			head.Set("Authorization", "DPoP "+access)
		}
		if form != "" {
			head.Set("Content-Type", "application/x-www-form-urlencoded")
		}
		status, answer, headers, err := app.plain(s, method, path, form, head)
		if err != nil {
			return nil, err
		}
		if nonce := headers.Get("Dpop-Nonce"); nonce != "" {
			app.nonce = nonce
		}
		if status < 300 {
			return answer, nil
		}
		if try == 2 || !strings.Contains(string(answer)+headers.Get("Www-Authenticate"), "use_dpop_nonce") {
			return nil, fmt.Errorf("%s %s: %d %.300s", method, path, status, answer)
		}
	}
}

func (app *App) plain(s *Server, method, path, body string, head http.Header) (int, []byte, http.Header, error) {
	req, err := http.NewRequest(method, s.URL+path, strings.NewReader(body))
	if err != nil {
		return 0, nil, nil, err
	}
	req.Host, req.Header = s.Host, head
	req.Header.Set("X-Forwarded-For", "192.0.2.1")
	req.Header.Set("X-Forwarded-Proto", "https")
	req.Header.Set("User-Agent", "Mozilla/5.0")
	cookies := []string{}
	for name, value := range app.jar {
		cookies = append(cookies, name+"="+value)
	}
	if slices.Sort(cookies); len(cookies) > 0 && !strings.HasPrefix(path, "/xrpc/") {
		req.Header.Set("Cookie", strings.Join(cookies, "; "))
	}
	res, err := s.client.Transport.RoundTrip(req) // which follows no redirect
	if err != nil {
		return 0, nil, nil, err
	}
	defer res.Body.Close()
	for _, cookie := range res.Cookies() {
		app.jar[cookie.Name] = cookie.Value
	}
	answer, err := io.ReadAll(res.Body)
	return res.StatusCode, answer, res.Header, err
}

// letIn has the account's owner say yes to a new app on the server's own page, and gets the app its token.
func (s *Server) letIn(a *Account) error {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return err
	}
	app := &App{key: key, redirect: "http://127.0.0.1:8765/", jar: map[string]string{}}
	app.id = "http://localhost?" + url.Values{"redirect_uri": {"http://127.0.0.1/"}, "scope": {scope}}.Encode()
	verifier := strings.ToLower(rand.Text() + rand.Text())
	answer, err := app.ask(s, "POST", "/oauth/par", url.Values{"client_id": {app.id}, "redirect_uri": {app.redirect}, "response_type": {"code"}, "scope": {scope}, "state": {"st"},
		"code_challenge": {s256(verifier)}, "code_challenge_method": {"S256"}}.Encode(), "")
	if err != nil {
		return err
	}
	var pushed struct {
		URI string `json:"request_uri"`
	}
	if err := json.Unmarshal(answer, &pushed); err != nil {
		return err
	}
	place, err := app.yes(s, a, pushed.URI)
	if err != nil {
		return err
	}
	to, err := url.Parse(place)
	if err != nil {
		return err
	}
	code := to.Query().Get("code")
	if fragment, _ := url.ParseQuery(to.Fragment); code == "" {
		code = fragment.Get("code")
	}
	if answer, err = app.ask(s, "POST", "/oauth/token", url.Values{"grant_type": {"authorization_code"}, "client_id": {app.id}, "redirect_uri": {app.redirect},
		"code": {code}, "code_verifier": {verifier}}.Encode(), ""); err != nil {
		return fmt.Errorf("for the code in %q: %w", place, err)
	}
	var tokens struct {
		Access string `json:"access_token"`
	}
	if err := json.Unmarshal(answer, &tokens); err != nil {
		return err
	}
	app.access, s.app = tokens.Access, app
	return nil
}

// yes fills in the server's page, each of which has forms of its own, and says where the browser is sent then.
func (app *App) yes(s *Server, a *Account, uri string) (string, error) {
	origin, query := "https://"+s.Host, url.Values{"client_id": {app.id}, "request_uri": {uri}}.Encode()
	page := func() http.Header {
		return http.Header{"Sec-Fetch-Mode": {"navigate"}, "Sec-Fetch-Dest": {"document"}, "Sec-Fetch-Site": {"cross-site"}, "Accept": {"text/html"}}
	}
	form := func(path string, fields url.Values) (string, error) {
		head := page()
		head.Set("Origin", origin)
		head.Set("Sec-Fetch-Site", "same-origin")
		head.Set("Content-Type", "application/x-www-form-urlencoded")
		status, answer, headers, err := app.plain(s, "POST", path, fields.Encode(), head)
		if err == nil && headers.Get("Location") == "" {
			err = fmt.Errorf("%s answered %d %.300s", path, status, answer)
		}
		return headers.Get("Location"), err
	}
	status, answer, headers, err := app.plain(s, "GET", "/oauth/authorize?"+query, "", page())
	if err != nil {
		return "", err
	}
	if place := headers.Get("Location"); strings.HasPrefix(place, "/account/signin") { // cocoon
		if place, err = form("/account/signin", url.Values{"username": {a.Handle}, "password": {password}, "query_params": {query}}); err != nil {
			return "", err
		}
		if _, _, _, err := app.plain(s, "GET", place, "", page()); err != nil {
			return "", err
		}
		return form("/oauth/authorize", url.Values{"request_uri": {uri}, "did": {a.DID}, "accept_or_reject": {"accept"}})
	}
	if status != 200 {
		return "", fmt.Errorf("the page to sign in: %d %.300s", status, answer)
	}
	if app.jar["csrf-token"] == "" { // ours
		return form("/oauth/authorize", url.Values{"client_id": {app.id}, "request_uri": {uri}, "identifier": {a.Handle}, "password": {password}, "answer": {"allow"}})
	}
	// The reference's page is a program that asks these two.
	call := func(path, token string, body object) (object, error) {
		text, _ := json.Marshal(body)
		head := http.Header{"Content-Type": {"application/json"}, "Origin": {origin}, "Referer": {origin + "/oauth/authorize?" + query}, "X-Csrf-Token": {app.jar["csrf-token"]},
			"Sec-Fetch-Mode": {"same-origin"}, "Sec-Fetch-Site": {"same-origin"}, "Sec-Fetch-Dest": {"empty"}}
		if token != "" {
			head.Set("Authorization", "Bearer "+token)
		}
		status, answer, _, err := app.plain(s, "POST", "/@atproto/oauth-provider/~api"+path, string(text), head)
		var out object
		if err == nil && (status != 200 || json.Unmarshal(answer, &out) != nil) {
			err = fmt.Errorf("%s: %d %.300s", path, status, answer)
		}
		return out, err
	}
	in, err := call("/sign-in", "", object{"locale": "en", "identifier": a.Handle, "password": password, "remember": true})
	if err != nil {
		return "", err
	}
	token, _ := in["ephemeralToken"].(string)
	out, err := call("/consent", token, object{"did": a.DID})
	if err != nil {
		return "", err
	}
	next, _ := out["url"].(string)
	to, err := url.Parse(next)
	if err != nil || next == "" {
		return "", errors.New("no url after the consent")
	}
	head := page()
	head.Set("Sec-Fetch-Site", "same-origin")
	head.Set("Referer", origin+"/oauth/authorize?"+query)
	_, _, headers, err = app.plain(s, "GET", to.RequestURI(), "", head)
	return headers.Get("Location"), err
}
