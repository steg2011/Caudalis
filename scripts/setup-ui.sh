#!/usr/bin/env bash
# Install the Node.js that the operator interface in ui/ is built with, for `just ui`. It goes to a folder of its own and
# changes nothing else, so another Node.js on the machine stays what it was. Safe to run twice.
set -euo pipefail

NODE_VERSION=26.15.1

case "$(uname -m)" in
  x86_64) arch=x64 sum=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae ;;
  aarch64) arch=arm64 sum=47740c479c839dec174bfffccda8207540211c4d33031759fa168472f2fa6420 ;;
  *) echo "setup-ui: no Node.js known for $(uname -m)" >&2; exit 1 ;;
esac
name="node-v$NODE_VERSION-linux-$arch"
home="${XDG_DATA_HOME:-$HOME/.local/share}/caudalis"

if [ ! -x "$home/$name/bin/node" ]; then
  echo "setup-ui: installing Node.js $NODE_VERSION in $home" >&2
  mkdir -p "$home"
  download="$(mktemp -d)"
  trap 'rm -rf "$download"' EXIT
  curl --proto '=https' --tlsv1.2 -fsSL "https://nodejs.org/dist/v$NODE_VERSION/$name.tar.xz" -o "$download/node.tar.xz"
  echo "$sum  $download/node.tar.xz" | sha256sum --check --quiet
  tar -xJf "$download/node.tar.xz" -C "$download"
  mv "$download/$name" "$home/$name"
fi
# The only output, for `PATH`.
echo "$home/$name/bin"
