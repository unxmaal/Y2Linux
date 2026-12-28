#!/bin/sh
# modules.sh DOWNLOADS SOURCE GO OUT: what tailscaled needs of its Go modules. go checks each against go.sum.
set -eu
T=$(mktemp -d "$1/.modules.XXXXXX"); trap 'chmod -R u+w "$T"; rm -rf "$T"' EXIT
mkdir "$T/go" "$T/src"
tar -xzf "$1/$3" --strip-components=1 -C "$T/go"; tar -xzf "$1/$2" --strip-components=1 -C "$T/src"
export GOROOT="$T/go" GOPATH="$T/path" GOCACHE="$T/cache" GOPROXY=https://proxy.golang.org GOSUMDB=sum.golang.org
cd "$T/src"; GOFLAGS= "$T/go/bin/go" mod vendor
"$T/go/bin/go" list -deps -tags "$Y2_TAGS" -f '{{.Dir}}' ./cmd/tailscaled | grep "^$T/src/vendor/" | sed "s#^$T/src/##" >"$T/dirs"
# Every module's licence, and Go's own, in one file for legal-info.
"$T/go/bin/go" list -deps -tags "$Y2_TAGS" -f '{{with .Module}}{{if not .Main}}{{.Path}}{{end}}{{end}}' ./cmd/tailscaled |
    grep . | LC_ALL=C sort -u >"$T/modules"
{ printf '==== Go\n'; cat "$T/go/LICENSE"
  while read -r m; do
      f=$(find "vendor/$m" -maxdepth 1 -name 'LICENSE*' | head -n 1); [ -n "$f" ] || { echo "no licence: $m" >&2; exit 1; }
      printf '\n==== %s\n' "$m"; cat "$f"
  done <"$T/modules"; } >MODULE-LICENSES
{ printf '%s\n' MODULE-LICENSES vendor/modules.txt; xargs -I{} find {} -type f <"$T/dirs"; } | LC_ALL=C sort -u >"$T/list"
tar --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX --mtime=@0 -cf - -T "$T/list" | gzip -9n >"$T/out"
mv "$T/out" "$4"
