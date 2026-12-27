#!/bin/sh
# SPDX-FileCopyrightText: 2026 The Stintory Contributors
# SPDX-License-Identifier: AGPL-3.0-or-later

# Writes the release version into the build: scripts/stamp-version.sh 2026.12.1
#
# The release workflow runs it just before it builds and doesn't commit the
# result. The git tag is the record of a version; the repository keeps the
# placeholder 0.0.0, which local builds show.
#
# Changes the workspace version and the internal crate dependencies in
# Cargo.toml, and the workspace members in Cargo.lock (the builds use
# --locked). Everything else (the desktop app, the server, the Flatpak)
# reads the version from Cargo.toml.
#
# Needs cargo.

set -eu
cd "$(dirname "$0")/.."

if [ $# -ne 1 ] || ! printf '%s\n' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'; then
	echo "usage: $0 <version>   (e.g. 2026.12.1)" >&2
	exit 2
fi
new=$1

# [workspace.package] version and the internal crates (path = "crates/…")
sed -i \
	-e "/^\[workspace\.package\]/,/^\[/s/^version *= *\"[^\"]*\"/version = \"$new\"/" \
	-e "/path = \"crates\//s/version = \"[^\"]*\"/version = \"$new\"/" \
	Cargo.toml

# the workspace members in Cargo.lock, without updating any dependency
cargo update --workspace --offline --quiet 2>/dev/null || cargo update --workspace --quiet

if ! grep -q "^version = \"$new\"" Cargo.toml; then
	echo "error: the version in Cargo.toml wasn't changed to $new" >&2
	exit 1
fi
echo "Stamped version $new"
