#!/bin/sh
# images.sh <variant>: in the locked environment, what tools/production/build.py makes after the
# root: rescue archive, both device trees, both boot images. /build is laid out as its output
# folder, /project holds the sources, /src the patched kernel. The results are left in /out.
set -eu
cd /project
python3 -m tools.build.dev_initramfs --production
Y2_DTS=innioasis-y2-production.dts sh tools/build/dtb.sh
Y2_DTS=innioasis-y2-production.dts Y2_DTB_OUT=/build/y2-recovery.dtb \
    Y2_DTS_DEFINES=-DY2_RECOVERY sh tools/build/dtb.sh
python3 -m tools.validation.dev_artifacts /build --package --production
# The record run.py keeps of the overlays it gave the kernel.
python3 - <<PY
import json, tempfile
from pathlib import Path
from tools.build.run import touch_changed_overlays
specs = json.loads(Path('kernel/patches/manifest.json').read_text())['overlays']
touch_changed_overlays(Path('/build'), specs, [tempfile.mkstemp()[1] for _ in specs])
PY
mkdir /out
cd /build
cp layout.json rescue-manifest.json display.ko initramfs.cpio initramfs.cpio.gz initrd-size.h \
    y2.dtb y2-recovery.dtb y2.preprocessed.dts y2-recovery.preprocessed.dts BOOTIMG.img \
    RECOVERY.img zImage-dtb zImage-recovery-dtb .y2-overlays.json /out/
echo "$1" > /out/codec-variant
