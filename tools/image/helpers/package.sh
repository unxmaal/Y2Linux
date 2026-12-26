#!/bin/sh
# package.sh [package.py options]: in the package stage's container, without a network. Package
# the build, validate it, and copy the results to /export.
set -eu
umask 022
cd $PROJECT
build=out/${OUT##*/}
export Y2_GIT_COMMIT=$(cat $build/kernel-source-commit)
python3 tools/production/package.py --build $build --output $build-install "$@"
python3 tools/production/validate.py $build-install --build $build
cp -a --sparse=always $build-install /export/install
cp $build/make-data.sh /export/
