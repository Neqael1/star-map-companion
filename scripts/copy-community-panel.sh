#!/bin/sh
# The portal is built into the server, whose image holds only server/src, so it has copies of what it shares with the app.
set -eu
cd "$(dirname "$0")/.."
cp web/community-panel.js web/haul-text.js web/operations-panel.js web/operation-text.js server/src/portal/
