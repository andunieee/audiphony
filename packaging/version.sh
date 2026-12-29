#!/usr/bin/env sh
# The version of the packages: the last v* git tag, without the "v" (0.0.0 without one).
tag=$(git -C "$(dirname "$0")/.." describe --tags --match 'v[0-9]*' --abbrev=0 2>/dev/null) || tag=v0.0.0
echo "${tag#v}"
