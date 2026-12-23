// Command others is what the network of docker/rehearsal/run.py needs besides tools/moves/internet:
//
//	others FOLDER NAMES FROM=TO..
//
// It answers for names at 1.1.1.1, as the egress proxy asks there, which address this home has (whoami.cloudflare), and passes all other questions on to NAMES. It takes mails at ports 465 and 587,
// with TLS and only from who knows the password, hands them on to the one at 127.0.0.1:25, and writes its authority into FOLDER/mail-ca.pem. And it passes on what comes to FROM, an
// address with a port, to TO, which is one too or unix:PATH.
package main

import (
	"bufio"
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/binary"
	"encoding/pem"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/smtp"
	"os"
	"path/filepath"
	"strings"
	"time"
)

const (
	home     = "198.17.0.7"
	whoami   = "\x06whoami\x0acloudflare\x00\x00\x10\x00\x03"
	mailName = "smtp.network.dev"
	// With what a URL or a .env can get wrong
	user     = "postbox@network.dev"
	password = "$ome p@ss/w:rd #1%"
)

func main() {
	log.SetFlags(0)
	log.SetPrefix("others: ")
	if len(os.Args) < 3 {
		log.Fatal("usage: others FOLDER NAMES FROM=TO..")
	}
	folder, ended := os.Args[1], make(chan error)
	run := func(one func() error) { go func() { ended <- one() }() }
	names, err := net.ListenPacket("udp4", "1.1.1.1:53")
	check(err)
	over, err := net.Listen("tcp4", "1.1.1.1:53")
	check(err)
	run(func() error { return questions(names, os.Args[2]+":53") })
	run(func() error { return questionsOver(over, os.Args[2]+":53") })
	papers, err := authority(folder)
	check(err)
	first, err := tls.Listen("tcp4", ":465", papers)
	check(err)
	later, err := net.Listen("tcp4", ":587")
	check(err)
	run(func() error { return mails(first, nil) })
	run(func() error { return mails(later, papers) })
	for _, one := range os.Args[3:] {
		from, to, _ := strings.Cut(one, "=")
		l, err := net.Listen("tcp4", from)
		check(err)
		run(func() error { return lead(l, to) })
	}
	log.Print("ready")
	log.Fatal(<-ended)
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

// ---- Names

func answer(question []byte, ask func([]byte) []byte) []byte {
	if len(question) > 12 && string(question[12:]) == whoami {
		a := append([]byte{question[0], question[1], 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0}, question[12:]...)
		return append(append(a, 0xc0, 12, 0, 16, 0, 3, 0, 0, 0, 0, 0, byte(len(home)+1), byte(len(home))), home...)
	}
	return ask(question)
}

func questions(names net.PacketConn, further string) error {
	buffer := make([]byte, 1500)
	for {
		n, from, err := names.ReadFrom(buffer)
		if err != nil {
			return err
		}
		question := bytes.Clone(buffer[:n])
		go names.WriteTo(answer(question, func(q []byte) []byte {
			c, err := net.Dial("udp4", further)
			if err != nil {
				return nil
			}
			defer c.Close()
			c.SetDeadline(time.Now().Add(5 * time.Second))
			c.Write(q)
			got := make([]byte, 1500)
			n, _ := c.Read(got)
			return got[:n]
		}), from)
	}
}

func questionsOver(l net.Listener, further string) error {
	message := func(c net.Conn) []byte {
		var size [2]byte
		if _, err := io.ReadFull(c, size[:]); err != nil {
			return nil
		}
		text := make([]byte, binary.BigEndian.Uint16(size[:]))
		io.ReadFull(c, text)
		return text
	}
	send := func(c net.Conn, text []byte) {
		c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(text))), text...))
	}
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go func() {
			defer c.Close()
			c.SetDeadline(time.Now().Add(20 * time.Second))
			for question := message(c); question != nil; question = message(c) {
				send(c, answer(question, func(q []byte) []byte {
					to, err := net.Dial("tcp4", further)
					if err != nil {
						return nil
					}
					defer to.Close()
					send(to, q)
					return message(to)
				}))
			}
		}()
	}
}

// ---- Mails

func mails(l net.Listener, later *tls.Config) error {
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go take(c, later)
	}
}

func take(c net.Conn, later *tls.Config) {
	defer func() { c.Close() }()
	c.SetDeadline(time.Now().Add(time.Minute))
	lines := bufio.NewReader(c)
	say := func(text string) { fmt.Fprintf(c, "%s\r\n", text) }
	secure, known, from, to := later == nil, false, "", ""
	say("220 " + mailName)
	for {
		line, err := lines.ReadString('\n')
		if err != nil {
			return
		}
		verb, rest, _ := strings.Cut(strings.TrimSpace(line), " ")
		switch verb = strings.ToUpper(verb); {
		case verb == "EHLO" && secure:
			say("250-" + mailName)
			say("250 AUTH PLAIN")
		case verb == "EHLO":
			say("250-" + mailName)
			say("250 STARTTLS")
		case verb == "STARTTLS" && !secure:
			say("220 go on")
			over := tls.Server(c, later)
			if err := over.Handshake(); err != nil {
				log.Print("a mail's TLS: ", err)
				return
			}
			c, lines, secure = over, bufio.NewReader(over), true
		case verb == "AUTH" && secure:
			_, text, _ := strings.Cut(rest, " ")
			said, _ := base64.StdEncoding.DecodeString(text)
			if known = string(said) == "\x00"+user+"\x00"+password; !known {
				say("535 5.7.8 the name or the password is wrong")
				continue
			}
			say("235 welcome")
		case verb == "QUIT":
			say("221 bye")
			return
		case !known:
			say("530 5.7.0 sign in first")
		case verb == "MAIL" && !strings.Contains(rest, "network.dev>"):
			say("553 5.7.1 this address isn't yours")
		case verb == "MAIL":
			from = address(rest)
			say("250 yes")
		case verb == "RCPT":
			to = address(rest)
			say("250 yes")
		case verb == "DATA":
			say("354 go on")
			var mail bytes.Buffer
			for {
				line, err := lines.ReadString('\n')
				if err != nil {
					return
				}
				if line == ".\r\n" {
					break
				}
				mail.WriteString(strings.TrimPrefix(line, "."))
			}
			if err := smtp.SendMail("127.0.0.1:25", nil, from, []string{to}, mail.Bytes()); err != nil {
				log.Print("a mail: ", err)
				say("451 no")
				return
			}
			say("250 taken")
		default:
			say("250 yes")
		}
	}
}

func address(text string) string {
	_, text, _ = strings.Cut(text, "<")
	text, _, _ = strings.Cut(text, ">")
	return text
}

func authority(folder string) (*tls.Config, error) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	paper := &x509.Certificate{SerialNumber: big.NewInt(time.Now().UnixNano()), Subject: pkix.Name{CommonName: mailName}, DNSNames: []string{mailName}, NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(48 * time.Hour),
		IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign | x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	signed, err := x509.CreateCertificate(rand.Reader, paper, paper, &key.PublicKey, key)
	if err != nil {
		return nil, err
	}
	err = os.WriteFile(filepath.Join(folder, "mail-ca.pem"), pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: signed}), 0o644)
	return &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{signed}, PrivateKey: key}}}, err
}

// ---- And from here to there

func lead(l net.Listener, to string) error {
	network := "tcp"
	if path, ok := strings.CutPrefix(to, "unix:"); ok {
		network, to = "unix", path
	}
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go func() {
			defer c.Close()
			further, err := net.Dial(network, to)
			if err != nil {
				return
			}
			defer further.Close()
			go func() {
				io.Copy(further, c)
				if half, ok := further.(interface{ CloseWrite() error }); ok {
					half.CloseWrite()
				}
			}()
			io.Copy(c, further)
			if half, ok := c.(interface{ CloseWrite() error }); ok {
				half.CloseWrite()
			}
			// What the other way still brings goes with it.
		}()
	}
}
