#!/usr/bin/env bash
# Checks a release CLI archive the way the SSH launcher and scripts/install.sh do before they mark
# a runtime ready: it unpacks, carries the web client, and its executable runs here and reports
# the release version.
#
#   check-cli-archive.sh <archive.tar.gz> <version>
set -euo pipefail

archive="$1"
version="$2"
name="$(basename "$archive")"
test -f "$archive" || { echo "::error::$archive does not exist."; exit 1; }

unpacked="$(mktemp -d)"
trap 'rm -rf "$unpacked"' EXIT
tar -xzf "$archive" -C "$unpacked" --strip-components=1
test -f "$unpacked/client/index.html" || { echo "::error::$name has no web client."; exit 1; }
reported="$("$unpacked/devbench" --version)"
if [[ "$reported" != "devbench v$version" ]]; then
  echo "::error::$name reports '$reported', not 'devbench v$version'."
  exit 1
fi
echo "$name runs and reports $reported."
