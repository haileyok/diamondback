#!/bin/bash
# Buckets that others have written, in containers without a way out, and what they say to our backups.
#
#   tools/backup/stores.sh SERVER [minio|garage|seaweedfs|versity|rustfs]...
#
# SERVER is a server's program, best the one of `tools/rig/crash/plants.py small`. For each of them kills.py kills it, restores and compares, and all goes through our own egress proxy, which is told that
# the bucket may have a private address. With LARGE=yes large.py takes its place, and measures. It needs Docker, Go, and Python's botocore, and the images have to be there: `docker pull` them first.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
server=$(realpath "$1")
shift
work=${TMPDIR:-/tmp}/stores
mkdir -p "$work"
name=${STORES_NAME:-diamondback-stores}
rounds=${ROUNDS:-8}
(cd "$root/conformance" && go build -o "$work/egress" ./egress)
trap 'docker rm -fv "$name" >/dev/null 2>&1; docker network rm "$name" >/dev/null 2>&1' EXIT
# Without masquerading nothing gets out, and what is published on loopback still gets in.
docker network inspect "$name" >/dev/null 2>&1 || docker network create -o com.docker.network.bridge.enable_ip_masquerade=false "$name" >/dev/null
outside=${STORES_PORT:-9100}

# begin PORT IMAGE ARGUMENTS-OF-DOCKER -- COMMAND
begin() {
	local port=$1 image=$2 options=()
	shift 2
	while [[ $1 != -- ]]; do options+=("$1") && shift; done
	shift
	docker rm -fv "$name" >/dev/null 2>&1 || true
	docker run --detach --name "$name" --network "$name" --publish "127.0.0.1:$outside:$port" --memory 2g "${options[@]}" "$image" "$@" >/dev/null
}

# make KEYS: waits until it answers, and makes the bucket
make() {
	python3 - "$root/tools/backup" "http://127.0.0.1:$outside/backups" "$1" <<'P'
import sys, time
sys.path.insert(0, sys.argv[1])
import bucket
s3, name = bucket.client(sys.argv[2], sys.argv[3])
for left in range(60, -1, -1):
    try:
        s3.create_bucket(Bucket=name)
        break
    except Exception as error:
        if "AlreadyOwned" in str(error) or "AlreadyExists" in str(error):
            break
        if left == 0:
            raise
        time.sleep(1)
P
}

# missing KEYS: what it says of an object that isn't there. crates/backup/src/bucket.rt knows one code for that, and with any other it has to ask for a list as well.
missing() {
	python3 - "$root/tools/backup" "http://127.0.0.1:$outside/backups" "$1" <<'P'
import sys
sys.path.insert(0, sys.argv[1])
import botocore.exceptions, bucket
s3, name = bucket.client(sys.argv[2], sys.argv[3])
try:
    s3.get_object(Bucket=name, Key="claims/nothing-has-this-name")
    sys.exit("it has an object that nobody has written")
except botocore.exceptions.ClientError as error:
    said = (error.response["ResponseMetadata"]["HTTPStatusCode"], error.response["Error"]["Code"])
    print("an object that isn't there:", *said)
    sys.exit(said != (404, "NoSuchKey"))
P
}

failed=0
for store in "${@:-minio garage seaweedfs}"; do
	for one in $store; do
		case $one in
		minio)
			begin 9000 bitnamilegacy/minio:latest -e MINIO_ROOT_USER=accesskey -e MINIO_ROOT_PASSWORD=secretsecret --
			keys=accesskey:secretsecret:us-east-1
			;;
		rustfs)
			begin 9000 rustfs/rustfs:latest -e RUSTFS_ACCESS_KEY=accesskey -e RUSTFS_SECRET_KEY=secretsecret --
			keys=accesskey:secretsecret:us-east-1
			;;
		versity)
			begin 7070 versity/versitygw:latest -e ROOT_ACCESS_KEY=accesskey -e ROOT_SECRET_KEY=secretsecret --tmpfs /data -- posix --nometa /data
			keys=accesskey:secretsecret:us-east-1
			;;
		seaweedfs)
			echo '{"identities":[{"name":"a","credentials":[{"accessKey":"accesskey","secretKey":"secretsecret"}],"actions":["Admin","Read","Write","List"]}]}' >"$work/s3.json"
			begin 8333 chrislusf/seaweedfs:latest -v "$work/s3.json:/s3.json:ro" -- server -dir=/data -s3 -s3.config=/s3.json -master.volumeSizeLimitMB=256
			keys=accesskey:secretsecret:us-east-1
			;;
		garage)
			cat >"$work/garage.toml" <<-T
				metadata_dir = "/meta"
				data_dir = "/data"
				db_engine = "sqlite"
				replication_factor = 1
				rpc_bind_addr = "[::]:3901"
				rpc_public_addr = "127.0.0.1:3901"
				rpc_secret = "$(printf '11%.0s' {1..32})"
				[s3_api]
				s3_region = "garage"
				api_bind_addr = "0.0.0.0:3900"
			T
			begin 3900 dxflrs/garage:v2.1.0 --tmpfs /meta --tmpfs /data -v "$work/garage.toml:/etc/garage.toml:ro" --
			sleep 3
			does() { docker exec "$name" /garage "$@"; }
			node=$(does node id -q | cut -d@ -f1)
			does layout assign -z here -c 10G "$node" >/dev/null
			does layout apply --version 1 >/dev/null
			does bucket create backups >/dev/null
			does key import --yes GK000000000000000000000001 "$(printf '22%.0s' {1..32})" >/dev/null
			does bucket allow --read --write --owner backups --key GK000000000000000000000001 >/dev/null
			keys=GK000000000000000000000001:$(printf '22%.0s' {1..32}):garage
			;;
		*) echo "no such store: $one" >&2 && exit 2 ;;
		esac
		[[ $one == garage ]] || make "$keys"
		echo "== $one"
		missing "$keys" || failed=1
		test=(kills.py --rounds "$rounds" --seed "${SEED:-$RANDOM}" --blobs 4)
		[[ -z ${LARGE:-} ]] || test=(large.py)
		python3 "$root/tools/backup/${test[0]}" --binary "$server" "${test[@]:1}" --store "http://127.0.0.1:$outside/backups" --keys "$keys" --egress "$work/egress" || failed=1
	done
done
exit $failed
