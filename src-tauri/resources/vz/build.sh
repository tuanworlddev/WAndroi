#!/bin/bash
# Build + sign the VZ microVM helper. Requires clang + macOS SDK (Command
# Line Tools are enough — no full Xcode). Ad-hoc signing is sufficient:
# VZ accepts the com.apple.security.virtualization entitlement ad-hoc
# (verified on macOS 26.5). Output: wandroid-vz.
set -euo pipefail
cd "$(dirname "$0")"
clang -framework Virtualization -framework Foundation -fobjc-arc -O2 -o wandroid-vz wandroid-vz.m
codesign --entitlements wandroid-vz.entitlements -s - --force wandroid-vz
echo "built + signed: $(pwd)/wandroid-vz"
