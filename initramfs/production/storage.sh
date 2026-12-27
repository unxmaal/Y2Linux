# SPDX-License-Identifier: GPL-2.0-only
# Read-only resolver shared with the installed system. Output a device only when
# host, media type, capacity, geometry and filesystem identity all agree.
y2_find_partition() {
    wanted_label=$1 wanted_uuid=$2 wanted_start=$3 wanted_size=$4
    found=
    for entry in /sys/class/block/*; do
        [ -f "$entry/partition" ] || continue
        path=$(readlink -f "$entry") || continue
        case "$path" in */11230000.mmc/*/block/*/*) ;; *) continue;; esac
        parent=${path%/*}
        [ "$(cat "$parent/device/type" 2>/dev/null)" = MMC ] || continue
        [ "$(cat "$parent/removable" 2>/dev/null)" = 0 ] || continue
        case "$(cat "$parent/size" 2>/dev/null)" in 15203328|15269888) ;; *) continue;; esac
        [ "$(cat "$entry/start" 2>/dev/null)" = "$wanted_start" ] || continue
        [ "$(cat "$entry/size" 2>/dev/null)" = "$wanted_size" ] || continue
        dev=/dev/${entry##*/}
        [ "$(blkid -p -s TYPE -o value "$dev" 2>/dev/null)" = ext4 ] || continue
        [ "$(blkid -p -s LABEL -o value "$dev" 2>/dev/null)" = "$wanted_label" ] || continue
        [ "$(blkid -p -s UUID -o value "$dev" 2>/dev/null)" = "$wanted_uuid" ] || continue
        [ -z "$found" ] || return 1
        found=$dev
    done
    [ -n "$found" ] || return 1
    printf '%s\n' "$found"
}
# Why y2_find_partition, given the same, finds nothing: the furthest check a part got to.
y2_partition_problem() {
    wanted_label=$1 wanted_uuid=$2 wanted_start=$3 wanted_size=$4
    step=0 problem='no memory chip' hits=0
    for entry in /sys/class/block/*; do
        path=$(readlink -f "$entry") || continue
        case "$path" in
            */11230000.mmc/*/block/*/*) parent=${path%/*} ;;
            */11230000.mmc/*/block/*) parent=$path ;;
            *) continue ;;
        esac
        [ "$(cat "$parent/device/type" 2>/dev/null)" = MMC ] || continue
        [ "$(cat "$parent/removable" 2>/dev/null)" = 0 ] || continue
        now=1 says="chip of $(cat "$parent/size" 2>/dev/null)"
        case "$says" in 'chip of 15203328'|'chip of 15269888') now=2 says="no part at $wanted_start" ;; esac
        if [ "$now" = 2 ] && [ -f "$entry/partition" ] && [ "$(cat "$entry/start" 2>/dev/null)" = "$wanted_start" ]; then
            size=$(cat "$entry/size" 2>/dev/null)
            now=3 says="part of $size"
            if [ "$size" = "$wanted_size" ]; then
                dev=/dev/${entry##*/}
                read -r type <<END
$(blkid -p -s TYPE -o value "$dev" 2>/dev/null)
END
                label=$(blkid -p -s LABEL -o value "$dev" 2>/dev/null)
                now=4 says="holds ${type:-nothing known}"
                if [ "$type" = ext4 ]; then now=5 says="named $label"; fi
                if [ "$now" = 5 ] && [ "$label" = "$wanted_label" ]; then
                    now=6 says='other id'
                    if [ "$(blkid -p -s UUID -o value "$dev" 2>/dev/null)" = "$wanted_uuid" ]; then
                        now=7 says= hits=$((hits+1))
                    fi
                fi
            fi
        fi
        if [ "$now" -gt "$step" ]; then step=$now problem=$says; fi
    done
    if [ "$hits" -gt 1 ]; then problem='found twice'; fi
    [ -z "$problem" ] || printf '%.22s\n' "$problem"
}
