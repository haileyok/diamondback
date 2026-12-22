# Every program is built before (deploy/build), so nothing runs or is fetched here,
# except cloudflared's image, which is fixed by its digest. All images start from
# nothing: no shell, no libc, no package manager. --chmod also applies to the folders that a COPY makes, so /etc comes
# as a tree with its own rights.
#
# Users: 10001 the server, 10002 the relay, 10003 the egress proxy, 10004 cloudflared.
# The folders are here for their owners: a new volume takes them over.

FROM scratch AS base
COPY --chown=10001:10001 --chmod=0700 empty/ /data/
COPY --chown=10001:10001 --chmod=0700 empty/ /secrets/
# Where the backups go if that is a folder of this machine (BACKUP_FOLDER).
COPY --chown=10001:10001 --chmod=0700 empty/ /backup/
# The relay listens in the first, and group 10012 may connect; the egress proxy in the second, for 10013.
COPY --chown=10002:10012 --chmod=0750 empty/ /in/
COPY --chown=10003:10013 --chmod=0750 empty/ /out/
COPY --chown=10004:10004 --chmod=0700 empty/ /tunnel/
COPY --chmod=0555 confine /confine
ENTRYPOINT ["/confine"]

FROM base AS server
COPY --chmod=0555 diamondback /diamondback
USER 10001:10001

FROM base AS relay
COPY --chmod=0555 relay /relay
USER 10002:10012

FROM base AS egress
COPY etc/ /etc/
COPY --chmod=0555 egress /egress
USER 10003:10013

# Not part of what runs: first start, questions from this machine, canaries.
FROM base AS tools
COPY --chmod=0555 tools /tools
USER 10001:10001

# The server's image with somebody else in the server's place. The setuid copy
# is there so that there is something to gain rights with.
FROM server AS attack
COPY --chmod=0555 tools /diamondback
COPY --chmod=4755 tools /setuid
# The egress proxy with its check of addresses taken out, for the control.
COPY --chmod=0555 egress-open /egress-open

# 2026.12.2
FROM cloudflare/cloudflared@sha256:1984c699f48667554b8249e4f4953bf3d217ec20a9f6974a3770fb79712087e4 AS cloudflared

FROM base AS tunnel
COPY etc/ /etc/
COPY --from=cloudflared --chmod=0555 /usr/local/bin/cloudflared /cloudflared
USER 10004:10012
