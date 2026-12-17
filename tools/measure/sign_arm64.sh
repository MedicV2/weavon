#!/bin/bash
set -eu

program="${CARGO_TARGET_DIR:-target}/$1"
shift
if (( $# )); then
  "$@"
fi
codesign --force --sign - --timestamp=none --pagesize 16384 "$program"
codesign --verify --strict "$program"
