#!/bin/sh
# Unix/dev wrapper for the pinned component bootstrap (#323).
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec python3 "$HERE/bootstrap.py" "$@"
