#!/bin/sh
# layer.sh <number>: build one layer of the third-party packages on the ones below it: those that
# layers.py put in this layer, and no other. layer.sh end: the lists of all layers together.
set -eu
B=$OUT/buildroot L=$OUT/logs
br() { nice make -C $BRSRC O=$B BR2_EXTERNAL=$PROJECT/buildroot "$@"; }
run() {
    log=$L/$1.log; shift
    br "$@" > $log 2>&1 || { tail -n 120 $log; exit 1; }
}
# Two jobs write into one log: a package's line can begin behind another's unfinished one.
built() {
    sed 's/\x1b\[[0-9;]*m//g;s/\x1b(B//g' "$@" |
        grep -oE '>>> [^ ]+ [^ ]* (Extracting|Patching|Configuring|Building|Installing)' |
        awk '{print $2}' | sort -u
}
if [ "$1" = end ]; then
    cp $B/.config $OUT/config.third
    br -s --no-print-directory printvars VARS=PACKAGES | sed -n 's/^PACKAGES=//p' |
        tr ' ' '\n' | sed '/^$/d' | sort -u > $L/third.packages
    sort -u $L/third-*.built > $L/third.built
    missing=$(sort -u $L/third.packages | comm -23 - $L/third.built)
    [ -z "$missing" ] || { echo "third-party: in no layer:" $missing; exit 1; }
    echo "third-party: built $(wc -l < $L/third.built) packages"
    [ ! -e /tmp/git-unknown ] ||
        { echo 'THIRD-PARTY GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; }
    exit 0
fi
n=$1 packages=$(cat /tmp/packages)
mkdir -p $L
while read -r path; do rm "$PROJECT/$path"; done < /tmp/removed
run third-$n-configure y2_production_defconfig
mk=$BRSRC/package/pkg-utils.mk
cp -p $mk /tmp/pkg-utils.mk
# The first layer has nothing below it.
[ "$n" = 0 ] || sh /usr/local/lib/rsync_guard.sh layer $mk
[ -z "$packages" ] || run third-$n-packages -j4 BR2_JLEVEL=4 $packages
cp -p /tmp/pkg-utils.mk $mk
rm /tmp/pkg-utils.mk
: > $L/third-$n.built
[ -z "$packages" ] || built $L/third-$n-packages.log > $L/third-$n.built
other=$(printf '%s\n' $packages | sort -u | comm -13 - $L/third-$n.built)
[ -z "$other" ] || { echo "layer $n: built packages of another layer:" $other; exit 1; }
echo "layer $n: built $(wc -l < $L/third-$n.built) of $(printf '%s\n' $packages | wc -l) packages"
