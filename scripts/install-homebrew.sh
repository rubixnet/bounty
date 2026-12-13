#!/bin/sh
# Bootstrap a versioned cask in a local Homebrew tap, then configure this user.
set -eu

fail() { printf 'Traction Homebrew install: %s\n' "$*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail 'usage: sh -s -- vVERSION'
tag=$1
case "$tag" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) fail 'expected a release tag such as v0.1.0' ;;
esac
case "$tag" in *[!a-zA-Z0-9.+-]*) fail 'invalid release tag' ;; esac
[ "$(/usr/bin/uname -s)" = Darwin ] || fail 'this installer requires macOS'
[ "$(/usr/bin/id -u)" != 0 ] || fail 'run as your regular user'
command -v brew >/dev/null 2>&1 || fail 'Homebrew must already be installed'

base=${TRACTION_RELEASE_BASE_URL:-https://github.com/rubixnet/bounty/releases/download}
case "$base" in
    https://*) protocols='=https' ;;
    http://127.0.0.1:[0-9]*)
        port=${base#http://127.0.0.1:}
        case "$port" in *[!0-9]*) fail 'invalid loopback release mirror' ;; esac
        protocols='=http'
        ;;
    *) fail 'release mirror must use HTTPS or be a loopback test server' ;;
esac

stage=$(mktemp -d)
staged_cask=
trap 'if [ -n "$staged_cask" ]; then rm -- "$staged_cask"; fi; rm -r -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
download() {
    curl --disable --fail --silent --show-error --location --proto "$protocols" \
        --proto-redir '=https' --connect-timeout 10 --max-time 120 --output "$stage/$1" \
        "${base%/}/$tag/$1"
}
download SHA256SUMS
download traction.rb
awk '
    $2 == "traction.rb" { if (length($1) != 64 || $1 ~ /[^a-fA-F0-9]/) exit 1; print $1 "  " $2; seen++ }
    END { if (seen != 1) exit 1 }
' "$stage/SHA256SUMS" > "$stage/cask.sha256" || fail 'expected one checksum for traction.rb'
(cd "$stage" && /usr/bin/shasum -a 256 --check cask.sha256) || fail 'cask checksum did not match'

export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_INSTALL_UPGRADE=1
casks="$(brew --repository)/Library/Taps/rubixnet/homebrew-traction/Casks"
mkdir -p "$casks"
# For a version change, run the coordinator from the verified incoming archive.
# It makes the recovery point before asking Homebrew to change its package.
if [ -d "$HOME/.traction/release-upgrade" ] || {
    [ -e "$casks/traction.rb" ] && ! cmp -s "$stage/traction.rb" "$casks/traction.rb" &&
    [ -d "$(brew --caskroom)/traction/.metadata" ]
}; then
    [ ! -L "$casks/traction.rb" ] || fail 'the local Traction cask is a symbolic link'
    case "$(/usr/bin/uname -m)" in
        arm64) target=aarch64-apple-darwin ;;
        x86_64) target=x86_64-apple-darwin ;;
        *) fail 'unsupported macOS architecture' ;;
    esac
    archive="traction-$tag-$target.tar.gz"
    awk -v name="$archive" '
        $2 == name { if (length($1) != 64 || $1 ~ /[^a-fA-F0-9]/) exit 1; print $1 "  " name; seen++ }
        END { if (seen != 1) exit 1 }
    ' "$stage/SHA256SUMS" > "$stage/archive.sha256" || fail "expected one checksum for $archive"
    download "$archive"
    (cd "$stage" && /usr/bin/shasum -a 256 --check archive.sha256) || fail 'archive checksum did not match'
    mkdir "$stage/unpacked"
    /usr/bin/tar -xzf "$stage/$archive" -C "$stage/unpacked" --no-same-owner --no-same-permissions
    cli="$stage/unpacked/traction"
    [ "$("$cli" --version)" = "traction ${tag#v}" ] || fail 'packaged version does not match the tag'
    "$cli" install homebrew-upgrade "$stage/traction.rb"
    exit
fi

if [ ! -e "$casks/traction.rb" ] && [ ! -L "$casks/traction.rb" ]; then
    staged_cask=$(mktemp "$casks/.traction.XXXXXX")
    cat "$stage/traction.rb" > "$staged_cask"
    ln "$staged_cask" "$casks/traction.rb" || :
fi
[ ! -L "$casks/traction.rb" ] && cmp -s "$stage/traction.rb" "$casks/traction.rb" ||
    fail "the local Traction cask differs from $tag; use the existing release's removal steps first"

brew install --cask rubixnet/traction/traction
bin="$(brew --prefix)/bin"
package="$(brew --caskroom)/traction/${tag#v}"
for name in traction traction-daemon traction-tray; do
    [ "$bin/$name" -ef "$package/$name" ] || fail "Homebrew's $name link does not match $tag"
done
cli="$bin/traction"
version=$("$cli" --version) || fail 'could not run the packaged CLI; check whether macOS blocked it'
[ "$version" = "traction ${tag#v}" ] || fail 'packaged version does not match the tag'
"$cli" install homebrew
