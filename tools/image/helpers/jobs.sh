#!/bin/sh
# jobs.sh small|tailscale|fonts|platform|reborn|root: how many jobs this step of the build may run. Twelve in all,
# fewer with fewer processors (nproc) or with build.py --jobs N (JOBS). The two long checks run
# beside these steps and have the other five (check_jobs.sh, a file of its own: a change of it builds
# nothing of ours again; the kernel, which runs alone, counts for itself for the same reason).
# The longest chain is y2-platform, a crate more than two jobs do not shorten, then the root, which
# compiles nothing. small, tailscale, platform and reborn run side by side and share, and fonts comes
# after tailscale; then the root's step has their part: it runs make -j2, and its number is each package's. The number changes no byte of what
# is built.
set -eu
all=$(nproc)
[ "$all" -le "${JOBS:-12}" ] || all=${JOBS:-12}
part=$((all - all * 5 / 12))
platform=1
[ "$part" -lt 6 ] || platform=2
case $1 in
    small|tailscale|fonts) n=1 ;;
    platform) n=$platform ;;
    reborn) n=$((part - platform - 2)) ;;
    root) n=$((part / 2)) ;;
    *) echo "jobs.sh: unknown stage $1" >&2; exit 2 ;;
esac
[ "$n" -ge 1 ] || n=1
echo "$n"
