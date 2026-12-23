# Conformance

cocoon's harness (`conformance/` in cocoon, a PDS in Go) sends the same requests to the reference PDS and to a second server, and
reports every difference that a client could see. `run.sh` puts diamondback in the second place, without changing the harness.

**The harness isn't published yet**: github.com/haileyok/cocoon has no `conformance/` so far. Whatever compares this server with the reference needs it:
`run.sh`, `tools/rig/conform.py`, `tools/rig/round.sh`, `tools/perf/run.sh`, and in `tools/surface/` admin.py, apps.py, appview.py, bodies.py and elsewhere.py. All other tests
go without. `COCOON` says where cocoon is (tools/paths.sh).

SERVER is a program that `tools/rig/build.py --real store build` has made, `$RIG/target/debug/diamondback` (`RIG` is `~/.cache/diamondback/rig/build` if you don't set it):

```sh
./run.sh diff SERVER                                              # fresh pair, every scenario
./run.sh diff SERVER M1                                           # those that M1 has to pass: milestones/M1.txt
./run.sh diff SERVER -run 'repo/'                                 # some of them
./run.sh start SERVER; ./run.sh restart SERVER; ./run.sh stop     # a pair to look at by hand
```

`milestones/` divides the harness's scenarios by the last milestone that they need; docs/SURFACE.md says which endpoints those are. A
scenario that the harness gains is named at the start of a run until it is in a list.

`allow.yaml` has the differences that we keep on purpose, beyond those of the harness's own list. Each has its reason in docs/SURFACE.md.

It works in a copy, in `SCRATCH`. The built reference is used where it is, and only read. The pair is called `diamondback` and
listens on 127.0.0.1:28100-28103 (`CONF_NAME`, `CONF_PORT`). `run.sh` says at its top where it looks for the harness and the reference. `diff` leaves it running, as the harness does: `stop` it afterwards.

## How diamondback fits in cocoon's slot

The harness copies one file into a container, runs it with cocoon's commands and `COCOON_*` variables, and publishes port 3001.
Diamondback has no such commands, listens on loopback only, and has no TLS. `slot/` bridges that, so none of it
gets into the server: one file that holds the server in its tail, and when it is run

- makes the key files that the harness asks for,
- turns `COCOON_*` into `DIAMONDBACK_*` (the table is `names` in `slot/main.go`; `COCOON_ENV="DIAMONDBACK_X=y"` passes straight through),
  and sets `DIAMONDBACK_PLC_WRITES=true` and `DIAMONDBACK_ANY_SERVICE=true` if the directory is the harness's own (`https://plc.ZONE` for a
  server `NAME.ZONE`) and no other,
- tells it that `X-Forwarded-For` names each request's client (`DIAMONDBACK_CLIENT_HEADER`): the harness stands where the proxy in front would,
  and sends that. `run.sh` adds it to the harness's few requests that have none, since the server refuses those,
- runs the egress proxy in its own process, with the harness's throwaway CA from `SSL_CERT_FILE`,
- copies bytes between the published port and the server's, half-closed connections and resets included,
- passes SIGTERM on, and ends with the server's exit status.

`slot/standin` is a small server that takes diamondback's place, to try the harness and the slot by themselves:

```sh
go build -o /tmp/standin ./slot/standin && ./run.sh start /tmp/standin
curl -G 127.0.0.1:28101/fetch --data-urlencode url=https://plc.zz/_health
```

The harness's own pre-check (`cmd/check`) makes two OAuth requests. `run.sh` ignores those two for our side, and stops at anything else.

That the server gets to no private address is tried by `tools/surface/elsewhere.py`: it puts a listener on 127.0.0.1:443, sees that it hears,
and then that it hears nothing from the server.

## The way out: egress/

The server sends plain HTTP to `DIAMONDBACK_EGRESS` and names the target in the request line. The protocol is in the package comment of
`egress/proxy/proxy.go`. In short:

| Request header | Meaning | Default |
|---|---|---|
| `Egress-Timeout-Ms` | until the answer's headers; at most 5 minutes | 10,000 |
| `Egress-Max-Body` | bytes of the answer. Longer ones end in a broken connection, never in a short body that looks whole | none |
| `Egress-Redirects` | how many to follow, for GET and HEAD | 0 |

| `Egress-Error` | Status | |
|---|---|---|
| `bad-target` | 502 | not https, no host, or credentials in the URL |
| `no-such-name`, `dns-failure` | 502 | it doesn't exist; the lookup failed |
| `forbidden-address` | 502 | private, loopback, link-local or otherwise not public. If one address of a name is, the name is refused |
| `connect-failure`, `tls-failure`, `upstream-failure` | 502 | |
| `timeout` | 504 | |
| `too-large`, `bad-redirect` | 502 | |

An answer without `Egress-Error` came from the target, which can't forge that header. `GET /dns/txt?name=N` gives `{"records":[...]}`,
where a name without records has an empty list and a lookup that failed is an error. Nobody is asked about a local name (.test, .local
and so on): it has no records. A client writes such requests to the proxy itself as `http://egress/dns/txt?name=N`.

`GET http://egress/state` says how the proxy is, without a word about whom anybody has asked: `{"home":"known","mail":true,"mailsHour":2,"mailsDay":9,"mostHour":50,"mostDay":200,"writes":1,"mostWrites":20,"ledger":"kept","underWay":0}`.

**What has a limit** are writes to a PLC directory (in an hour, for all together) and mails (in an hour and in a day, and a fifth of that to one address). With a ledger, `deploy/egress -ledger FILE`, each is written down and on the disk before it goes out, so a proxy that is ended and starts anew counts on. If the file can't be written nothing of it goes, and if it can't be read, as if
the limit had just been reached. Above it the answer is `Egress-Error: busy` with a 503, and a mail counts also if the mail server refuses it or the caller doesn't wait, but not if that server couldn't be reached. A mail's address is in the file only as the beginning of its SHA-256.

**What goes to the backup's bucket** waits in memory until the bucket has it, so that it can be sent once more on another connection. All together take 256 MB at the most. The next waits for its turn, as long as its own time allows, and then hears `busy`, upon which the server sends it again.

`POST http://egress/mail` with `{"from":..,"to":..,"subject":..,"text":..}` sends one mail and gives 204 once the mail server has it. The
server's URL is in `EGRESS_SMTP_URL`, or in the file that `EGRESS_SMTP_URL_FILE` names: `smtp://user:password@host:587`, or `smtps://` for
TLS from the start. So diamondback never has the password. Without STARTTLS nothing goes to another machine. Four more values of
`Egress-Error` are for this: `no-mail-server` if there is no URL, `mail-server-refused` if it takes nothing from us (its answer to EHLO, AUTH or MAIL
FROM), `no-such-mailbox` if it said so (a 5xx to RCPT TO with the status 5.1.1, 5.1.2, 5.1.3, 5.1.6 or 5.1.10), and `mail-refused` if it didn't want
this mail for another reason, or gave none. Neither the log nor the answer has an address or the text.

Addresses are checked after the one lookup of each connection, again in the socket's own terms at connect time, and for every redirect.
In production it is `egress -listen 127.0.0.1:2584`. It has no authentication, so it refuses to listen anywhere but on loopback.

`go test -race ./...` runs the tests. They were checked by breaking each guard in turn: every one of 13 broken copies was caught.
