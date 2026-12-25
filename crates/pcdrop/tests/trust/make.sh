#!/bin/sh
# Makes the signed records and certificates the tests in src/trust.rs read.
# They're shaped like Apple's: a property list, signed by a certificate that
# an authority issued, with both certificates inside.
set -e
cd "$(dirname "$0")"
export MSYS2_ARG_CONV_EXCL='/CN='
T=$(mktemp -d)
authority() {
    openssl req -x509 -newkey rsa:2048 -nodes -days 9000 -subj "/CN=$2" \
        -keyout "$T/$1.key" -out "$T/$1.pem" 2>/dev/null
}
signer() { # name authority
    openssl req -newkey rsa:2048 -nodes -subj "/CN=Record signing" \
        -keyout "$T/$1.key" -out "$T/$1.csr" 2>/dev/null
    openssl x509 -req -in "$T/$1.csr" -CA "$T/$2.pem" -CAkey "$T/$2.key" \
        -CAcreateserial -days 9000 -out "$T/$1.pem" 2>/dev/null
}
sign() { # what signer authority output
    openssl cms -sign -binary -nodetach -in "$T/$1" -signer "$T/$2.pem" \
        -inkey "$T/$2.key" -certfile "$T/$3.pem" -outform DER -out "$4"
}
list() {
    echo '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>'"$1"'<key>Version</key><integer>2</integer></dict></plist>'
}
authority a "Test authority"
authority b "Test authority"
signer a1 a; signer a2 a; signer b1 b
list '<key>altDsID</key><string>001234-05-mine</string>' > "$T/mine"
list '<key>altDsID</key><string>009876-05-other</string>' > "$T/other"
list '<key>ValidatedEmailHashes</key><array><string>bb</string><string>aa</string></array>' > "$T/hashes"
sign mine a1 a mine.der
sign mine a2 a renewed.der
sign mine b1 b forged.der
sign other a1 a other.der
sign hashes a1 a hashes.der
for n in phone stranger; do
    authority $n "$n"
    openssl x509 -in "$T/$n.pem" -outform DER -out $n.der
done
rm -r "$T"
