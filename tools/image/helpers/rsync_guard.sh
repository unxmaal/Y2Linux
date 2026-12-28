#!/bin/sh
# rsync_guard.sh branch|layer|root <package/pkg-utils.mk>: change one rsync line of Buildroot, and fail
# unless that line is there exactly once as expected.
#   branch  preparing a per-package folder copies instead of hard-linking: a link to a file of a
#           lower layer copies that file up into this layer.
#   layer   the same folder still hard-links, but a set of hard links below is not looked for: see root.
#   root    the finalize copies are made without --hard-links: across layers overlayfs can report
#           one inode number for two files of a hard-link set, and rsync then dies.
set -eu
mode=$1 mk=$2
case $mode in
    branch)
        OLD=$(printf '\t\t\t%s' 'rsync -a --hard-links --link-dest=$(PER_PACKAGE_DIR)/$(pkg)/$(2)/ \')
        NEW=$(printf '\t\t\t%s' 'rsync -a \') ;;
    layer)
        OLD=$(printf '\t\t\t%s' 'rsync -a --hard-links --link-dest=$(PER_PACKAGE_DIR)/$(pkg)/$(2)/ \')
        NEW=$(printf '\t\t\t%s' 'rsync -a --link-dest=$(PER_PACKAGE_DIR)/$(pkg)/$(2)/ \') ;;
    root)
        OLD=$(printf '\t\t\t%s' '| rsync -a --hard-links --files-from=- --no-R -r $(PER_PACKAGE_DIR) $(3))')
        NEW=$(printf '\t\t\t%s' '| rsync -a --files-from=- --no-R -r $(PER_PACKAGE_DIR) $(3))') ;;
    *) echo "rsync_guard: unknown mode $mode" >&2; exit 2 ;;
esac
export OLD NEW
if ! awk '$0 == ENVIRON["OLD"] { $0 = ENVIRON["NEW"]; n++ } { print } END { exit n != 1 }' \
        "$mk" > "$mk.guard"; then
    rm -f "$mk.guard"
    echo "rsync_guard $mode: Buildroot's rsync line in $mk is not the expected one" >&2
    exit 1
fi
cat "$mk.guard" > "$mk"
rm "$mk.guard"
