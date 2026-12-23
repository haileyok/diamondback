#!/usr/bin/env bash
# Whether the compose project comes up in the right order whatever starts it: compose, Docker by itself after the machine was started anew, or Unraid. All containers are in the network of one of them, so if that one is
# late, or begins anew alone, the others hang in the air. rehearse.py can't see that, as its network is another one.
#
#   docker/rehearsal/restarts.sh IMAGE [IMAGE_OF_CLOUDFLARED]     two minutes
#
# It has a Docker of its own, in a container without a network, so that nothing gets out and that Docker can be killed. For that it wants a Docker that lets containers be privileged; one without root will do.
# There is no Cloudflare in there, so cloudflared runs and finds nobody.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
image=${1:?the name of the image, as docker/build has printed it}
tunnel=${2:-$(sed -nE 's/.*CLOUDFLARED:-(.*)\}$/\1/p' "$here/../compose.yaml")}
name=${NAME:-diamondback-restarts}
bad=0
trap 'docker rm -f "$name" >/dev/null 2>&1; docker volume rm "$name-docker" "$name-disk" >/dev/null 2>&1' EXIT
within() { docker exec -w /mnt/cache/pds "$name" "$@"; }
begin() {
	docker start "$name" >/dev/null
	for _ in $(seq 100); do ! docker exec "$name" docker info >/dev/null 2>&1 || return 0; sleep 0.3; done
	echo "Docker doesn't start in there" >&2 && exit 1
}
# A minute at most, and then the state has to have these three lines. That nobody knows the home's address is right, without a network.
look() {
	local said=
	for _ in $(seq 60); do
		said=$(within docker exec diamondback pds state 2>&1 || true)
		if grep -q '^ok     server' <<<"$said" && grep -q '^ok     fence     the fence stands' <<<"$said" && grep -q '^ok     egress    it answers' <<<"$said" &&
			[[ $(within docker ps --format '{{.Names}}' | sort | paste -sd' ') == "diamondback diamondback-egress diamondback-network diamondback-tunnel" ]] &&
			[[ $(within docker exec diamondback pds health network 2>&1; within docker exec diamondback-egress /pds health network 2>&1) == "" ]]; then
			echo "right  $1"
			return
		fi
		sleep 1
	done
	echo "WRONG  $1"
	printf '%s\n' "$said" | sed 's/^/         /'
	within docker ps -a --format '         {{.Names}}: {{.Status}}'
	bad=1
}

docker run --detach --privileged --name "$name" --network none -v "$name-docker:/var/lib/docker" -v "$name-disk:/mnt/cache" -e DOCKER_TLS_CERTDIR= docker:29-dind dockerd --host=unix:///var/run/docker.sock >/dev/null
begin
docker exec "$name" mkdir -p /mnt/cache/pds
docker save "$image" | docker exec -i "$name" docker load >/dev/null
docker image inspect "$tunnel" >/dev/null 2>&1 || docker pull -q "$tunnel" >/dev/null
docker save "$tunnel" | docker exec -i "$name" docker load >/dev/null
docker exec "$name" docker tag "$(docker image inspect -f '{{.Id}}' "$tunnel")" cloudflared:here
docker cp -q "$here/../compose.yaml" "$name:/mnt/cache/pds/"
token=$(printf '{"a":"%032d","t":"b0a1a1f2-0000-4000-8000-000000000000","s":"%s"}' 0 "$(printf '%032d' 0 | base64 -w0)" | base64 -w0)
sed -e 's|^DIAMONDBACK_HOSTNAME=.*|DIAMONDBACK_HOSTNAME=pds.example.org|' -e "s|^TUNNEL_TOKEN=.*|TUNNEL_TOKEN=$token|" -e "s|^IMAGE=.*|IMAGE=$image|" -e "s|^PROCESSORS=.*|PROCESSORS=${PROCESSORS:-}|" "$here/../.env.example" |
	docker exec -i "$name" sh -c 'cat >/mnt/cache/pds/.env; echo CLOUDFLARED=cloudflared:here >>/mnt/cache/pds/.env'

within docker compose --progress quiet up -d || within docker compose logs setup
look "up, from an empty folder"
within docker compose --progress quiet restart && look "compose restart"
within docker compose --progress quiet restart network && look "compose restart network"
within docker compose --progress quiet restart server && look "compose restart server"
within docker restart diamondback-network >/dev/null && within docker compose --progress quiet restart && look "the network's container alone, and then compose restart, as the page says"
within docker compose --progress quiet stop && within docker compose --progress quiet start && look "compose stop, compose start"
within docker compose --progress quiet up -d --force-recreate && look "all of them made anew"
within sh -c 'docker ps -q | xargs docker stop' >/dev/null && docker stop -t 60 "$name" >/dev/null && begin && look "each stopped, then Docker, as Unraid shuts down"
docker stop -t 60 "$name" >/dev/null && begin && look "Docker stopped in order"
docker kill "$name" >/dev/null && begin && look "a power cut"
address=$(within docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' diamondback-network)
for port in 2580 2583 2584 20241; do
	if within nc -z -w 2 "$address" "$port"; then echo "WRONG  the machine gets to port $port of $address" && bad=1; fi
done
[[ $bad != 0 ]] || echo "right  the machine itself gets to none of their ports"
exit $bad
