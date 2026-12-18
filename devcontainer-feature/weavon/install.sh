#!/bin/sh
set -eu

fail() {
    printf 'weavon: %s\n' "$1" >&2
    exit 1
}

version=${VERSION:-0.3.1}
version=${version#v}
case "$version" in
    ''|*[!0-9.]*) fail "Use a release number such as 1.2.3." ;;
esac
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail "Invalid release number."
[ "$(uname -s)" = Linux ] || fail "This feature requires Linux."
case "$(uname -m)" in
    x86_64|amd64) arch=x86_64 ;;
    aarch64|arm64) arch=aarch64 ;;
    *) fail "Use a 64-bit x86 or Arm processor." ;;
esac
libc=musl
if getconf GNU_LIBC_VERSION 2>/dev/null | awk -F '[ .]' '
    $1 == "glibc" && ($2 > 2 || ($2 == 2 && $3 >= 35)) { ok = 1 }
    END { exit !ok }'
then
    libc=gnu
fi

if ! command -v curl >/dev/null || ! command -v tar >/dev/null ||
    ! command -v gzip >/dev/null || ! command -v sha256sum >/dev/null; then
    if command -v apt-get >/dev/null; then
        apt-get update
        apt-get install -y --no-install-recommends ca-certificates curl tar gzip coreutils
        apt-get clean
    elif command -v apk >/dev/null; then
        apk add --no-cache ca-certificates curl tar gzip coreutils
    else
        fail "Install curl, tar, gzip, CA certificates, and sha256sum."
    fi
fi

dest=${WEAVON_INSTALL_DIR:-/usr/local/bin}
mkdir -p "$dest"
work=$(mktemp -d "$dest/.weavon.XXXXXXXX")
trap 'rm -rf "$work"' 0
trap 'exit 1' HUP INT TERM
name=weavon-v$version-$arch-unknown-linux-$libc
archive=$name.tar.gz

fetch() {
    if [ -n "${WEAVON_RELEASE_DIR:-}" ]; then
        cp "$WEAVON_RELEASE_DIR/v$version/$1" "$work/$1"
    else
        curl -q -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
            -o "$work/$1" "https://github.com/weavon/weavon/releases/download/v$version/$1"
    fi
}

fetch "$archive"
expected=${WEAVON_SHA256:-}
if [ -z "$expected" ]; then
    fetch "$archive.sha256"
    expected=$(awk -v file="$archive" 'NR == 1 && NF == 2 && $2 == file {print $1}
        END {if (NR != 1) exit 1}' "$work/$archive.sha256")
fi
actual=$(sha256sum "$work/$archive")
[ "${actual%% *}" = "$expected" ] || fail "SHA-256 mismatch for $archive."
tar -xOzf "$work/$archive" "$name/weavon" > "$work/weavon"
chmod 755 "$work/weavon"
reported=$("$work/weavon" --version)
case "$reported" in
    "weavon $version"|"weavon $version "*) ;;
    *) fail "The program did not report version $version." ;;
esac
mv -f "$work/weavon" "$dest/weavon"
printf '%s\n' "$reported"
