#!/usr/bin/env bash
# Run from Git Bash on Windows. See README.md for the PowerShell commands.
set -eu
cd "$(dirname "$0")"
cargo build --release --locked
python package-release.py
