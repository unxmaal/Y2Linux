#!/bin/sh
# keys.sh: the key stage. With a label, write the owner's key files from the mounted secrets and
# put the root together again, as the old way does, so that post-build installs them.
set -eu
[ -n "$KEYS_LABEL" ] || exit 0
export Y2_GIT_COMMIT=$GIT_COMMIT Y2_GIT_TIME=$GIT_TIME Y2_GIT_DESCRIBE=$GIT_DESCRIBE
export Y2_REBORN_COMMIT=$REBORN_COMMIT Y2_PLATFORM_TREE=$PLATFORM_TREE Y2_BUILD_ID=$BUILD_ID
# The third-party step's list, printed there.
rm -f /tmp/git-unknown
br() { nice make -C $BRSRC O=$OUT/buildroot BR2_EXTERNAL=$PROJECT/buildroot "$@"; }
# The old way's key functions are imported from its build script, which reads Reborn's FFmpeg
# version when it is loaded.
Y2_REBORN_SOURCE=/tmp/reborn python3 /usr/local/lib/keys.py $PROJECT $OUT /run/secrets/lastfm /run/secrets/report
# As the old way does before it builds the root again: an empty target folder.
rm -rf $OUT/buildroot/target
log=$OUT/logs/keys.log
br -j2 BR2_JLEVEL=3 all > $log 2>&1 || { tail -n 120 $log; exit 1; }
if grep -E '>>> (reborn|y2-)' $log; then
    echo 'keys: one of our packages was built again'; exit 1
fi
for pair in lastfm-api.json:usr/share/reborn report-upload.json:usr/share/y2linux; do
    name=${pair%:*}
    [ ! -f $OUT/$name ] || cmp -s $OUT/$name $OUT/buildroot/target/${pair#*:}/$name ||
        { echo "keys: $name is not in the root"; exit 1; }
done
rm -f $OUT/lastfm-api.json $OUT/report-upload.json
[ ! -e /tmp/git-unknown ] ||
    { echo 'KEYS GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; exit 1; }
