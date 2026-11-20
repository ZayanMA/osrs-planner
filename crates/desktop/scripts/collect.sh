#!/usr/bin/env bash
# Copies the bundles `cargo tauri build` made into OUT_DIR (default: dist/ at the repo root) under
# the names electron-builder gave them, so release downloads keep the same names:
#
#   OSRS-Planner-<version>-win-x64.exe
#   OSRS-Planner-<version>-mac-arm64.dmg, OSRS-Planner-<version>-mac-x64.dmg
#   OSRS-Planner-<version>-linux-x86_64.AppImage, OSRS-Planner-<version>-linux-amd64.deb
#
# Usage: crates/desktop/scripts/collect.sh [OUT_DIR]   (from anywhere; bash on every OS)
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
out="${1:-$repo/dist}"
bundle="$repo/target/release/bundle"
mkdir -p "$out"

# The workspace version, which the app and its bundles carry.
version="$(sed -n '/^\[workspace.package\]/,/^\[/ s/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml")"
[ -n "$version" ] || { echo "No [workspace.package] version in Cargo.toml" >&2; exit 1; }

case "$(uname -m)" in
  arm64 | aarch64) mac_arch=arm64 ;;
  *) mac_arch=x64 ;;
esac

found=0
copy() { # SOURCE NAME
  [ -f "$1" ] || return 0
  cp "$1" "$out/$2"
  echo "$out/$2"
  found=1
}

shopt -s nullglob
for f in "$bundle"/nsis/*-setup.exe; do copy "$f" "OSRS-Planner-$version-win-x64.exe"; done
for f in "$bundle"/dmg/*.dmg; do copy "$f" "OSRS-Planner-$version-mac-$mac_arch.dmg"; done
for f in "$bundle"/appimage/*.AppImage; do copy "$f" "OSRS-Planner-$version-linux-x86_64.AppImage"; done
for f in "$bundle"/deb/*.deb; do copy "$f" "OSRS-Planner-$version-linux-amd64.deb"; done

[ "$found" = 1 ] || { echo "No bundles in $bundle" >&2; exit 1; }
