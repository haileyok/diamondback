package proxy

import (
	"fmt"
	"net/http"
	"net/url"
	"slices"
	"strings"
)

// Rule is one kind of request that may go out: these methods, to this host at
// port 443, and to this path. A path that ends in / stands for all below it, with
// any query, and another one for itself alone and without a query. With a ? at its end
// it is for itself alone too, and has to have a query, whichever. The method TXT
// is the question for the host's TXT records, and has no path.
//
// Three rules name nobody. "GET https://*/" is any public host, for what a stranger
// may have us ask: but no host that another rule or Config.ReadOnly has, as those
// are asked for reasons of our own, and no address in place of a name.
// "GET,POST https://*/xrpc/" is the same for what whoever is signed in may have passed on to a
// service of their own choice, such as a chat. And "TXT _lexicon.*" is that label below any name.
//
// "POST https://plc.directory/did:plc:*" is one DID there, whole and with nothing
// behind it: what is written into that directory can never be taken back. Only so
// many of these go out in an hour (Config.Writes).
type Rule struct {
	Methods []string
	Host    string
	Path    string
}

const (
	methodTXT = "TXT"
	anybody   = "*"
	// In a rule for one DID in a directory, in the place of what makes it that one.
	didPath = "/did:plc:*"
	// Below it are the methods of all servers in this network.
	methodsPath = "/xrpc/"
)

// isForAnybody: whether it lets such a request out to a host that no rule names.
func (r Rule) isForAnybody(method, path string) bool {
	return r.Host == anybody && slices.Contains(r.Methods, method) && strings.HasPrefix(path, r.Path)
}

// IsForDIDs says whether it lets out what writes a DID into a directory.
func (r Rule) IsForDIDs() bool { return r.Path == didPath }

// ParseRule reads "GET,HEAD https://plc.directory/" or "TXT _atproto.example.com".
// It takes only what it can compare exactly, so that a mistake is told at the start
// and doesn't become a rule that lets through more, or nothing.
func ParseRule(text string) (Rule, error) {
	methods, target, ok := strings.Cut(text, " ")
	r := Rule{Methods: strings.Split(methods, ",")}
	if !ok {
		return r, fmt.Errorf("%q: want METHOD[,METHOD..] https://HOST/PATH, or TXT NAME", text)
	}
	if methods == methodTXT {
		r.Host = target
		if label, ok := strings.CutSuffix(target, ".*"); ok && len(label) > 1 && label[0] == '_' && isPlainName(label) && !strings.Contains(label, ".") {
			return r, nil
		}
	} else {
		for _, m := range r.Methods {
			if !slices.Contains([]string{http.MethodGet, http.MethodHead, http.MethodPost}, m) {
				return r, fmt.Errorf("%q: the method %q", text, m)
			}
		}
		rest, ok := strings.CutPrefix(target, "https://")
		if !ok {
			return r, fmt.Errorf("%q: only https goes out", text)
		}
		host, path, ok := strings.Cut(rest, "/")
		if !ok {
			return r, fmt.Errorf("%q: the path is missing. / stands for all", text)
		}
		r.Host, r.Path = host, "/"+path
		if r.Path == didPath {
			if methods != http.MethodPost {
				return r, fmt.Errorf("%q: that path is for POST alone", text)
			}
		} else if path = strings.TrimSuffix(path, "?"); strings.ContainsAny(path, "?#%*") || strings.Contains(path, "..") {
			return r, fmt.Errorf("%q: that path can't be compared", text)
		}
		if host == anybody {
			if (methods != http.MethodGet || r.Path != "/") && (methods != http.MethodGet+","+http.MethodPost || r.Path != methodsPath) {
				return r, fmt.Errorf("%q: for any host there are only GET https://*/ and GET,POST https://*%s", text, methodsPath)
			}
			return r, nil
		}
	}
	if !isPlainName(r.Host) || isLocalName(r.Host) {
		return r, fmt.Errorf("%q: %q isn't the name of a public host in small letters", text, r.Host)
	}
	return r, nil
}

// isPlainName: letters, digits, hyphens and underscores between dots, nothing that could be read in two ways.
func isPlainName(name string) bool {
	for _, label := range strings.Split(name, ".") {
		if label == "" || strings.Trim(label, "abcdefghijklmnopqrstuvwxyz0123456789-_") != "" {
			return false
		}
	}
	return true
}

// isPublicName: a plain name with a dot, whose last part begins with a letter. So it is no address, in no way of writing one.
func isPublicName(name string) bool {
	last := name[strings.LastIndexByte(name, '.')+1:]
	return isPlainName(name) && !isLocalName(name) && last[0] >= 'a' && last[0] <= 'z'
}

// didIn: the DID that a path is, or nothing if there is more in it or less. The reference's client escapes its colons.
func didIn(path string) string {
	did := strings.ReplaceAll(strings.ReplaceAll(strings.TrimPrefix(path, "/"), "%3A", ":"), "%3a", ":")
	name, ok := strings.CutPrefix(did, "did:plc:")
	if !ok || len(name) != 24 || strings.Trim(name, "abcdefghijklmnopqrstuvwxyz234567") != "" {
		return ""
	}
	return did
}

// written: the DID that this request writes to a directory, and nothing if it does no such thing. It has passed checkRules.
func (p *Proxy) written(method string, u *url.URL) string {
	host := plain(u.Hostname())
	if method != http.MethodPost || !slices.ContainsFunc(p.cfg.Only, func(r Rule) bool { return r.IsForDIDs() && r.Host == host }) {
		return ""
	}
	return didIn(u.EscapedPath())
}

func plain(host string) string { return strings.TrimSuffix(strings.ToLower(host), ".") }

// checkRules is asked for the request itself and for every redirect.
func (p *Proxy) checkRules(method string, u *url.URL) error {
	// Decoded, and whatever stands around it: nothing else has this name in its path.
	crawl := p.cfg.NoCrawl && strings.Contains(strings.ToLower(u.Path), "requestcrawl")
	if len(p.cfg.Only) == 0 {
		if crawl {
			return fail(ErrTarget, "no relay is asked to come, %s isn't either", u.Host)
		}
		return nil
	}
	host, path := plain(u.Hostname()), u.EscapedPath()
	if path == "" {
		path = "/"
	}
	if port := u.Port(); port == "" || port == "443" {
		// What stands behind a ? is somebody's own choice, and would make each a request of its own.
		whole := u.RawQuery == "" && !u.ForceQuery
		// Whoever gets it could read a path with dots as another one.
		hasDots := strings.Contains(u.Path, "..")
		if !hasDots {
			for _, r := range p.cfg.Only {
				if r.IsForDIDs() {
					if r.Host == host && slices.Contains(r.Methods, method) && whole && didIn(path) != "" {
						return nil
					}
					continue
				}
				if r.Host == host && slices.Contains(r.Methods, method) && (r.Path == path && whole || r.Path == path+"?" && u.RawQuery != "" || !crawl && strings.HasSuffix(r.Path, "/") && strings.HasPrefix(path, r.Path)) {
					return nil
				}
			}
		}
		if !crawl && slices.ContainsFunc(p.cfg.Only, func(r Rule) bool { return r.isForAnybody(method, path) && (r.Path == "/" || !hasDots) }) {
			return p.checkAnybody(host)
		}
	}
	return fail(ErrTarget, "%s to %s is none of the requests that this proxy lets out", method, u.Host)
}

// onlyByName are hosts that no stranger can have us ask, though no rule names them: there is one only where the operator has given the server a key for it.
var onlyByName = []string{"api.yubico.com"}

// checkAnybody is for a host that no rule names, where a stranger may have us ask.
func (p *Proxy) checkAnybody(host string) error {
	if !isPublicName(host) {
		return fail(ErrTarget, "%q isn't the name of a public host", host)
	}
	for _, r := range p.cfg.Only {
		if r.Host == host {
			return fail(ErrTarget, "%s is asked only for what its own rule says", host)
		}
	}
	for _, name := range slices.Concat(p.cfg.ReadOnly, onlyByName) {
		if host == name || strings.HasSuffix(host, "."+name) {
			return fail(ErrTarget, "%s is asked only by a rule of its own", name)
		}
	}
	if p.cfg.Home != nil && !p.cfg.Home().IsValid() {
		return fail(ErrAddress, "nobody knows this home's own address yet, so it can't be refused")
	}
	return nil
}

// mayAskFor is the same for the TXT records of a name.
func (p *Proxy) mayAskFor(name string) bool {
	return len(p.cfg.Only) == 0 || slices.ContainsFunc(p.cfg.Only, func(r Rule) bool {
		if !slices.Contains(r.Methods, methodTXT) {
			return false
		}
		if label, ok := strings.CutSuffix(r.Host, anybody); ok {
			rest, ok := strings.CutPrefix(plain(name), label)
			return ok && isPublicName(rest)
		}
		return r.Host == plain(name)
	})
}
