#!/bin/sh
# codecs.sh <variant>: for the public codec set, take aptX out of what the third-party stage
# built: libfreeaptx is removed and bluez-alsa made again without it. private: nothing to do.
set -eu
[ "$1" = public ] || exit 0
B=$OUT/buildroot
rm -f /tmp/git-unknown
br() { nice make -C $BRSRC O=$B BR2_EXTERNAL=$PROJECT/buildroot BR2_JLEVEL=6 "$@"; }
run() {
    log=$OUT/logs/codecs-$1.log; shift
    br "$@" > $log 2>&1 || { tail -n 120 $log; exit 1; }
}
run configure y2_production_defconfig
if grep -E '^BR2_PACKAGE_(LIBFREEAPTX|Y2_CODEC_APTX)=y' $B/.config; then
    echo 'public build: aptX still configured'; exit 1
fi
run dirclean libfreeaptx-dirclean bluez-alsa-dirclean
rm -rf $B/per-package/libfreeaptx $B/per-package/bluez-alsa
# Buildroot fills the package's folder with hard links to its dependencies' files, and each would copy
# that file up into this layer (4.7 GB): plain copies are made, and removed again below, as branch.sh
# does. The build folder stays: legal-info reads the licence there. Buildroot's file is put back, as
# the branches change the same line.
mk=$BRSRC/package/pkg-utils.mk
cp -p $mk /tmp/pkg-utils.mk
sh /usr/local/lib/rsync_guard.sh branch $mk
run bluez-alsa bluez-alsa printvars VARS=BLUEZ_ALSA_DIR
cp -p /tmp/pkg-utils.mk $mk
dir=$(sed -n 's/^BLUEZ_ALSA_DIR=//p' $OUT/logs/codecs-bluez-alsa.log)
[ -d "$dir" ] || { echo "public build: no build folder of bluez-alsa: '$dir'"; exit 1; }
own=$(mktemp -d)
python3 /usr/local/lib/carry.py bluez-alsa "$dir" $B $own
rm -rf $B/per-package/bluez-alsa
mv $own/per-package/bluez-alsa $B/per-package/
rm -rf $own /tmp/pkg-utils.mk
# Kconfig leaves a record of every option it knows (buildroot-config), set or not.
if find $B/per-package $B/build -name '*freeaptx*' ! -path '*/buildroot-config/*' | grep .; then
    echo 'public build: libfreeaptx is still there'; exit 1
fi
[ ! -e /tmp/git-unknown ] ||
    { echo 'CODECS GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; exit 1; }
