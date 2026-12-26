#!/bin/sh
# package.sh [package.py options]: in the package stage's container, without a network. Package
# the build, validate it, and copy the results to /export.
set -eu
umask 022
cd $PROJECT
build=out/${OUT##*/}
# The owner's keys, given to this container as variables, go into the root's tar and ext4 before
# anything reads them. No program after that has them.
python3 /usr/local/lib/keyroot.py $build
unset Y2_LASTFM_API_KEY Y2_LASTFM_SHARED_SECRET Y2_REPORT_UPLOAD_KEY
export Y2_GIT_COMMIT=$(cat $build/kernel-source-commit)
python3 tools/production/package.py --build $build --output $build-install "$@"
python3 tools/production/validate.py $build-install --build $build
cp -a --sparse=always $build-install /export/install
cp $build/make-data.sh /export/
