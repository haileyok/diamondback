package proxy

import (
	"net/netip"
	"strings"
)

// Special-purpose ranges that IsPublic refuses on top of what netip already
// names (loopback, private, link-local, multicast, unspecified). They come from
// the IANA special-purpose address registries, and are the ranges that the
// reference's ipaddr.js doesn't call "unicast".
var special = parsePrefixes(
	"0.0.0.0/8",       // this network
	"100.64.0.0/10",   // carrier-grade NAT, also cloud metadata and tailnets
	"192.0.0.0/24",    // IETF protocol assignments
	"192.0.2.0/24",    // documentation
	"192.88.99.0/24",  // 6to4 relays
	"198.18.0.0/15",   // benchmarking
	"198.51.100.0/24", // documentation
	"203.0.113.0/24",  // documentation
	"240.0.0.0/4",     // reserved, and broadcast

	"2001::/23",     // protocol assignments: Teredo, ORCHID, benchmarking
	"2001:db8::/32", // documentation
	"2002::/16",     // 6to4: holds an IPv4 address
	"3fff::/20",     // documentation
)

// Everything global in IPv6 is in here. What isn't (NAT64's 64:ff9b::/96,
// IPv4-compatible ::/96, site-local fec0::/10, ...) is refused without a list.
var globalIPv6 = netip.MustParsePrefix("2000::/3")

func parsePrefixes(texts ...string) []netip.Prefix {
	out := make([]netip.Prefix, len(texts))
	for i, t := range texts {
		out[i] = netip.MustParsePrefix(t)
	}
	return out
}

// IsPublic says whether an address may be connected to.
func IsPublic(a netip.Addr) bool {
	if !a.IsValid() || a.Zone() != "" {
		return false
	}
	a = a.Unmap() // ::ffff:127.0.0.1 is 127.0.0.1
	if a.IsLoopback() || a.IsPrivate() || a.IsLinkLocalUnicast() || a.IsMulticast() || a.IsUnspecified() {
		return false
	}
	if a.Is6() && !globalIPv6.Contains(a) {
		return false
	}
	for _, p := range special {
		if p.Contains(a) {
			return false
		}
	}
	return true
}

// isLocalName is the reference's isLocalHostname (fetch-node/src/unicast.ts):
// names that no public DNS serves.
func isLocalName(host string) bool {
	host = strings.TrimSuffix(host, ".")
	i := strings.LastIndexByte(host, '.')
	if i < 0 {
		return true
	}
	switch strings.ToLower(host[i+1:]) {
	case "test", "local", "localhost", "invalid", "example":
		return true
	}
	return false
}
