#!/bin/bash
# Build + ad-hoc-sign the VZ microVM helper with the virtualization entitlement.
# VZ accepts ad-hoc signing (verified macOS 26.5) — no Developer provisioning.
set -euo pipefail
cd "$(dirname "$0")"
clang -framework Virtualization -framework Foundation -fobjc-arc -O2 -o wandroid-vz wandroid-vz.m
codesign --entitlements wandroid-vz.entitlements -s - --force wandroid-vz
echo "built + signed: $(pwd)/wandroid-vz"
