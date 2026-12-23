# The image for docker/compose.yaml. docker/build makes it, and says why a file isn't taken.
#
# The server's program comes from outside, from a folder with the files `diamondback` and `program`, and nobody changes a byte of it. All else is in Go and is built here, without a network.
# What runs starts from nothing: no shell, no libc, no package manager.

# Also on a machine of another kind it makes programs for x86-64.
FROM --platform=$BUILDPLATFORM golang:1.27.5-alpine@sha256:8a75a689dd0c842764e6df05ff6d8a06fd2c2824f3668352f747bef28e6b39fa AS built
ENV GOOS=linux GOARCH=amd64 CGO_ENABLED=0 GOTOOLCHAIN=local GOPROXY=off GOFLAGS="-mod=mod -trimpath -buildvcs=false"
WORKDIR /src
COPY conformance/go.mod conformance/
COPY conformance/egress conformance/egress
COPY deploy/go.mod deploy/
COPY deploy/backlog deploy/backlog
COPY deploy/confine deploy/confine
COPY deploy/egress deploy/egress
COPY docker/go.mod docker/
COPY docker/pds docker/pds
RUN --network=none cd deploy && go build -ldflags='-s -w -buildid=' -o /out/ ./confine ./egress && cd ../docker && go build -ldflags='-s -w -buildid=' -o /out/ ./pds
# Whether it is the program that somebody has looked at.
ARG PROGRAM
COPY --from=program diamondback program /out/
RUN --network=none echo "$PROGRAM  /out/diamondback" | sha256sum -c - && chmod 0555 /out/* && chmod 0444 /out/program

FROM scratch
COPY --from=built /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=built /out/ /
ENV PATH=/
USER 10001:10001
ENTRYPOINT ["/pds"]
