#!/usr/bin/env bash
# Creates a local, self-signed code-signing certificate ("Launch Local Signing") in your login
# keychain. build-app.sh / update-app.sh sign with it automatically when it exists.
#
# Why: macOS ties privacy permissions (Accessibility, Input Monitoring) to an app's code
# signature. Ad-hoc signatures change on every build, so each update silently loses them.
# A stable certificate keeps them across rebuilds: allow them once and they stick.
#
# The certificate never leaves this Mac and is only trusted for code signing by your user.
# Remove it any time in Keychain Access (login keychain → My Certificates).
set -euo pipefail

NAME="${LAUNCH_LOCAL_CERT_NAME:-Launch Local Signing}"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "Error: only works on macOS." >&2
    exit 1
fi

if security find-identity -v -p codesigning | grep -q "\"$NAME\""; then
    echo "==> \"$NAME\" already exists and is valid for code signing. Nothing to do."
    exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cat >"$TMP/cert.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
EOF

echo "==> Creating a self-signed code-signing certificate \"$NAME\" (valid 10 years)"
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -config "$TMP/cert.cnf" -keyout "$TMP/key.pem" -out "$TMP/cert.pem" >/dev/null 2>&1

# Not `tr </dev/urandom | head`: tr dies of SIGPIPE, and with pipefail + set -e the script
# would stop here without a word.
P12_PASS="$(/usr/bin/openssl rand -hex 16)"
/usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -name "$NAME" -out "$TMP/cert.p12" -passout "pass:$P12_PASS" >/dev/null 2>&1

echo "==> Importing it into your login keychain"
security import "$TMP/cert.p12" -k "$KEYCHAIN" -P "$P12_PASS" -T /usr/bin/codesign >/dev/null

echo "==> Trusting it for code signing (macOS will ask for your password)"
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$TMP/cert.pem"

if security find-identity -v -p codesigning | grep -q "\"$NAME\""; then
    cat <<EOF
==> Done. Next:
    1. ./scripts/update-app.sh      (now signs with "$NAME")
    2. In Launch, run "Set Up Permissions" and switch Launch on in each list, one last time.
       If Launch is already listed from an older build, remove it with − first.
EOF
else
    echo "Error: the certificate was imported but isn't valid for code signing yet." >&2
    echo "Open Keychain Access, find \"$NAME\", and set Trust → Code Signing to Always Trust." >&2
    exit 1
fi
