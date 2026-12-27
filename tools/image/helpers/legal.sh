#!/bin/sh
# legal.sh <variant>: Buildroot's legal-info of the finished public root. Our packages came from their
# branches as stamps alone, without a build folder (carry.py); their licence files and patch lists are
# read from there, so they are unpacked and patched again. Nothing is configured, built or installed.
set -eu
[ "$1" = public ] || { echo "legal: a release is public, this root is $1"; exit 1; }
B=$OUT/buildroot log=$OUT/logs/legal-info.log
# The list of the steps before, printed or refused there.
rm -f /tmp/git-unknown
br() { nice make -C $BRSRC O=$B BR2_EXTERNAL=$PROJECT/buildroot "$@"; }
ours=
for dir in $B/build/y2-* $B/build/reborn-*; do
    [ -z "$(ls "$dir")" ] || continue
    ours="$ours $dir"
    rm -f "$dir/.stamp_downloaded" "$dir/.stamp_extracted" "$dir/.stamp_rsynced" "$dir/.stamp_patched"
done
[ -n "$ours" ] || { echo 'legal: no package without its build folder: carry.py or this script changed'; exit 1; }
br legal-info > $log 2>&1 || { tail -n 120 $log; exit 1; }
for dir in $ours; do
    [ -n "$(ls "$dir")" ] || { echo "legal: not unpacked: $dir"; exit 1; }
    echo "legal: unpacked ${dir##*/}"
done
if sed 's/\x1b\[[0-9;]*m//g;s/\x1b(B//g' $log | grep -E '^>>> .* (Configuring|Building|Installing to .*)$'; then
    echo 'legal: packages were built again'; exit 1
fi
[ ! -e /tmp/git-unknown ] ||
    { echo 'LEGAL GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; exit 1; }
