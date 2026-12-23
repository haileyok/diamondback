package main

import (
	"encoding/binary"
	"errors"
	"fmt"
	"net/netip"
	"syscall"
)

// The fence is a firewall in the network of the containers, made with the kernel's nftables. What it holds, if a program in there is taken over or somebody has
// written the wrong address into a setting of the tunnel:
//
//   - the server reaches nobody but the egress proxy
//   - the egress proxy reaches port 443 and the mail server's, and names. No private address but those that the settings name
//   - cloudflared reaches the server, and Cloudflare's port for tunnels. Not the egress proxy, which would let the whole internet in there
//   - nobody comes in from outside
//
// It is what fence-egress.nft and fence-tunnel.nft are in deploy/, for one network in place of two. So it goes by users. `nft list table inet diamondback` shows it.

// fence says what may go out besides what always may.
type fence struct {
	mailPort uint16           // 0: there is no mail server
	also     []netip.AddrPort // where the egress proxy may go though it is a private address or another port
}

const tableName = "diamondback"

// The same as conformance/egress/proxy/address.go refuses, and what isn't an address of one machine.
var private = []string{"0.0.0.0/8", "10.0.0.0/8", "100.64.0.0/10", "127.0.0.0/8", "169.254.0.0/16", "172.16.0.0/12", "192.0.0.0/24", "192.0.2.0/24", "192.88.99.0/24", "192.168.0.0/16", "198.18.0.0/15",
	"198.51.100.0/24", "203.0.113.0/24", "224.0.0.0/3"}

// Docker's own name server in a network that somebody has made.
const dockerNames = "127.0.0.11/32"

const (
	tcp = 6
	udp = 17
)

// rules are those for what goes out and what comes in. no: what becomes of a connection from the tunnel to a wrong port in here.
func (f fence) rules(no []expression) (out, in [][]expression) {
	lo := name(oifname, "lo")
	accept, drop := verdict(1), verdict(0)
	rule := func(all ...[]expression) (one []expression) {
		for _, some := range all {
			one = append(one, some...)
		}
		return one
	}
	out = append(out,
		rule(established(), accept),
		rule(lo, user(tunnelUser), port(tcp, serverPort), accept),
		rule(lo, user(tunnelUser), port(tcp, tunnelPort), accept),
		rule(lo, user(tunnelUser), to(dockerNames), accept),
		rule(lo, user(tunnelUser), no),
		rule(lo, user(serverUser), to(dockerNames), no),
		rule(lo, accept),
		// Docker asks a name server from in here, as root. None of our programs is that.
		rule(user(0), port(udp, 53), accept),
		rule(user(0), port(tcp, 53), accept),
	)
	for _, one := range f.also {
		out = append(out, rule(user(egressUser), to(netip.PrefixFrom(one.Addr(), one.Addr().BitLen()).String()), port(tcp, one.Port()), accept))
	}
	for _, one := range private {
		out = append(out, rule(to(one), drop))
	}
	ports := []uint16{443, 53}
	if f.mailPort != 0 {
		ports = append(ports, f.mailPort)
	}
	four := meta(nfproto, []byte{2})
	for _, one := range ports {
		out = append(out, rule(user(egressUser), four, port(tcp, one), accept))
	}
	out = append(out,
		rule(user(egressUser), four, port(udp, 53), accept),
		rule(user(tunnelUser), four, port(tcp, edgePort), accept),
		rule(user(tunnelUser), four, port(udp, edgePort), accept),
		rule(user(tunnelUser), four, port(tcp, 53), accept),
		rule(user(tunnelUser), four, port(udp, 53), accept),
	)
	in = append(in, rule(name(iifname, "lo"), accept), rule(established(), accept))
	return out, in
}

// put makes the fence, in the place of an older one. The kernel takes all of it or nothing. A route that leads to a wrong port in here should be told at once. For that the kernel needs a part more, and without
// it whoever comes there waits.
func (f fence) put() error {
	if f.try(refused()) == nil {
		return nil
	}
	return f.try(verdict(0))
}

func (f fence) try(no []expression) error {
	out, in := f.rules(no)
	table := attribute(1, text(tableName))
	messages := [][]byte{
		message(newTable, create, table),
		message(deleteTable, 0, table),
		message(newTable, create, table),
	}
	chain := func(called string, hook uint32, rules [][]expression) {
		messages = append(messages, message(newChain, create, table, attribute(3, text(called)), nested(4, attribute(1, big32(hook)), attribute(2, big32(0))), attribute(5, big32(0)), attribute(7, text("filter"))))
		for _, one := range rules {
			var all [][]byte
			for _, e := range one {
				all = append(all, nested(1, attribute(1, text(e.kind)), nested(2, e.attributes...)))
			}
			messages = append(messages, message(newRule, create|atEnd, table, attribute(2, text(called)), nested(4, all...)))
		}
	}
	chain("out", 3, out)
	chain("in", 1, in)
	chain("through", 2, nil)
	return send(messages)
}

// ---- What a rule is made of

type expression struct {
	kind       string
	attributes [][]byte
}

// What the kernel can say of a packet (enum nft_meta_keys).
const (
	iifname = 6
	oifname = 7
	skuid   = 10
	nfproto = 15
	l4proto = 16
)

func equals(value []byte) expression {
	return expression{"cmp", [][]byte{attribute(1, big32(1)), attribute(2, big32(0)), nested(3, attribute(1, value))}}
}

func meta(key uint32, value []byte) []expression {
	return []expression{{"meta", [][]byte{attribute(1, big32(1)), attribute(2, big32(key))}}, equals(value)}
}

// name compares an interface's whole name, 16 bytes with zeros behind it.
func name(key uint32, is string) []expression {
	whole := make([]byte, 16)
	copy(whole, is)
	return meta(key, whole)
}

func user(number uint32) []expression {
	return meta(skuid, binary.NativeEndian.AppendUint32(nil, number))
}

func port(protocol byte, number uint16) []expression {
	return append(meta(l4proto, []byte{protocol}), part(2, 2, 2), equals(binary.BigEndian.AppendUint16(nil, number)))
}

// part is some bytes of the packet, behind the network's header (1) or the transport's (2).
func part(header, offset, length uint32) expression {
	return expression{"payload", [][]byte{attribute(1, big32(1)), attribute(2, big32(header)), attribute(3, big32(offset)), attribute(4, big32(length))}}
}

func masked(mask []byte) expression {
	return expression{"bitwise", [][]byte{attribute(1, big32(1)), attribute(2, big32(1)), attribute(3, big32(uint32(len(mask)))), nested(4, attribute(1, mask)), nested(5, attribute(1, make([]byte, len(mask))))}}
}

// to is an IPv4 network that the packet goes to.
func to(text string) []expression {
	network := netip.MustParsePrefix(text).Masked()
	address := network.Addr().As4()
	mask := binary.BigEndian.AppendUint32(nil, uint32(uint64(0xffffffff)<<(32-network.Bits())))
	return append(meta(nfproto, []byte{2}), part(1, 16, 4), masked(mask), equals(address[:]))
}

// established: it belongs to a connection that has been let through.
func established() []expression {
	state := binary.NativeEndian.AppendUint32(nil, 1<<1|1<<2)
	isNot := expression{"cmp", [][]byte{attribute(1, big32(1)), attribute(2, big32(1)), nested(3, attribute(1, make([]byte, 4)))}}
	return []expression{{"ct", [][]byte{attribute(1, big32(1)), attribute(2, big32(0))}}, masked(state), isNot}
}

func verdict(code uint32) []expression {
	return []expression{{"immediate", [][]byte{attribute(1, big32(0)), nested(2, nested(2, attribute(1, big32(code))))}}}
}

// refused: as if nobody were at that port.
func refused() []expression {
	return []expression{{"reject", [][]byte{attribute(1, big32(2)), attribute(2, []byte{1})}}}
}

// ---- The kernel's messages (linux/netfilter/nf_tables.h, nfnetlink.h)

const (
	newTable    = 10<<8 | 0
	deleteTable = 10<<8 | 2
	newChain    = 10<<8 | 3
	newRule     = 10<<8 | 6
	begin       = 0x10
	end         = 0x11

	create = syscall.NLM_F_CREATE
	atEnd  = syscall.NLM_F_APPEND
)

func big32(v uint32) []byte { return binary.BigEndian.AppendUint32(nil, v) }
func text(s string) []byte  { return append([]byte(s), 0) }

func attribute(kind uint16, data []byte) []byte {
	b := binary.NativeEndian.AppendUint16(nil, uint16(4+len(data)))
	b = append(binary.NativeEndian.AppendUint16(b, kind), data...)
	return append(b, make([]byte, -len(b)&3)...)
}

func nested(kind uint16, parts ...[]byte) []byte {
	var all []byte
	for _, one := range parts {
		all = append(all, one...)
	}
	return attribute(kind|1<<15, all)
}

// message has no length and no number yet. The 1 is the family of both IPv4 and IPv6.
func message(kind, flags uint16, attributes ...[]byte) []byte {
	b := binary.NativeEndian.AppendUint32(nil, 0)
	b = binary.NativeEndian.AppendUint16(b, kind)
	b = binary.NativeEndian.AppendUint16(b, flags|syscall.NLM_F_REQUEST|syscall.NLM_F_ACK)
	b = append(b, make([]byte, 8)...)
	b = append(b, 1, 0, 0, 0)
	for _, one := range attributes {
		b = append(b, one...)
	}
	return b
}

func around(kind uint16) []byte {
	b := message(kind, 0)
	b[6] &^= syscall.NLM_F_ACK
	b[16] = 0
	binary.BigEndian.PutUint16(b[18:], 10)
	return b
}

// send has the kernel take all of these at once, and waits until it has said yes to each.
func send(messages [][]byte) error {
	s, err := syscall.Socket(syscall.AF_NETLINK, syscall.SOCK_RAW|syscall.SOCK_CLOEXEC, syscall.NETLINK_NETFILTER)
	if err != nil {
		return fmt.Errorf("the kernel has no netfilter: %w", err)
	}
	defer syscall.Close(s)
	if err := syscall.SetsockoptTimeval(s, syscall.SOL_SOCKET, syscall.SO_RCVTIMEO, &syscall.Timeval{Sec: 20}); err != nil {
		return err
	}
	var all []byte
	for i, one := range append(append([][]byte{around(begin)}, messages...), around(end)) {
		binary.NativeEndian.PutUint32(one, uint32(len(one)))
		binary.NativeEndian.PutUint32(one[8:], uint32(i))
		all = append(all, one...)
	}
	if err := syscall.Sendto(s, all, 0, &syscall.SockaddrNetlink{Family: syscall.AF_NETLINK}); err != nil {
		return err
	}
	buffer := make([]byte, 1<<16)
	for waiting := len(messages); waiting > 0; {
		n, _, err := syscall.Recvfrom(s, buffer, 0)
		if err != nil {
			return fmt.Errorf("no answer from the kernel: %w", err)
		}
		answers, err := syscall.ParseNetlinkMessage(buffer[:n])
		if err != nil {
			return err
		}
		for _, one := range answers {
			if one.Header.Type != syscall.NLMSG_ERROR || len(one.Data) < 4 {
				continue
			}
			if code := int32(binary.NativeEndian.Uint32(one.Data)); code != 0 {
				err := syscall.Errno(-code)
				if errors.Is(err, syscall.EPERM) {
					return fmt.Errorf("this container has no right to change its network (NET_ADMIN in compose.yaml): %w", err)
				}
				return fmt.Errorf("the kernel doesn't take rule %d: %w. It may lack nf_tables", one.Header.Seq, err)
			}
			waiting--
		}
	}
	return nil
}
