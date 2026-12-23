#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Signs macOS programs in place with a Developer ID certificate and has
# Apple notarize them, so Gatekeeper lets them run on other people's
# machines. The release workflow runs it before packaging. Apple keeps the
# notarization ticket and Gatekeeper fetches it: a bare program, unlike an
# app or a disk image, cannot carry its own.
# docs/development.md "Release workflow".
set -euo pipefail

if [ $# -eq 0 ] || [ "$1" = -h ] || [ "$1" = --help ]; then
    cat <<'EOF'
usage: scripts/sign-macos.sh PROGRAM...

Needs macOS with Xcode's tools, and in the environment:

  MACOS_CERTIFICATE_P12       the "Developer ID Application" certificate and
                              its private key, a .p12 file in base64 (made with
                              OpenSSL 3: openssl pkcs12 -export -legacy)
  MACOS_CERTIFICATE_PASSWORD  the password of the .p12 file
  NOTARY_KEY_P8               an App Store Connect API team key (the text of
                              the .p8 file)
  NOTARY_KEY_ID               the ID of that key
  NOTARY_ISSUER_ID            the issuer ID of the team's keys
EOF
    [ $# -gt 0 ] && exit 0
    exit 2
fi

for v in MACOS_CERTIFICATE_P12 MACOS_CERTIFICATE_PASSWORD \
    NOTARY_KEY_P8 NOTARY_KEY_ID NOTARY_ISSUER_ID; do
    [ -n "${!v:-}" ] || { echo "sign-macos: $v is not set" >&2; exit 2; }
done

umask 077
work=$(mktemp -d)
keychain=$work/sign.keychain-db
# Deleting the keychain also takes it off the search list.
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT

echo "== certificate"
printf %s "$MACOS_CERTIFICATE_P12" | base64 --decode >"$work/cert.p12"
keychain_password=$(uuidgen)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -t 3600 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$work/cert.p12" -f pkcs12 -k "$keychain" \
    -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
# Without this codesign asks for the keychain password in a dialog.
security set-key-partition-list -S apple-tool:,apple: \
    -s -k "$keychain_password" "$keychain" >/dev/null
# codesign looks for the certificate's chain in the search list only.
old=()
while IFS= read -r k; do
    old+=("$k")
done < <(security list-keychains -d user | sed 's/^ *"//; s/"$//')
security list-keychains -d user -s "$keychain" ${old[@]+"${old[@]}"}
identity=$(security find-identity -v -p codesigning "$keychain" |
    awk '/"Developer ID Application: / && !n++ { print $2 }')
[ -n "$identity" ] || {
    echo "sign-macos: the .p12 has no valid \"Developer ID Application\" certificate with its key:" >&2
    security find-identity -p codesigning "$keychain" >&2
    exit 1
}

echo "== signing"
# Notarization demands the hardened runtime and a secure timestamp.
# codesign(1): --options may be ignored when it comes before --sign. The
# prefix makes the programs' identifiers unique (io.github.vvuk.kiseki.ks).
codesign --sign "$identity" --keychain "$keychain" --force \
    --options runtime --timestamp --prefix io.github.vvuk.kiseki. "$@"
codesign --verify --strict --verbose=2 "$@"

echo "== notarizing"
mkdir "$work/programs"
cp -p "$@" "$work/programs/"
ditto -c -k "$work/programs" "$work/programs.zip"
printf '%s\n' "$NOTARY_KEY_P8" >"$work/notary.p8"
auth=(--key "$work/notary.p8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID")
# The verdict is in the output: do not rely on the exit status for it.
rc=0
xcrun notarytool submit "$work/programs.zip" "${auth[@]}" \
    --wait --timeout 30m --output-format json >"$work/result.json" || rc=$?
cat "$work/result.json"
echo
# plutil may print its error on stdout: take the output only on success.
field() {
    local v
    v=$(plutil -extract "$1" raw -o - "$work/result.json" 2>/dev/null) || return 0
    printf %s "$v"
}
if [ "$rc" -ne 0 ] || [ "$(field status)" != Accepted ]; then
    echo "sign-macos: Apple did not accept the programs (notarytool exit $rc)" >&2
    id=$(field id)
    [ -z "$id" ] || xcrun notarytool log "$id" "${auth[@]}" >&2 || true
    exit 1
fi
echo "signed and notarized: $*"
