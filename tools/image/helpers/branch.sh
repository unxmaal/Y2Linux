#!/bin/sh
# branch.sh <name> <package>...: build these packages on the third-party stage and leave in
# $OUT/carry only what the final step needs of them: stamps, file lists and their own files.
# Everything else of theirs is removed here, so that it is not in this stage's layer.
set -eu
name=$1; shift
jobs=$(sh /usr/local/lib/jobs.sh $name)
B=$OUT/buildroot C=$OUT/carry
export CARGO_BUILD_JOBS=$jobs
# The third-party step's list, printed there.
rm -f /tmp/git-unknown
br() { nice make -C $BRSRC O=$B BR2_EXTERNAL=$PROJECT/buildroot BR2_JLEVEL=$jobs "$@"; }
run() {
    log=$OUT/logs/$1.log; shift
    br "$@" > $log 2>&1 || { tail -n 120 $log; exit 1; }
}
# Preparing a per-package folder normally hard-links the dependencies' files. Plain copies are
# made instead (they are deleted below with the folder), see rsync_guard.sh.
sh /usr/local/lib/rsync_guard.sh branch $BRSRC/package/pkg-utils.mk
mkdir -p $C/logs $C/buildroot/build $C/buildroot/per-package
run $name-configure y2_production_defconfig
for p in "$@"; do
    # printvars in the same run: reading Buildroot's makefiles takes a quarter of a minute.
    var=$(echo $p | tr a-z- A-Z_)_DIR
    run $name-$p $p printvars VARS=$var
    dir=$(sed -n "s/^$var=//p" $log)
    [ -d "$dir" ] || { echo "$name: no build folder of $p: '$dir'"; exit 1; }
    python3 /usr/local/lib/carry.py $p "$dir" $B $C/buildroot
    rm -rf "$dir" $B/per-package/$p
done
for p in "$@"; do cat $OUT/logs/$name-$p.log; done | grep '>>> ' |
    sed 's/\x1b\[[0-9;]*m//g;s/\x1b(B//g' | awk '{print $2}' | sort -u > $C/logs/$name.built
printf '%s\n' "$@" | sort > /tmp/wanted
echo "$name: built:" $(cat $C/logs/$name.built)
cmp /tmp/wanted $C/logs/$name.built || { echo "$name: built other packages than asked"; exit 1; }
cp $OUT/logs/$name-*.log $C/logs/
[ ! -e /tmp/git-unknown ] ||
    { echo "$name GIT QUERIES WITHOUT ANSWER:"; sort /tmp/git-unknown | uniq -c; exit 1; }
du -sm $C/buildroot
