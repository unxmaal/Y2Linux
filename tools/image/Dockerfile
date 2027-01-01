# syntax=docker/dockerfile:1.29.0@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# check=error=true
# The Y2 system image from committed sources. tools/image/build.py makes the contexts and passes
# every argument; nothing here asks git, and only the apt step has a network.
#   env-copy -> locked-env -> linux-source -> kernel-patched -> kernel-base -> kernel
#   env-unpack -> env-base -> env-check (compares the env folder) -> output
#   locked-env -> observer -> observer-test -> output
#   base -> rust (mounted into platform and reborn-build)
#   base -> br-source -> third-party -> codecs -> {small, platform, reborn-build} -> rootfs
#   rootfs -> images -> output
#   tests: kernel-check, quality-test, platform-test, reborn-test, root-test -> output, package
#   rootfs -> legal-run -> legal (a release's: licence folder, checks of the installed programs)
#   rootfs -> package (run afterwards by tools/image/package.py, with the stock firmware and the
#   owner's keys: no stage is given a key)
# WORK holds the two source trees inside the build and NAME the output folder below Y2Linux/out.
# Programs contain these paths: two builds compare byte for byte only with the same ones.
ARG WORK=/work
ARG NAME=image
ARG BUILDROOT_VERSION=2026.08

FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09 AS apt
RUN <<SH
set -eu
snapshot=https://snapshot.ubuntu.com/ubuntu/20261220T000000Z/
sed -i -E "s#http://(archive|security)\.ubuntu\.com/ubuntu/?#$snapshot#" \
    /etc/apt/sources.list.d/ubuntu.sources
# The image has no CA certificates yet; apt still checks the archive signatures.
apt-get -o Acquire::https::Verify-Peer=false update
apt-get -o Acquire::https::Verify-Peer=false install -y --no-install-recommends ca-certificates
apt-get update
apt-get install -y --no-install-recommends build-essential bc bison flex gawk cpio file rsync \
    unzip wget perl python3 python3-pyelftools pkg-config cmake xz-utils zstd bzip2 patch
rm -rf /var/lib/apt/lists/*
userdel -r ubuntu
useradd -m -u 1000 builder
SH
FROM apt AS base
ARG WORK NAME BUILDROOT_VERSION
ENV PROJECT=$WORK/Y2Linux REBORN=$WORK/Y2Reborn
ENV OUT=$PROJECT/out/$NAME
ENV BRSRC=$PROJECT/.cache/sources/buildroot-$BUILDROOT_VERSION
ENV BR2_DL_DIR=$PROJECT/.cache/buildroot-dl
ENV Y2_ARTIFACT_DIR=$OUT LC_ALL=C TZ=UTC PYTHONDONTWRITEBYTECODE=1 CARGO_BUILD_JOBS=6
RUN --network=none install -d -o builder -g builder "$WORK"

# The locked Alpine userspace of tools/build: the kernel and y2-observer are made in it, as today.
# Two copies: the first leaves out what one preparation writes otherwise than the next (apk's log with
# the time, the marker, the folders' umask; env.py ignores the same). The second is known by its content,
# so a userspace prepared anew does not build the kernel anew.
FROM scratch AS env-copy
COPY --from=env --chmod=go-w --exclude=.y2-build-lock --exclude=var/log/apk.log / /

FROM scratch AS locked-env
COPY --from=env-copy / /
ENV PATH=/usr/bin:/bin:/usr/sbin:/sbin

# The same userspace made again from the locked archives, as tools/build/prepare.py makes it.
# Its files are what the env folder's must be; the folder is what the stages above are given.
FROM base AS env-unpack
COPY --parents --from=proj tools/build/prepare.py tools/build/inputs.lock.json \
    tools/build/connectivity-host.lock.json /project/
COPY helpers/env.py /usr/local/lib/
RUN --network=none --mount=type=bind,from=downloads,target=/downloads \
    --mount=type=bind,from=apks,target=/apks PYTHONPATH=/project \
    python3 /usr/local/lib/env.py unpack /project/tools/build /downloads /apks /rootfs /packages

FROM scratch AS env-base
COPY --from=env-unpack /rootfs/ /
RUN --network=none --mount=type=bind,from=env-unpack,source=/packages,target=/packages <<SH
set -eu
repo='--force-non-repository --repositories-file /dev/null'
/sbin/apk add --no-network $repo /packages/base/*.apk
/sbin/apk add --no-network $repo /packages/extra/*.apk
SH

FROM base AS env-check
ARG TEST_RUN=
COPY helpers/env.py /usr/local/lib/
RUN --network=none --mount=type=bind,from=env,target=/env \
    --mount=type=bind,from=env-base,target=/fresh \
    python3 /usr/local/lib/env.py compare /env /fresh /env-checked

# The kernel. /src, /build and /project are the paths tools/build/run.py gives it.
FROM locked-env AS linux-source
ENV LC_ALL=C TZ=UTC PYTHONDONTWRITEBYTECODE=1
ENV ARCH=arm LLVM=1 CROSS_COMPILE=arm-linux-gnueabi-
ARG LINUX_ARCHIVE LINUX_SHA256
RUN --network=none --mount=type=bind,from=downloads,source=$LINUX_ARCHIVE,target=/tmp/linux.tar.xz \
    <<SH
set -eu
echo "$LINUX_SHA256  /tmp/linux.tar.xz" | sha256sum -c -
mkdir -p /src
tar -xf /tmp/linux.tar.xz -C /src --strip-components=1
SH

FROM linux-source AS kernel-patched
COPY --parents --from=proj kernel/patches /tmp/project/
COPY helpers/apply.py /tmp/apply.py
RUN --network=none python3 /tmp/apply.py /src /tmp/project/kernel/patches

# The whole source, for the device trees.
FROM kernel-patched AS kernel-source
COPY --from=proj kernel/platform /src/drivers/y2
COPY --from=proj kernel/audio /src/sound/soc/mediatek/mt6582

# The kernel's lower layer: every object that is not ours, so that a change of a driver compiles only
# ours. Our folders are empty here but for the headers the patched kernel includes, all named: they are
# in this stage's key, and one that is not named does not compile. kernel_base.py checks the result.
FROM kernel-patched AS kernel-base
ARG KERNEL_EPOCH BUILD_USER BUILD_HOST JOBS=
ENV SOURCE_DATE_EPOCH=$KERNEL_EPOCH KBUILD_BUILD_TIMESTAMP=@$KERNEL_EPOCH
ENV KBUILD_BUILD_USER=$BUILD_USER KBUILD_BUILD_HOST=$BUILD_HOST KBUILD_BUILD_VERSION=1
COPY --from=proj kernel/platform/spm.h /src/drivers/y2/
COPY --parents --from=proj kernel/config/production.config tools/build/check_config.py \
    kernel/platform/boot.h kernel/platform/clocks.h \
    kernel/platform/cpu-dvfs.h kernel/platform/local-timer.h \
    kernel/platform/msdc-rpm-policy.h kernel/platform/pm-journal.h \
    kernel/platform/pm-replay-trace.h kernel/platform/storage-layout.h \
    kernel/platform/storage-modes.h kernel/platform/storage-policy.h \
    kernel/platform/storage-tuning.h kernel/platform/usb-pm.h \
    /project/
COPY helpers/kernel_base.py /tmp/
WORKDIR /build
RUN --network=none <<SH
set -eu
config=/project/kernel/config/production.config
mkdir -p /src/sound/soc/mediatek/mt6582
: > /src/drivers/y2/Makefile
: > /src/sound/soc/mediatek/mt6582/Makefile
make -C /src O=/build/kernel KCONFIG_ALLCONFIG=$config allnoconfig
python3 /project/tools/build/check_config.py /build/kernel/.config $config
# It runs alone. Counted here: in the file of the shares another one would compile the kernel again.
jobs=$(nproc)
[ $jobs -le ${JOBS:-12} ] || jobs=${JOBS:-12}
# Every object, built in or of a module; nothing is linked, as that needs ours.
nice make -C /src O=/build/kernel -j$jobs KBUILD_MODULES=y .
python3 /tmp/kernel_base.py /build/kernel /src/drivers/y2/spm.h /project/kernel/platform/*.h
SH

FROM kernel-base AS kernel
ARG JOBS=
COPY --from=proj kernel/platform /src/drivers/y2
COPY --from=proj kernel/audio /src/sound/soc/mediatek/mt6582
COPY --parents --from=proj kernel/platform kernel/usb kernel/diagnostic /project/
# The object tree is removed in the same step: only the results and one generated header stay.
RUN --network=none <<SH
set -eu
jobs=$(nproc)
[ $jobs -le ${JOBS:-12} ] || jobs=${JOBS:-12}
nice make -C /src O=/build/kernel -j$jobs Image zImage modules
mkdir /out /headers
cd /build/kernel
tar -cf - .config System.map vmlinux arch/arm/boot/Image arch/arm/boot/zImage \
    arch/arm/boot/compressed/vmlinux modules.order include/config/kernel.release \
    $(find . -name '*.ko') | tar -xf - -C /out
cp arch/arm/include/generated/uapi/asm/unistd-eabi.h /headers/
cd /
rm -rf /build/kernel
SH

FROM scratch AS kernel-out
COPY --from=kernel /out/ /

# The defconfigs, apart, so that a change that only concerns our packages does not
# change what the third-party stage is given.
FROM base AS br-config
COPY --from=proj buildroot/Config.in buildroot/configs/y2_production_defconfig /in/
COPY helpers/cfg.py /
ARG VARIANT=private
RUN --network=none for m in third codecs full small tailscale fonts platform reborn; do \
    python3 /cfg.py $m /in /$m $VARIANT || exit 1; done

FROM base AS br-source
ARG SOURCE_DATE_EPOCH
ENV SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH E2FSPROGS_FAKE_TIME=$SOURCE_DATE_EPOCH
USER builder
COPY --chown=1000:1000 --from=downloads buildroot-$BUILDROOT_VERSION.tar.xz \
    $PROJECT/.cache/downloads/
COPY --chown=1000:1000 --from=dl ffmpeg/ $BR2_DL_DIR/ffmpeg/
COPY --chown=1000:1000 --parents --from=proj tools/production/prepare.py \
    tools/production/modernize_buildroot.py tools/production/ffmpeg9.py buildroot/inputs.lock.json \
    buildroot/patches $PROJECT/
COPY --chown=1000:1000 --from=reborn FFMPEG_VERSION /tmp/reborn/
RUN --network=none <<SH
set -eu
cd $PROJECT
Y2_REBORN_SOURCE=/tmp/reborn python3 - <<PY
import sys; sys.path.insert(0, '.')
from pathlib import Path
from tools.production.prepare import buildroot_source
from tools.production.modernize_buildroot import apply
from tools.production.ffmpeg9 import apply as ffmpeg9
p = Path('.').resolve()
source, _ = buildroot_source(p)
apply(source)
ffmpeg9(source, p/'.cache/buildroot-dl')
PY
SH

# The third-party packages, in layers on each other, so that a new or changed one builds its own
# layer and those above again, and not all of them. layers.py divides them and proves that none
# comes out otherwise than from the whole configuration.
FROM br-source AS third-plan
COPY --chown=1000:1000 --parents --from=proj buildroot/external.desc buildroot/external.mk \
    buildroot/package/libfreeaptx buildroot/package/libldac buildroot/package/y2-codec-experiments \
    buildroot/board/y2/busybox.fragment $PROJECT/
COPY --chown=1000:1000 --from=br-config /third/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /third/y2_production_defconfig $PROJECT/buildroot/configs/
COPY helpers/layers.py /usr/local/lib/
RUN --network=none python3 /usr/local/lib/layers.py plan $BRSRC \
    $PROJECT/.cache/downloads/buildroot-$BUILDROOT_VERSION.tar.xz $PROJECT/buildroot /tmp/plan

FROM third-plan AS third-archives
RUN --network=none --mount=type=bind,from=dl,target=/dl \
    python3 /usr/local/lib/layers.py archives /tmp/plan /dl

FROM base AS layer-base
ARG SOURCE_DATE_EPOCH
ENV SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH E2FSPROGS_FAKE_TIME=$SOURCE_DATE_EPOCH
USER builder
COPY helpers/git /usr/local/bin/git
COPY helpers/layer.sh helpers/rsync_guard.sh /usr/local/lib/

FROM layer-base AS layer-tools
COPY --chown=1000:1000 --from=third-plan /tmp/plan/0/project/ $PROJECT/
COPY --chown=1000:1000 --from=third-plan /tmp/plan/0/packages /tmp/plan/0/removed /tmp/
RUN --network=none \
    --mount=type=bind,rw,from=third-archives,source=/tmp/plan/0/dl,target=$BR2_DL_DIR \
    sh /usr/local/lib/layer.sh 0

FROM layer-tools AS layer-slow
COPY --chown=1000:1000 --from=third-plan /tmp/plan/1/project/ $PROJECT/
COPY --chown=1000:1000 --from=third-plan /tmp/plan/1/packages /tmp/plan/1/removed /tmp/
RUN --network=none \
    --mount=type=bind,rw,from=third-archives,source=/tmp/plan/1/dl,target=$BR2_DL_DIR \
    sh /usr/local/lib/layer.sh 1

FROM layer-slow AS layer-media
COPY --chown=1000:1000 --from=third-plan /tmp/plan/2/project/ $PROJECT/
COPY --chown=1000:1000 --from=third-plan /tmp/plan/2/packages /tmp/plan/2/removed /tmp/
RUN --network=none \
    --mount=type=bind,rw,from=third-archives,source=/tmp/plan/2/dl,target=$BR2_DL_DIR \
    sh /usr/local/lib/layer.sh 2

FROM layer-media AS layer-system
COPY --chown=1000:1000 --from=third-plan /tmp/plan/3/project/ $PROJECT/
COPY --chown=1000:1000 --from=third-plan /tmp/plan/3/packages /tmp/plan/3/removed /tmp/
RUN --network=none \
    --mount=type=bind,rw,from=third-archives,source=/tmp/plan/3/dl,target=$BR2_DL_DIR \
    sh /usr/local/lib/layer.sh 3

FROM layer-system AS layer-rest
COPY --chown=1000:1000 --from=third-plan /tmp/plan/4/project/ $PROJECT/
COPY --chown=1000:1000 --from=third-plan /tmp/plan/4/packages /tmp/plan/4/removed /tmp/
RUN --network=none \
    --mount=type=bind,rw,from=third-archives,source=/tmp/plan/4/dl,target=$BR2_DL_DIR \
    sh /usr/local/lib/layer.sh 4

FROM layer-rest AS third-party
COPY --chown=1000:1000 --from=br-source --exclude=.cache/sources $PROJECT/ $PROJECT/
COPY --chown=1000:1000 --from=dl --exclude=y2-* --exclude=ffmpeg . $BR2_DL_DIR/
RUN --network=none --mount=type=bind,from=third-plan,source=$PROJECT,target=/plan <<SH
set -eu
diff -r --no-dereference /plan/${BRSRC#$PROJECT/} $BRSRC
diff -r --no-dereference /plan/buildroot $PROJECT/buildroot
sh /usr/local/lib/layer.sh end
SH

# The codec set. Third-party is the same for both; the public one is taken apart here.
FROM third-party AS codecs
COPY --chown=1000:1000 --from=br-config /codecs/y2_production_defconfig $PROJECT/buildroot/configs/
COPY helpers/codecs.sh helpers/rsync_guard.sh helpers/carry.py /usr/local/lib/
ARG VARIANT=private
RUN --network=none sh /usr/local/lib/codecs.sh $VARIANT

# y2-observer.
FROM locked-env AS observer
COPY --parents --from=proj initramfs/start.S initramfs/init.c initramfs/*.h kernel/usb \
    kernel/diagnostic /project/
RUN --network=none clang --target=arm-linux-gnueabi -mcpu=cortex-a7 -marm -mfloat-abi=soft \
    -Os -fomit-frame-pointer -ffreestanding -fno-builtin -fno-stack-protector \
    -fno-unwind-tables -fno-asynchronous-unwind-tables -fno-pie -nostdlib -static \
    -fuse-ld=lld -Wl,--build-id=none,-e,_start,--gc-sections,-z,max-page-size=4096 \
    -Wall -Wextra -Werror /project/initramfs/start.S /project/initramfs/init.c -o /y2-observer

# Its self-test, as tools/build runs it: qemu-arm, one line, gone before it opens any device. It is
# the one built program the build starts.
FROM observer AS observer-test
ARG TEST_RUN=
RUN --network=none <<SH
set -eu
said=$(timeout 60 qemu-arm -cpu cortex-a7 /y2-observer --selftest)
[ "$said" = 'Y2DIAG SELFTEST ARM EABI OK' ] || { echo "y2-observer --selftest said: $said"; exit 1; }
echo "$said" > /observer-selftest
SH

# The Rust toolchain of the official archives, in the layout of a rustup folder.
FROM base AS rust
COPY --from=proj tools/build/rust-toolchain.lock.json /in/
COPY helpers/rust.py /usr/local/lib/
RUN --network=none --mount=type=bind,from=rust-dist,target=/dist \
    python3 /usr/local/lib/rust.py unpack /in/rust-toolchain.lock.json /dist /toolchain

# Our packages, in batches by how often they change, four of them side by side. Each leaves in $OUT/carry what the root needs of
# its packages: stamps, file lists and own files. They share the jobs (jobs.sh).
FROM codecs AS branch
COPY helpers/branch.sh helpers/carry.py helpers/jobs.sh helpers/rsync_guard.sh /usr/local/lib/
COPY --chown=1000:1000 --parents --from=proj buildroot/external.desc buildroot/external.mk $PROJECT/

FROM branch AS small
COPY --chown=1000:1000 --parents --from=proj buildroot/package/y2-connectivity \
    buildroot/package/y2-gpu-check buildroot/package/y2-mtp buildroot/package/y2-update \
    buildroot/package/y2-session tools/connectivity tools/graphics tools/update tools/usb \
    kernel/platform/connectivity/protocol.h kernel/platform/connectivity/calibration.h $PROJECT/
COPY --chown=1000:1000 --from=br-config /small/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /small/y2_production_defconfig $PROJECT/buildroot/configs/
COPY --chown=1000:1000 --parents --from=dl y2-mtp $BR2_DL_DIR/
COPY --chown=1000:1000 --from=linux-source /src/include/uapi/linux/openat2.h \
    $PROJECT/.cache/sources/linux-6.18/include/uapi/linux/
COPY --chown=1000:1000 --from=kernel /headers/unistd-eabi.h \
    $OUT/kernel/arch/arm/include/generated/uapi/asm/
ARG JOBS=
RUN --network=none sh /usr/local/lib/branch.sh small y2-connectivity y2-gpu-check y2-mtp \
    y2-session y2-update

FROM branch AS tailscale
COPY --chown=1000:1000 --parents --from=proj buildroot/package/y2-tailscale $PROJECT/
COPY --chown=1000:1000 --from=br-config /tailscale/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /tailscale/y2_production_defconfig \
    $PROJECT/buildroot/configs/
COPY --chown=1000:1000 --parents --from=dl y2-tailscale $BR2_DL_DIR/
ARG JOBS=
RUN --network=none sh /usr/local/lib/branch.sh tailscale y2-tailscale

FROM branch AS fonts
# Only for the order, as programs below: this file is the same after every change of Tailscale.
COPY --from=tailscale /tmp/wanted /tmp/after-tailscale
COPY --chown=1000:1000 --parents --from=proj buildroot/package/y2-font-* $PROJECT/
COPY --chown=1000:1000 --from=br-config /fonts/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /fonts/y2_production_defconfig $PROJECT/buildroot/configs/
COPY --chown=1000:1000 --parents --from=dl y2-font-* $BR2_DL_DIR/
ARG JOBS=
RUN --network=none sh /usr/local/lib/branch.sh fonts y2-font-noto-cjk y2-font-noto-emoji \
    y2-font-noto-symbols y2-font-noto-symbols2

FROM branch AS platform
COPY --chown=1000:1000 --parents --from=proj buildroot/package/y2-platform platform $PROJECT/
COPY --chown=1000:1000 --from=br-config /platform/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /platform/y2_production_defconfig \
    $PROJECT/buildroot/configs/
ARG PLATFORM_TREE JOBS=
RUN --network=none --mount=type=bind,from=rust,source=/toolchain/bin,target=/opt/rust/bin \
    --mount=type=bind,from=rust,source=/toolchain/lib,target=/opt/rust/lib <<SH
set -eu
export Y2_PLATFORM_CARGO=/opt/rust/bin/cargo Y2_PLATFORM_TREE=$PLATFORM_TREE
sh /usr/local/lib/branch.sh platform y2-platform
SH

FROM branch AS reborn-build
COPY --chown=1000:1000 --parents --from=proj buildroot/package/reborn \
    tools/production/application.py $PROJECT/
COPY --chown=1000:1000 --from=br-config /reborn/Config.in $PROJECT/buildroot/
COPY --chown=1000:1000 --from=br-config /reborn/y2_production_defconfig $PROJECT/buildroot/configs/
COPY --chown=1000:1000 --from=reborn . $REBORN/
ARG REBORN_COMMIT JOBS=
RUN --network=none --mount=type=bind,from=rust,source=/toolchain/bin,target=/opt/rust/bin \
    --mount=type=bind,from=rust,source=/toolchain/lib,target=/opt/rust/lib <<SH
set -eu
export REBORN_CARGO=/opt/rust/bin/cargo Y2_REBORN_COMMIT=$REBORN_COMMIT
sh /usr/local/lib/branch.sh reborn reborn
SH

# The small programs post-build needs, made with the toolchain of the stages above.
FROM codecs AS programs
# Only for the order: a step more beside the branches would be a job more.
COPY --from=small /tmp/wanted /tmp/after-small
COPY --chown=1000:1000 --parents --from=proj tools/development/fbtest.c \
    tools/development/abi-check.c tools/development/audio-fixtures.py \
    tools/production/usb-status.c tools/production/platform-start.c \
    tools/production/offline-charge.c tools/graphics/offline-charge-art.h kernel/usb \
    kernel/diagnostic $PROJECT/
RUN --network=none <<SH
set -eu
cd $PROJECT
mkdir -p /tmp/prog
cc=$OUT/buildroot/per-package/toolchain-external-bootlin/host/bin/arm-linux-gcc
$cc -Os -Wall -Wextra -Werror tools/development/fbtest.c -o /tmp/prog/y2-fbtest
$cc -Os -Wall -Wextra -Werror -mcpu=cortex-a7 -mfpu=neon-vfpv4 -mfloat-abi=hard -marm -pthread \
    tools/development/abi-check.c -o /tmp/prog/y2-abi-check
for n in usb-status platform-start offline-charge; do
    $cc -Os -Wall -Wextra -Werror tools/production/$n.c -o /tmp/prog/y2-$n
done
python3 tools/development/audio-fixtures.py /tmp/prog/audio
SH

# The root takes the branches' install results and builds none of our packages again.
FROM codecs AS rootfs
COPY --chown=1000:1000 --parents --from=proj buildroot/external.desc buildroot/external.mk \
    buildroot/Config.in buildroot/package tools/production/application.py $PROJECT/
COPY --chown=1000:1000 --from=br-config /full/y2_production_defconfig $PROJECT/buildroot/configs/
COPY --chown=1000:1000 --from=reborn Cargo.toml $REBORN/
COPY --chown=1000:1000 --from=small $OUT/carry/buildroot/ $OUT/buildroot/
COPY --chown=1000:1000 --from=tailscale $OUT/carry/buildroot/ $OUT/buildroot/
COPY --chown=1000:1000 --from=fonts $OUT/carry/buildroot/ $OUT/buildroot/
COPY --chown=1000:1000 --from=platform $OUT/carry/buildroot/ $OUT/buildroot/
COPY --chown=1000:1000 --from=reborn-build $OUT/carry/buildroot/ $OUT/buildroot/
# Without the fragment busybox was built with: it is in the third-party stage, whose key it is part
# of. A second copy has the commit's time, and Buildroot built busybox again when that was newer.
COPY --chown=1000:1000 --parents --from=proj --exclude=**/busybox.fragment buildroot/board \
    tools/production/codec_manifest.py \
    tools/production/codec-sources.json tools/production/service_guards.py \
    tools/production/verify-ffmpeg.py tools/production/release.json \
    initramfs/production/storage.sh platform/capabilities.json tools/update/trust.json \
    tools/update/channel.json tools/update/parts.py kernel/config/production.config $PROJECT/
COPY --chown=1000:1000 --from=linux-source /src/Makefile $PROJECT/.cache/sources/linux-6.18/
COPY helpers/versions.py helpers/jobs.sh helpers/rsync_guard.sh /usr/local/lib/
COPY --chown=1000:1000 --from=programs /tmp/prog/ $OUT/
COPY --chown=1000:1000 --from=observer /y2-observer $OUT/
ARG GIT_COMMIT GIT_TIME GIT_DESCRIBE BUILD_ID REBORN_COMMIT PLATFORM_TREE JOBS= IMAGE_NUMBER=0 VARIANT=private
RUN --network=none <<SH
set -eu
# The third-party step's list, printed there.
rm -f /tmp/git-unknown
export Y2_GIT_COMMIT=$GIT_COMMIT Y2_GIT_TIME=$GIT_TIME Y2_GIT_DESCRIBE=$GIT_DESCRIBE
export Y2_REBORN_COMMIT=$REBORN_COMMIT Y2_PLATFORM_TREE=$PLATFORM_TREE
python3 /usr/local/lib/versions.py $PROJECT $REBORN $OUT/versions.json $GIT_COMMIT $REBORN_COMMIT \
    $IMAGE_NUMBER $VARIANT
echo $GIT_COMMIT > $OUT/kernel-source-commit
export Y2_BUILD_ID=$BUILD_ID
br() { nice make -C $BRSRC O=$OUT/buildroot BR2_EXTERNAL=$PROJECT/buildroot "$@"; }
mkdir -p $OUT/logs
log=$OUT/logs/rootfs-configure.log
br y2_production_defconfig > $log 2>&1 || { tail -n 120 $log; exit 1; }
cp $OUT/buildroot/.config $OUT/config.full
# The finalize copies need no hard links (today's rootfs has none), and across layers they fail.
sh /usr/local/lib/rsync_guard.sh root $BRSRC/package/pkg-utils.mk
log=$OUT/logs/rootfs.log
# BR2_JLEVEL is given here, not in the defconfig: the .config keeps the commit's own value.
br -j2 BR2_JLEVEL=$(sh /usr/local/lib/jobs.sh root) all > $log 2>&1 || { tail -n 120 $log; exit 1; }
grep -h '>>> ' $log | sed 's/\x1b\[[0-9;]*m//g;s/\x1b(B//g' | awk '{print $2}' |
    sort -u > $OUT/logs/rootfs.built
echo "rootfs: steps for:" $(cat $OUT/logs/rootfs.built)
# Every package is built below: the third-party ones by name, ours by theirs.
[ -s $OUT/logs/third.built ]
again=$(grep -xF -f $OUT/logs/third.built $OUT/logs/rootfs.built || :
    grep -E '^(reborn|y2-)' $OUT/logs/rootfs.built || :)
if [ -n "$again" ]; then
    echo "rootfs built again:" $again; exit 1
fi
python3 $PROJECT/tools/production/verify-ffmpeg.py --buildroot-output $OUT/buildroot
[ ! -e /tmp/git-unknown ] ||
    { echo 'ROOTFS GIT QUERIES WITHOUT ANSWER:'; sort /tmp/git-unknown | uniq -c; exit 1; }
# What packaging checks the output folder's copies against.
(cd $OUT/buildroot/images && sha256sum rootfs.tar rootfs.ext2 > $OUT/root-images.sha256)
# For the root's check, under a name without a pattern: for one BuildKit reads the whole tree.
mkdir -p $OUT/ffmpeg-built
cd $OUT/buildroot
cp --parents build/ffmpeg-*/config*.h $OUT/ffmpeg-built/
SH

# Rescue archive, device trees and boot images, in the locked environment as today.
FROM locked-env AS images
ARG WORK NAME KERNEL_EPOCH BUILD_USER BUILD_HOST VARIANT=private
ENV LC_ALL=C TZ=UTC PYTHONDONTWRITEBYTECODE=1 ARCH=arm LLVM=1 CROSS_COMPILE=arm-linux-gnueabi-
ENV Y2_ARTIFACT_DIR=/build SOURCE_DATE_EPOCH=$KERNEL_EPOCH KBUILD_BUILD_TIMESTAMP=@$KERNEL_EPOCH
ENV KBUILD_BUILD_USER=$BUILD_USER KBUILD_BUILD_HOST=$BUILD_HOST KBUILD_BUILD_VERSION=1
COPY --parents --from=proj tools/build/dev_initramfs.py tools/build/dtb.sh \
    tools/build/bootimage.py tools/build/check_config.py tools/build/regulatory.py \
    tools/build/run.py tools/validation tools/production/y2-status initramfs kernel/dts \
    kernel/platform/clocks.h kernel/platform/mt6582-clk.h kernel/patches/manifest.json \
    kernel/config/production.config /project/
COPY --from=kernel /out/ /build/kernel/
COPY --from=programs /tmp/prog/y2-* /build/
COPY --from=observer /y2-observer /build/
COPY helpers/images.sh /usr/local/lib/
RUN --network=none \
    --mount=type=bind,from=rootfs,source=$WORK/Y2Linux/out/$NAME/buildroot/target,target=/build/buildroot/target \
    --mount=type=bind,from=kernel-source,source=/src,target=/src \
    --mount=type=bind,from=dl,source=wireless-regdb,target=/project/.cache/buildroot-dl/wireless-regdb \
    sh /usr/local/lib/images.sh $VARIANT

# The tests. Each leaves a stamp that output and package copy, so neither exists without them. The
# platform's and Reborn's run beside the build (check_jobs.sh); the first that fails ends all of it;
# what they compile is in a tmpfs and in no layer. TEST_RUN is part of each one's key: empty as a
# rule, so that unchanged inputs run nothing; build.py --fresh-tests gives it a new value.
FROM base AS test-base
RUN <<SH
set -eu
apt-get update
apt-get install -y --no-install-recommends libdbus-1-dev dbus libsqlite3-dev libasound2-dev \
    libdrm-dev libgbm-dev libegl-dev libgles-dev libblkid-dev libmount-dev uuid-dev zlib1g-dev \
    python3-pil dosfstools mtools e2fsprogs nodejs busybox openssl curl zbar-tools
rm -rf /var/lib/apt/lists/*
install -d -o builder -g builder /stamp
SH

# The kernel's configuration as the build left it, against the reviewed fragment.
FROM base AS kernel-check
COPY --parents --from=proj tools/build/check_config.py kernel/config/production.config /project/
COPY --from=kernel-out /.config /in/
ARG TEST_RUN=
RUN --network=none <<SH
set -eu
python3 /project/tools/build/check_config.py /in/.config /project/kernel/config/production.config
echo passed > /kernel-check
SH

# The code-quality limits of the platform's and Reborn's Rust code, and that every test module is
# run by something.
FROM base AS quality-test
COPY --parents --from=proj tests/test_*.py tools/production/tests.sh \
    tools/development/script-tests.py tools/development/platform-gate.sh $PROJECT/
COPY --parents --from=proj platform/crates tools/development/code-quality.py \
    tools/development/code-quality-baseline.json $PROJECT/
COPY --from=reborn app $REBORN/app/
# The whole folder for mogrix's allowance on top of the baseline: Reborn itself has no such file,
# and a pattern without a match stops the build.
COPY --from=reborn tools $REBORN/tools/
COPY --from=reborn crates $REBORN/crates/
ARG TEST_RUN=
RUN --network=none <<SH
set -eu
python3 $PROJECT/tools/development/code-quality.py
cd $PROJECT
python3 -m unittest tests.test_runner_inventory tests.test_platform_gate
echo passed > /quality-test
SH

# y2-platform: format, clippy, its tests, and the recorded cases run by its host build. The
# recorded cases read the size of the file system they run on: they need a small one.
# Y2_ALL_TESTS and Y2_ROOT_TESTS make a test that lacks something fail instead of passing without
# a word. Left out, by name, for what no step has:
#   the_real_stock_system_image: the stock firmware
#   test_daemon_and_clients_match_the_golden: a user namespace (unshare -r); its golden is
#     power/power-conversation
#   the real-time priority in the_started_program_is_991_without_capabilities; the rest of it runs
FROM test-base AS platform-test
# The crates' tests read files all over the repository, and two of Reborn's.
# Of tests only what the recorded cases are: a change of any other test does not run all this again.
COPY --chown=1000:1000 --parents --from=proj platform tests/platform_golden.py \
    tests/platform_front.py tests/platform_recorded.py \
    tests/platform_goldens tests/platform_cases tests/test_platform_differential.py \
    tests/test_platform_argparse.py tests/test_platform_devices.py \
    tests/test_platform_observation.py tests/test_platform_power_rpc.py \
    tests/test_platform_reports.py tests/test_platform_suspend.py \
    tools/development/platform-contract.py tools/development/platform-goldens.py \
    tools/update tools/connectivity tools/reports/worker/src/index.js initramfs \
    buildroot/board/y2 buildroot/package/y2-mtp \
    docs/knowledge/evidence/m5-firmware-inventory.json $PROJECT/
COPY --chown=1000:1000 --parents --from=reborn docs/ui/previews/v3/boot-layout.json \
    crates/reborn-platform/src/power.rs $REBORN/
COPY helpers/cargo_test.sh helpers/later.sh helpers/check_jobs.sh /usr/local/lib/
ARG JOBS= ALONE=
ARG TEST_RUN=
RUN --network=none --mount=type=bind,from=rust,source=/toolchain,target=/opt/rust \
    --mount=type=tmpfs,target=/tmp,size=1g \
    --mount=type=tmpfs,target=$PROJECT/platform/target <<SH
set -eu
umask 022
jobs=$(sh /usr/local/lib/check_jobs.sh platform-test)
export PATH=/opt/rust/bin:$PATH CARGO_HOME=$PROJECT/platform/target/home
# Tests wait more than they compute: sixteen at a time keep about one processor busy.
export BESIDE=4 RUST_TEST_THREADS=4
export Y2_ALL_TESTS=1
user() { HOME=/home/builder setpriv --reuid=1000 --regid=1000 --clear-groups "$@"; }
cd $PROJECT/platform
user cargo fmt --all --check
user nice -n 10 cargo clippy --offline --locked --all-targets -j$jobs -- -D warnings
user sh /usr/local/lib/cargo_test.sh 1200 --offline --locked -j$jobs --no-fail-fast -- \
    --skip the_real_stock_system_image
user nice -n 10 cargo build --offline --locked -j$jobs
cd $PROJECT
# The harness runs a case on each processor it may use.
export Y2_PLATFORM_RUST=$PROJECT/platform/target/debug/y2-platform PYTHONPATH=.:tests
# It fails when a golden on disk was not compared with a run.
user taskset -c 0-$((jobs - 1)) python3 tests/platform_recorded.py --without power/power-conversation \
    >/tmp/cases.log 2>&1 || { cat /tmp/cases.log; exit 1; }
grep -E '^(Ran|OK)' /tmp/cases.log
grep 'recorded cases compared' /tmp/cases.log
if grep -E '\.\.\. skipped' /tmp/cases.log | grep -v 'no user namespace'; then
    echo 'recorded cases that did not run, not left out by name'; exit 1
fi
# Again as root, which this step is: what gives root's rights up proves nothing without them.
cd $PROJECT/platform
Y2_ROOT_TESTS=1 sh /usr/local/lib/cargo_test.sh 1200 --offline --locked -j$jobs --no-fail-fast -p y2-platform \
    -p y2p-core -- --skip the_real_stock_system_image \
    --skip the_started_program_is_991_without_capabilities
sh /usr/local/lib/cargo_test.sh 600 --offline --locked -j$jobs -p y2-platform the_started_program_is_991_without_capabilities \
    >/tmp/started.log || { cat /tmp/started.log; exit 1; }
grep -q '^test result: ok. 1 passed' /tmp/started.log || { echo 'it did not run'; exit 1; }
echo passed > /stamp/platform-test
SH

# FFmpeg for this machine, which Reborn's tests link: the version and archive of the image's.
FROM test-base AS ffmpeg-host
COPY --parents --from=proj tools/production/ffmpeg9.py /in/
ARG JOBS= ALONE=
RUN --network=none --mount=type=bind,from=dl,source=ffmpeg,target=/dl \
    --mount=type=tmpfs,target=/build <<SH
set -eu
sha=$(sed -n 's/^ARCHIVE_SHA256 = "\([0-9a-f]\{64\}\)"$/\1/p' /in/tools/production/ffmpeg9.py)
[ -n "$sha" ] || { echo 'no FFmpeg hash in ffmpeg9.py'; exit 1; }
echo "$sha  $(ls /dl/ffmpeg-*.tar.xz)" | sha256sum -c -
tar -xf /dl/ffmpeg-*.tar.xz -C /build --strip-components=1
cd /build
./configure --prefix=/ffmpeg --enable-shared --disable-static --disable-programs --disable-doc \
    --disable-network --disable-x86asm --disable-debug >/build/configure.log ||
    { tail -n 40 /build/configure.log; exit 1; }
# Left out without a word when zlib's headers are missing; covers and skins need it.
grep -q 'CONFIG_PNG_DECODER 1' config_components.h || { echo 'FFmpeg without PNG'; exit 1; }
# Built with the short checks (early): all but one job for each of those three, or all.
jobs=$(nproc)
[ $jobs -le ${JOBS:-12} ] || jobs=${JOBS:-12}
[ -n "$ALONE" ] || [ $jobs -le 3 ] || jobs=$((jobs - 3))
nice make -j$jobs >/build/make.log 2>&1 || { tail -n 60 /build/make.log; exit 1; }
make install >/dev/null
rm -rf /ffmpeg/share
SH

# The short checks and the FFmpeg Reborn's check needs, built by themselves before the long steps
# share the jobs.
FROM scratch AS early
COPY --link --from=env-check /env-checked /
COPY --link --from=observer-test /observer-selftest /
COPY --link --from=kernel-check /kernel-check /
COPY --link --from=ffmpeg-host /ffmpeg /ffmpeg

# Reborn: format, clippy, its tests and the Wi-Fi Share page's. REBORN_ALL_TESTS makes a test that
# lacks something fail instead of passing without a word. Left out by name, with --skip below: three
# that want a mounted card, and mogrix's nine that need newuidmap and a range of users.
FROM test-base AS reborn-test
COPY --from=ffmpeg-host /ffmpeg /ffmpeg
COPY --chown=1000:1000 --from=reborn . $REBORN/
# The image's fallback fonts, checked against their packages' hashes.
COPY --parents --from=dl y2-font-noto-* /fonts/
COPY --parents --from=proj tools/development/test-fonts.py buildroot/package/y2-font-* $PROJECT/
COPY helpers/cargo_test.sh helpers/later.sh helpers/check_jobs.sh /usr/local/lib/
USER builder
ARG JOBS= ALONE=
ARG TEST_RUN=
RUN --network=none --mount=type=bind,from=rust,source=/toolchain,target=/opt/rust \
    --mount=type=tmpfs,target=/tmp --mount=type=tmpfs,target=$REBORN/target <<SH
set -eu
umask 022
jobs=$(sh /usr/local/lib/check_jobs.sh reborn-test)
export PATH=/opt/rust/bin:$PATH CARGO_HOME=$REBORN/target/home HOME=/tmp
export PKG_CONFIG_PATH=/ffmpeg/lib/pkgconfig LD_LIBRARY_PATH=/ffmpeg/lib
# On the layer's disk, as on a host: one test reads a folder in the order ext4 gives.
export CARGO_INCREMENTAL=0 TMPDIR=/var/tmp/reborn
mkdir $TMPDIR /tmp/fonts
for font in /fonts/y2-font-noto-*/*.[ot]tf; do
    ln -s "$font" "/tmp/fonts/$(basename "$font" | sed 's/%5B/[/;s/%5D/]/')"
done
python3 $PROJECT/tools/development/test-fonts.py /tmp/fonts > /tmp/fonts.env
while read -r font; do export "$font"; done < /tmp/fonts.env
export REBORN_ALL_TESTS=1
cd $REBORN
cargo fmt --all --check
nice -n 10 cargo clippy --offline --locked --workspace --all-targets -j$jobs -- -D warnings
tests() { sh /usr/local/lib/cargo_test.sh 1800 --offline --locked --workspace --no-fail-fast -j$jobs -- "$@"; }
# The sound's tests measure milliseconds: they run with nothing beside them.
RUST_TEST_THREADS=2 tests playback::
# All others. Tests wait more than they compute: sixteen at a time keep two processors busy.
# cargo starts programs in this step with signal 32 ignored, which glibc lets nobody undo. The one
# test that looks at that is run by the shell instead.
BESIDE=4 RUST_TEST_THREADS=4 tests --skip playback:: \
    --skip a_case_only_rename_is_not_a_taken_name --skip a_card_that_fills_up_is_told_at_once \
    --skip a_full_card_takes_the_copies_before_a_save_fails \
    --skip install_as_root_gives_state_to_user_990 \
    --skip state_folder_belongs_to_user_990_when_root --skip a_full_disk_does_not_stop_the_app \
    --skip app_runs_as_user_990_and_nothing_more --skip limits_apply_as_user_990 \
    --skip app_as_user_990_dies_with_the_thread_that_started_it \
    --skip a_file_can_be_given_to_user_990 \
    --skip install_as_root_gives_state_to_a_user_of_its_own \
    --skip state_folder_belongs_to_a_user_of_its_own_when_root \
    --skip no_signal_is_ignored_or_blocked
if [ -e crates/mogrix-apphost/tests/spawn.rs ]; then
    test=$(find target/debug/deps -name 'spawn-*' -type f -perm -u+x)
    said=$(cd crates/mogrix-apphost && "$REBORN/$test" --exact no_signal_is_ignored_or_blocked 2>&1) ||
        { echo "$said"; exit 1; }
    echo "$said"
    echo "$said" | grep -q '1 passed'
fi
node --test crates/reborn-platform/src/share/tests/page.test.mjs
rm -rf /var/tmp/reborn
echo passed > /stamp/reborn-test
SH

# The finished root: FFmpeg's components, no MediaTek radio file, libfreeaptx by variant, no key in the
# public one. Its stamp is the list of what is in the root.
FROM base AS root-test
COPY --parents --from=proj tools/production/verify-ffmpeg.py tools/production/ffmpeg9.py \
    tools/connectivity/provision.py tools/update/parts.py \
    docs/knowledge/evidence/m5-firmware-inventory.json /project/
COPY helpers/check_root.py helpers/key_files.py /usr/local/lib/
COPY helpers/templates /usr/local/lib/templates
# Not the whole Buildroot folder: BuildKit reads every file of a mount to know whether it changed.
COPY --from=rootfs $OUT/ffmpeg-built/ /built/
ARG VARIANT=private
ARG TEST_RUN=
RUN --network=none --mount=type=bind,from=rootfs,source=$OUT/buildroot/target,target=/built/target \
    --mount=type=bind,from=rootfs,source=$OUT/buildroot/images/rootfs.tar,target=/rootfs.tar <<SH
set -eu
python3 /project/tools/production/verify-ffmpeg.py --buildroot-output /built
python3 /usr/local/lib/check_root.py /rootfs.tar $VARIANT /project > /root-test
echo passed >> /root-test
SH

# For a release only: build.py --target legal --public. No other target reaches these two stages. Buildroot's
# licence folder of the root above, and its programs checked under qemu. What rootfs lacks of our packages'
# sources is added whole: a missing file would be missing in the source archives.
FROM rootfs AS legal-run
COPY --chown=1000:1000 --parents --from=proj tools/connectivity tools/graphics tools/update tools/usb platform sdk \
    tools/production/check_elf.py tools/production/check_installed_arm.py $PROJECT/
COPY --chown=1000:1000 --from=reborn . $REBORN/
COPY --chown=1000:1000 --parents --from=dl y2-* $BR2_DL_DIR/
# y2-mtp takes both when it is patched.
COPY --chown=1000:1000 --from=linux-source /src/include/uapi/linux/openat2.h \
    $PROJECT/.cache/sources/linux-6.18/include/uapi/linux/
COPY --chown=1000:1000 --from=kernel /headers/unistd-eabi.h \
    $OUT/kernel/arch/arm/include/generated/uapi/asm/
COPY helpers/legal.sh /usr/local/lib/
RUN --network=none <<SH
set -eu
# As for the root: its makefiles ask the git stand-in the same.
export Y2_GIT_COMMIT=$GIT_COMMIT Y2_GIT_TIME=$GIT_TIME Y2_GIT_DESCRIBE=$GIT_DESCRIBE
export Y2_REBORN_COMMIT=$REBORN_COMMIT Y2_PLATFORM_TREE=$PLATFORM_TREE Y2_BUILD_ID=$BUILD_ID
sh /usr/local/lib/legal.sh $VARIANT
python3 $PROJECT/tools/production/check_elf.py $OUT/buildroot/target
SH
# As root, for chroot: a step has no user namespace for bwrap.
USER root
RUN --network=none --mount=type=bind,from=env,source=usr/bin/qemu-arm,target=$PROJECT/.cache/environment/usr/bin/qemu-arm \
    nice python3 $PROJECT/tools/production/check_installed_arm.py --build $OUT --chroot

FROM scratch AS legal
ARG WORK NAME
COPY --link --from=root-test /root-test /checks/root
COPY --link --from=legal-run $WORK/Y2Linux/out/$NAME/buildroot/legal-info /legal-info
COPY --link --from=legal-run $WORK/Y2Linux/out/$NAME/installed-arm-tools.json \
    $WORK/Y2Linux/out/$NAME/arm-* $WORK/Y2Linux/out/$NAME/versions.json \
    $WORK/Y2Linux/out/$NAME/logs/legal-info.log /

# What packaging reads, and no more: build.py loads this into docker's image store. From the
# Buildroot tree the root, and its fakeroot and mkfs.ext4 with their libraries. Not the root's tar
# and ext4: output has them, and tools/image/package.py binds them into a container of this image,
# which has their sums from here (root_images.sh). The stock firmware is not given to BuildKit: it is
# bound there too.
FROM base AS package
# The same stamps as output's, outside everything package.sh takes into the package.
COPY --link --from=env-check /env-checked /checks/environment
COPY --link --from=observer-test /observer-selftest /checks/observer-selftest
COPY --link --from=kernel-check /kernel-check /checks/kernel-config
COPY --link --from=quality-test /quality-test /checks/quality
COPY --link --from=platform-test /stamp/platform-test /checks/platform
COPY --link --from=reborn-test /stamp/reborn-test /checks/reborn
COPY --link --from=root-test /root-test /checks/root
COPY --from=rootfs $OUT/buildroot/.config $OUT/buildroot/
COPY --from=rootfs $OUT/buildroot/target $OUT/buildroot/target
COPY --from=rootfs $OUT/buildroot/host/bin $OUT/buildroot/host/bin
COPY --from=rootfs $OUT/buildroot/host/sbin $OUT/buildroot/host/sbin
COPY --from=rootfs $OUT/buildroot/host/etc $OUT/buildroot/host/etc
COPY --from=rootfs $OUT/buildroot/host/lib/libfakeroot* $OUT/buildroot/host/lib/libext2fs.so* \
    $OUT/buildroot/host/lib/libcom_err.so* $OUT/buildroot/host/lib/libe2p.so* \
    $OUT/buildroot/host/lib/libblkid.so* $OUT/buildroot/host/lib/libuuid.so* \
    $OUT/buildroot/host/lib/
COPY --from=rootfs $OUT/versions.json $OUT/kernel-source-commit $OUT/root-images.sha256 $OUT/
COPY --from=br-source $BRSRC/COPYING $BRSRC/
COPY --from=dl wireless-regdb $PROJECT/.cache/buildroot-dl/wireless-regdb/
# The source notice asks git in both source folders; Reborn's is not needed otherwise.
RUN --network=none install -d $REBORN
COPY helpers/package-git /usr/local/bin/git
COPY helpers/package-ssh-keygen /usr/local/bin/ssh-keygen
COPY helpers/package.sh helpers/root_images.sh helpers/keyroot.py helpers/key_files.py \
    /usr/local/lib/
COPY helpers/templates /usr/local/lib/templates
COPY --chown=1000:1000 --parents --from=proj tools/production/package.py \
    tools/production/validate.py tools/production/layout.py tools/production/owner_data.py \
    tools/production/privacy.py tools/production/system_update.py tools/production/composition.py \
    tools/production/boot_update.py tools/production/application.py \
    tools/production/source_notice.py tools/validation \
    tools/connectivity tools/update/parts.py \
    tools/build/bootimage.py tools/build/check_config.py tools/build/dev_initramfs.py \
    tools/build/regulatory.py tools/build/inputs.lock.json docs/INSTALL.md docs/RECOVERY-AND-UPDATES.md docs/architecture \
    docs/knowledge/storage04-production-platform.md \
    docs/knowledge/evidence/m5-firmware-inventory.json tests/fixtures/production \
    buildroot/inputs.lock.json kernel/config/production.config $PROJECT/
COPY --chown=1000:1000 --from=linux-source /src/COPYING $PROJECT/.cache/sources/linux-6.18/
COPY --chown=1000:1000 --from=kernel /out/ $OUT/kernel/
COPY --chown=1000:1000 --from=images /out/ $OUT/

# The old output folder, file for file.
FROM scratch AS output
ARG WORK NAME
# The checks' stamps: without a copy BuildKit would skip their stages.
COPY --link --from=env-check /env-checked /checks/environment
COPY --link --from=observer-test /observer-selftest /checks/observer-selftest
COPY --link --from=kernel-check /kernel-check /checks/kernel-config
COPY --link --from=quality-test /quality-test /checks/quality
COPY --link --from=platform-test /stamp/platform-test /checks/platform
COPY --link --from=reborn-test /stamp/reborn-test /checks/reborn
COPY --link --from=root-test /root-test /checks/root
COPY --link --from=images /out/ /
COPY --link --from=kernel /out/ /kernel/
COPY --link --from=programs /tmp/prog/ /
COPY --link --from=observer /y2-observer /
COPY --link --from=rootfs $WORK/Y2Linux/out/$NAME/buildroot/images/rootfs.tar \
    $WORK/Y2Linux/out/$NAME/buildroot/images/rootfs.ext2 /buildroot/images/
COPY --link --from=rootfs $WORK/Y2Linux/out/$NAME/buildroot/.config /buildroot/.config
COPY --link --from=rootfs $WORK/Y2Linux/out/$NAME/config.third $WORK/Y2Linux/out/$NAME/config.full \
    $WORK/Y2Linux/out/$NAME/versions.json $WORK/Y2Linux/out/$NAME/kernel-source-commit /
COPY --link --from=rootfs $WORK/Y2Linux/out/$NAME/logs /logs
COPY --link --from=small $WORK/Y2Linux/out/$NAME/carry/logs /logs
COPY --link --from=tailscale $WORK/Y2Linux/out/$NAME/carry/logs /logs
COPY --link --from=fonts $WORK/Y2Linux/out/$NAME/carry/logs /logs
COPY --link --from=platform $WORK/Y2Linux/out/$NAME/carry/logs /logs
COPY --link --from=reborn-build $WORK/Y2Linux/out/$NAME/carry/logs /logs

# With --package: output, and the package's stage made in the same docker call, so that its copies
# run beside the checks and not after them. The one file it adds is a stamp output has already.
FROM output AS output-and-package
COPY --link --from=package /checks/root /checks/root
