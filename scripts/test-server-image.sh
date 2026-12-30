#!/usr/bin/env bash
# Start the community server's image as compose.yaml does, and check that it answers, stops
# quickly and keeps its data. CONTAINER_TOOL=podman works too.
set -euo pipefail

image=${1:?Usage: test-server-image.sh IMAGE}
tool=${CONTAINER_TOOL:-docker}
name=star-map-server-test-$$
url=http://127.0.0.1:${PORT:-5148}
trap '$tool rm -f "$name" >/dev/null 2>&1 || true; $tool volume rm "$name" >/dev/null 2>&1 || true' EXIT

start() {
  $tool run -d --name "$name" --read-only --cap-drop ALL --security-opt no-new-privileges \
    --user 568:568 --memory 256m --pids-limit 128 -p "${url#http://}:8080" -v "$name:/data" \
    -e PUBLIC_URL=https://starmap.example.org -e DISCORD_CLIENT_ID=1 -e DISCORD_CLIENT_SECRET=test \
    "$image" >/dev/null
  for _ in $(seq 50); do
    curl -fs "$url/healthz" >/dev/null 2>&1 && return
    sleep 0.2
  done
  $tool logs "$name"
  exit 1
}

start
curl -fs "$url/v1/status"; echo
# The page for browsers and its files are in the image.
grep -q '<title>Star Map community</title>' <<< "$(curl -fs "$url/")"
for file in portal.js community-panel.js hauls.js haul-text.js portal.css fonts/barlow-400.woff2; do
  curl -fs -o /dev/null "$url/$file"
done
$tool exec "$name" /star-map-server healthcheck
$tool exec "$name" /star-map-server --version
grep -q 'https://starmap.example.org/invite/' <<< "$($tool logs "$name" 2>&1)"
# A normal build must not know the settings that replace Discord and GitHub.
for setting in TEST_DISCORD_URL TEST_GITHUB_URL; do
  $tool cp "$name:/star-map-server" - | { ! grep -aq "$setting"; }
done
started=$SECONDS
$tool stop "$name" >/dev/null
test $((SECONDS - started)) -lt 8
test "$($tool inspect -f '{{.State.ExitCode}}' "$name")" = 0
$tool rm "$name" >/dev/null
start
echo "The image works."
