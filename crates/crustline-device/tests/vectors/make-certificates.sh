#!/bin/sh
# Builds the certificates used by tests/endorsement.rs: a made-up chip
# manufacturer with a root and an intermediate, and endorsement certificates
# in the shape real chips carry them. Nothing here belongs to a real
# manufacturer or a real chip.
#
# Run it from any directory. It needs OpenSSL 3 and overwrites
# tests/vectors/certificates. The tests do not depend on the keys, which are
# thrown away except the one of the made-up chip, and pin their own clock, so
# the files only need regenerating when a test needs a new shape of
# certificate.
set -eu

out="$(cd "$(dirname "$0")" && pwd)/certificates"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

days=36500
# 2.23.133.8.1 is tcg-kp-EKCertificate.
cat > ext.cnf <<'CNF'
[ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
[ca_for_servers]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign
subjectKeyIdentifier = hash
extendedKeyUsage = serverAuth
[ca_with_rule]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign
subjectKeyIdentifier = hash
1.3.6.1.4.1.55555.1 = critical, ASN1:NULL
[ek]
basicConstraints = critical, CA:FALSE
keyUsage = critical, keyEncipherment
extendedKeyUsage = 2.23.133.8.1
subjectAltName = critical, dirName:tpm
authorityKeyIdentifier = keyid
[ek_without_usage]
basicConstraints = critical, CA:FALSE
keyUsage = critical, keyEncipherment
subjectAltName = critical, dirName:tpm
[not_a_ca]
basicConstraints = critical, CA:FALSE
[tpm]
1.2.23.133.2.1 = id:54455354
2.2.23.133.2.2 = Test.TPM
3.2.23.133.2.3 = id:00010000
CNF

rsa() { openssl genrsa -out "$1.key" "$2" 2>/dev/null; }
request() { openssl req -new -key "$1.key" -subj "$2" -out "$1.csr"; }
sign() { # name, issuer, section
    openssl x509 -req -in "$1.csr" -CA "$2.pem" -CAkey "$2.key" -CAcreateserial \
        -days "$days" -sha256 -extfile ext.cnf -extensions "$3" -out "$1.pem" 2>err.log || { cat err.log >&2; exit 1; }
}

# The manufacturer: an RSA root and an elliptic-curve intermediate.
rsa root 3072
openssl req -x509 -new -key root.key -subj "/O=Test Chip Maker/CN=Test Root" \
    -days "$days" -sha256 -config ext.cnf -extensions ca -out root.pem
openssl ecparam -name secp384r1 -genkey -noout -out intermediate.key
request intermediate "/O=Test Chip Maker/CN=Test Intermediate"
sign intermediate root ca

# A chip of that manufacturer.
rsa ek 2048
request ek "/CN=unused"
sign ek intermediate ek
sign_as() { cp ek.csr "$1.csr"; sign "$1" "$2" "$3"; }
sign_as ek-without-usage intermediate ek_without_usage

# A chip whose certificate names its issuer as the issuer was called before.
# The key of the issuer is the same, and so is its identifier.
request_as() { openssl req -new -key "$1.key" -subj "$3" -out "$2.csr"; }
request_as intermediate intermediate-before "/O=Test Chip Maker/CN=Test Intermediate 04"
sign intermediate-before root ca
cp intermediate.key intermediate-before.key
sign_as ek-of-renamed-issuer intermediate-before ek

# A chip that claims the identifier of that key for an issuer of its own.
openssl ecparam -name secp384r1 -genkey -noout -out forger.key
openssl req -x509 -new -key forger.key -subj "/CN=Forger" -days "$days" -sha256 \
    -addext "basicConstraints = critical, CA:TRUE" -addext "keyUsage = critical, keyCertSign" \
    -addext "subjectKeyIdentifier = $(openssl x509 -in intermediate.pem -noout -ext subjectKeyIdentifier | tail -1 | tr -d ' ')" \
    -out forger.pem
sign_as ek-of-forger forger ek

# An issuer for web servers, and one with a rule that the check cannot know.
openssl ecparam -name secp384r1 -genkey -noout -out for-servers.key
request for-servers "/O=Test Chip Maker/CN=For Servers"
sign for-servers root ca_for_servers
sign_as ek-under-issuer-for-servers for-servers ek
openssl ecparam -name secp384r1 -genkey -noout -out with-rule.key
request with-rule "/O=Test Chip Maker/CN=With Rule"
sign with-rule root ca_with_rule
sign_as ek-under-issuer-with-rule with-rule ek

# A software chip: it signs its own certificate.
rsa software 2048
openssl req -x509 -new -key software.key -subj "/CN=Software TPM" -days "$days" \
    -sha256 -config ext.cnf -extensions ek -out software.pem

# Another manufacturer the node does not trust.
rsa other-root 3072
openssl req -x509 -new -key other-root.key -subj "/O=Other Maker/CN=Other Root" \
    -days "$days" -sha256 -config ext.cnf -extensions ca -out other-root.pem
sign_as ek-of-other-maker other-root ek

# A certificate that is not allowed to issue others, issuing one anyway.
rsa leaf 2048
request leaf "/O=Test Chip Maker/CN=Not A CA"
sign leaf root not_a_ca
sign_as ek-under-leaf leaf ek

# A chip whose key is too short for the check.
rsa short 1024
request short "/CN=unused"
sign short intermediate ek

mkdir -p "$out"
for name in root intermediate ek ek-without-usage software other-root \
    ek-of-other-maker leaf ek-under-leaf short ek-of-renamed-issuer forger ek-of-forger \
    for-servers ek-under-issuer-for-servers with-rule ek-under-issuer-with-rule; do
    openssl x509 -in "$name.pem" -outform DER -out "$out/$name.der"
done
openssl rsa -in ek.key -pubout -outform DER 2>/dev/null |
    openssl rsa -pubin -inform DER -modulus -noout | sed 's/^Modulus=//' > "$out/ek.modulus.hex"
# The private half of the made-up chip, so that tests can play its part.
openssl rsa -in ek.key -traditional -outform DER -out "$out/ek.key.der" 2>/dev/null
