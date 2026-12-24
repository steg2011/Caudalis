#!/usr/bin/env bash
# Makes the authorities and certificates of a development installation (spec 010). The keys are
# not protected, so this is not for production.
#
#   scripts/dev-ca.sh authority DIR SITE               an authority; adds it to DIR/ca.pem
#   scripts/dev-ca.sh certificate DIR SITE NAME [ALSO...]
#
# NAME is who it is for, such as node-a1, field-fp1, driver-sample or bus-a1, and becomes the name
# of the files NAME.pem and NAME.key. ALSO are the names and addresses under which others reach
# it, if it is a server. A bus gives its rights to any name in a certificate that it knows. DAYS says how long it is valid, by default 30.
set -euo pipefail

usage() {
  sed -n '2,/^set/s/^# \{0,1\}//p' "$0" >&2
  exit 2
}

[ $# -ge 3 ] || usage
what=$1 dir=$2 site=$3
shift 3
days=${DAYS:-30}
umask 077
mkdir -p "$dir"
authority=$dir/authority-$site

key() {
  openssl genpkey -quiet -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1"
}

case $what in
  authority)
    [ $# -eq 0 ] || usage
    # A second one with the same name would make every certificate of the first worthless.
    [ ! -e "$authority.key" ] || { echo "$authority.key exists already" >&2; exit 1; }
    key "$authority.key"
    openssl req -x509 -new -key "$authority.key" -sha256 -days 365 -subj "/CN=caudalis development $site" \
      -addext basicConstraints=critical,CA:true,pathlen:0 \
      -addext keyUsage=critical,keyCertSign -out "$authority.pem"
    cat "$authority.pem" >>"$dir/ca.pem"
    chmod a+r "$authority.pem" "$dir/ca.pem"
    ;;
  certificate)
    [ $# -ge 1 ] || usage
    name=$1
    names=
    for also; do
      case $also in
        *[!0-9.]*) names+=,DNS:$also ;;
        *) names+=,IP:$also ;;
      esac
    done
    temporary=$(mktemp -d)
    trap 'rm -rf "$temporary"' EXIT
    key "$temporary/key"
    openssl req -new -key "$temporary/key" -subj "/CN=$name" -out "$temporary/request"
    cat >"$temporary/extensions" <<EOF
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth,clientAuth
subjectAltName = ${names#,}
EOF
    openssl x509 -req -in "$temporary/request" -CA "$authority.pem" -CAkey "$authority.key" \
      -sha256 -days "$days" -extfile "$temporary/extensions" -out "$temporary/certificate" 2>/dev/null
    # The key first: a program that reads both in between fails once and tries again.
    mv "$temporary/key" "$dir/$name.key"
    mv "$temporary/certificate" "$dir/$name.pem"
    chmod a+r "$dir/$name.pem"
    ;;
  *) usage ;;
esac
