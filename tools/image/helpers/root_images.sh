#!/bin/sh
# root_images.sh FOLDER BUILD: in the packaging container, put the root's tar and ext4 image, which
# build.py wrote to its output folder and mounts at FOLDER, where Buildroot has them in BUILD.
# BUILD/root-images.sha256 is of the root's own step and came with this container's image, not from
# FOLDER: a file that differs or is missing is named and ends packaging. The copies are what is
# checked and used; nothing is written to FOLDER. package.py makes Y2ROOT.img sparse from its copy.
set -eu
images=$2/buildroot/images
mkdir -p "$images"
for name in rootfs.tar rootfs.ext2; do
    grep -q "  $name\$" "$2/root-images.sha256" || { echo "$name: no sum from the build"; exit 1; }
    [ -f "$1/$name" ] || { echo "$name: not in the output folder"; exit 1; }
    cp "$1/$name" "$images/$name"
done
sums=$(readlink -f "$2/root-images.sha256")
(cd "$images" && sha256sum -c "$sums") ||
    { echo 'the output folder no longer holds the root the build made'; exit 1; }
ln -s rootfs.ext2 "$images/rootfs.ext4"
