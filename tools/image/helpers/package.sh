#!/bin/sh
# package.sh [package.py options]: in the package stage's container, without a network. Package
# the build, validate it, and copy the results to /export.
set -eu
umask 022
cd $PROJECT
build=out/${OUT##*/}
# The root's tar and ext4: the output folder's, if they are still what the build made.
sh /usr/local/lib/root_images.sh /root-images $build
# The owner's keys, on this container's stdin, go into the root's tar and ext4 before anything
# reads them. No program after that has a stdin to read them from.
python3 /usr/local/lib/keyroot.py $build
exec </dev/null
export Y2_GIT_COMMIT=$(cat $build/kernel-source-commit)
python3 tools/production/package.py --build $build --output $build-install "$@"
python3 tools/production/validate.py $build-install --build $build
cp -a --sparse=always $build-install /export/install
cp $build/make-data.sh /export/
