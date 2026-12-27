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
run bluez-alsa bluez-alsa
# Kconfig leaves a record of every option it knows (buildroot-config), set or not.
if find $B/per-package $B/build -name '*freeaptx*' ! -path '*/buildroot-config/*' | grep .; then
    echo 'public build: libfreeaptx is still there'; exit 1
fi
[ ! -e /tmp/git-unknown ] ||
    { echo 'CODECS GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; exit 1; }
