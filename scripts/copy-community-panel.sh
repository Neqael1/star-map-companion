#!/bin/sh
# The portal is built into the server, whose image holds only server/src, so it has a copy of the shared lists.
set -eu
cd "$(dirname "$0")/.."
cp web/community-panel.js server/src/portal/community-panel.js
