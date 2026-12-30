#!/usr/bin/env bash
# Prints the version of Walltone, which only Cargo.toml has.
sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$(dirname "${BASH_SOURCE[0]}")/../Cargo.toml"
