#!/bin/sh
# Run from the trusted, versioned Traction release. Only the bootstrap runs
# before the release archive has been checked.
set -eu

fail() { printf 'Traction install: %s\n' "$*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail 'usage: sh -s -- vVERSION'
tag=$1
case "$tag" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) fail 'expected a release tag such as v0.1.0' ;;
esac
case "$tag" in *[!a-zA-Z0-9.+-]*) fail 'invalid release tag' ;; esac
[ "$(/usr/bin/uname -s)" = Darwin ] || fail 'this installer requires macOS'
# uname -m may report x86_64 in a Rosetta shell on Apple Silicon.
if [ "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || :)" = 1 ]; then
    target=aarch64-apple-darwin
elif [ "$(/usr/bin/uname -m)" = x86_64 ]; then
    target=x86_64-apple-darwin
else
    fail 'unsupported macOS architecture'
fi
[ "$(id -u)" != 0 ] || fail 'run as your regular user'

base=${TRACTION_RELEASE_BASE_URL:-https://github.com/rubixnet/bounty/releases/download}
case "$base" in
    https://*) protocols='=https' ;;
    http://127.0.0.1:[0-9]*)
        # A loopback-only mirror lets the release test exercise the published command.
        port=${base#http://127.0.0.1:}
        case "$port" in *[!0-9]*) fail 'invalid loopback release mirror' ;; esac
        protocols='=http'
        ;;
    *) fail 'release mirror must use HTTPS or be a loopback test server' ;;
esac

umask 077
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
archive=traction-$tag-$target.tar.gz
download() {
    curl --disable --fail --silent --show-error --location --proto "$protocols" \
        --proto-redir '=https' --connect-timeout 10 --max-time 120 --output "$stage/$1" \
        "${base%/}/$tag/$1"
}
download SHA256SUMS
awk -v name="$archive" '
    $2 == name { if (length($1) != 64 || $1 ~ /[^a-fA-F0-9]/) exit 1; print $1 "  " name; seen++ }
    END { if (seen != 1) exit 1 }
' "$stage/SHA256SUMS" > "$stage/archive.sha256" || fail "expected one checksum for $archive"
download "$archive"
(cd "$stage" && /usr/bin/shasum -a 256 --check archive.sha256) || fail 'archive checksum did not match'
mkdir "$stage/unpacked"
/usr/bin/tar --extract --gzip --file="$stage/$archive" --directory="$stage/unpacked" \
    --no-same-owner --no-same-permissions
[ "$("$stage/unpacked/traction" --version)" = "traction ${tag#v}" ] || fail 'packaged version does not match the tag'
"$stage/unpacked/traction" install macos-release
