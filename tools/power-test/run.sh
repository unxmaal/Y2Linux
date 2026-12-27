#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# The power test image's only program: no player, no service. It sleeps with nothing on, notes how fast the
# battery's voltage falls, restarts, and repeats. On a start that drains fast it changes one part at a time and
# measures again. Last it switches off and tells at the next start whether the player had stayed off.
# Everything goes to /data/logs/power-test. It never writes to the charger, a card or the music.
# P (a folder before every path) and ENTER (a stand-in for the sleep) are for the tests.
set -u
P=${P:-}
D=$P/data/logs/power-test
BAT=$P/sys/class/power_supply/BAT0
SPM=$P/sys/devices/platform/10006000.power-controller/state
PERIOD=$P/sys/module/spm/parameters/maintenance_seconds
STARTS=8            # starts to measure before the last part
SETTLE=1200         # asleep before the first reading, so that the voltage has come to rest
WINDOW=3600         # asleep between two readings
FAST_UV_H=7000      # 12 mV/h is about 30 mA (a night in a report), a good start is under 3
BEGIN_UV=3950000    # enough charge to begin
STOP_UV=3600000     # below this the test ends
READS=15
PAUSE=1
[ ! -f "$D/plan" ] || . "$D/plan"

now() { read -r up _ <"$P/proc/uptime"; echo "${up%%.*}"; }
line() { tr '\n' ' ' 2>/dev/null <"$1" | tr -d '"\\' | cut -c1-1500; }
# One JSON row, on the disk before the next step.
note() {
    event=$1; shift
    row="{\"start\":$start,\"up\":$(now),\"event\":\"$event\""
    while [ $# -gt 1 ]; do row="$row,\"$1\":\"$2\""; shift 2; done
    echo "$row}" >>"$D/log.jsonl"; sync
}
# start: how often this image has started. want: how the last run meant to end. strays: starts nobody asked for.
save() {
    printf 'start=%s\nwant=%s\nstrays=%s\noff_uv=%s\n' "$start" "$want" "$strays" "$off_uv" >"$D/state.new" &&
        sync && mv "$D/state.new" "$D/state" && sync
}
screen=
tell() {
    mkdir -p "$P/run/y2"
    printf '%s\n' "$@" >"$P/run/y2/recovery-screen.tmp" && mv "$P/run/y2/recovery-screen.tmp" "$P/run/y2/recovery-screen"
    [ -n "$screen" ] || { "$P/usr/libexec/y2-recovery-ui" >/dev/null 2>&1 & screen=$!; }
    echo 0 >"$P/sys/class/backlight/y2-backlight/bl_power" 2>/dev/null
}
dark() {
    [ -z "$screen" ] || { kill "$screen" 2>/dev/null; wait "$screen" 2>/dev/null; screen=; }
    echo 4 >"$P/sys/class/backlight/y2-backlight/bl_power" 2>/dev/null
}
cable() { [ "$(cat "$P/sys/class/power_supply/y2-usb-presence/online" 2>/dev/null)" != 0 ]; }
# The middle one of READS voltages; 0 when none could be read.
volts() {
    n=0
    while [ "$n" -lt "$READS" ]; do cat "$BAT/voltage_now" 2>/dev/null; sleep "$PAUSE"; n=$((n + 1)); done |
        sort -n | awk '{ v[NR] = $1 } END { print NR ? v[int((NR + 1) / 2)] : 0 }'
}
# What the chips say, compared later between a good and a bad start.
look() {
    [ "$(df -k "$D" | awk 'END { print $4 }')" -gt 51200 ] || { note no_room at "$1"; return; }
    for f in sys/kernel/debug/regmap/1000d000.pwrap/registers sys/kernel/debug/regulator/regulator_summary \
        sys/kernel/debug/clk/clk_summary sys/kernel/debug/gpio sys/kernel/debug/pm_genpd/pm_genpd_summary \
        sys/kernel/debug/pinctrl/*/pinmux-pins sys/kernel/debug/pinctrl/*/pinconf-pins \
        sys/devices/platform/10006000.power-controller/state sys/devices/platform/10006000.power-controller/golden \
        sys/devices/platform/18070000.connectivity/status sys/class/power_supply/BAT0/charging_state \
        sys/firmware/y2_boot/metadata sys/firmware/y2_boot/lcm sys/firmware/y2_pm/* sys/firmware/y2_pmic/* \
        sys/kernel/wakeup_reasons/* proc/interrupts; do
        for file in "$P"/$f; do
            [ -r "$file" ] && [ -f "$file" ] || continue
            echo "== ${file#"$P/"}"; cat "$file" 2>/dev/null
        done
    done | gzip >"$D/state-$start-$1.gz"
    sync
}
# As the platform's sleep: a stall on the way in or out ends in a reset after 30 s.
enter() {
    guard=$P/sys/firmware/y2_pm/backstop_s
    [ ! -e "$guard" ] || echo 30 >"$guard"
    if [ -n "${ENTER:-}" ]; then "$ENTER" "$1"; else echo mem 2>/dev/null >"$P/sys/power/state"; fi
    entered=$?
    [ ! -e "$guard" ] || echo 0 >"$guard"
    return $entered
}
# Asleep for $1 seconds in all. 1: it cannot sleep. 2: the cable came.
rest() {
    dark; end=$(($(now) + $1)); failed=0
    while :; do
        left=$((end - $(now)))
        [ "$left" -ge 300 ] || return 0
        cable && return 2
        [ "$left" -le 14400 ] || left=14400
        echo "$left" >"$PERIOD" 2>/dev/null
        before=$(now); sync
        if enter "$left"; then
            slept=$(($(now) - before)); failed=0
            note slept asked "$left" for "$slept" spm "$(line "$SPM")"
            if [ "$slept" -lt $((left - 60)) ] && ! cable; then
                woken=1
                tell 'Power test' "Start $start of $STARTS" 'Leave it lying.' 'It goes on by itself.'
                sleep $((PAUSE * 20)); dark
            fi
        else
            failed=$((failed + 1))
            note sleep_failed try "$failed" spm "$(line "$SPM")"
            [ "$failed" -lt 3 ] || return 1
            sleep $((PAUSE * 30))
        fi
    done
}
# Measure with the state named $1: rate is then the fall in microvolts an hour, or empty.
measure() {
    rate=; woken=
    rest "$SETTLE" || { result=$?; note not_measured with "$1" why "$result"; return "$result"; }
    v0=$(volts); t0=$(now)
    rest "$WINDOW" || { result=$?; note not_measured with "$1" why "$result"; return "$result"; }
    v1=$(volts); t1=$(now)
    if [ "$v0" -le 0 ] || [ "$v1" -le 0 ]; then note not_measured with "$1" why no_voltage; return 1; fi
    rate=$(((v0 - v1) * 3600 / (t1 - t0)))
    note measured with "$1" from_uv "$v0" to_uv "$v1" seconds "$((t1 - t0))" uv_per_hour "$rate" woken "${woken:-0}"
}
part() {
    echo "== start $start $1" >>"$D/parts.log"
    case $1 in
    radio) "$P/etc/init.d/S02y2-data" start
        "$P/etc/init.d/S41y2-connectivity" start; sleep $((PAUSE * 5))
        for radio in wifi bluetooth; do
            timeout 60 "$P/usr/sbin/y2-radio" "$radio" on-runtime; sleep $((PAUSE * 20))
            timeout 60 "$P/usr/sbin/y2-radio" "$radio" off-runtime
        done
        "$P/etc/init.d/S41y2-connectivity" stop-daemon ;;
    sound) timeout 20 "$P/usr/bin/aplay" -q -d 2 -f S16_LE -r 44100 -c 2 /dev/zero ;;
    card) for driver in "$P"/sys/bus/platform/drivers/*/11240000.mmc; do
            [ ! -e "$driver" ] || echo 11240000.mmc >"${driver%/*}/unbind"
        done ;;
    esac >>"$D/parts.log" 2>&1
    note changed part "$1" result $?
}
# $1: poweroff or reboot, in the last steps of the power daemon: a stall ends in the watchdog's reset.
leave() {
    dark; sync
    [ "$1" != poweroff ] || echo 1 2>/dev/null >"$P/sys/class/power_supply/BAT0/watchdog_powers_off"
    [ ! -c "$P/dev/watchdog" ] || exec 3>"$P/dev/watchdog"
    exec "$P/bin/busybox" "$1"
}
finish() { want=$1; off_uv=$(volts); save; note "$1" uv "$off_uv"; leave "$1"; }

mkdir -p "$D" && chmod 700 "$D" || exit 1
start=0 want= strays=0 off_uv=0
[ ! -f "$D/state" ] || . "$D/state"
if [ "$want" = done ] && cable; then   # a new test; the old results stay beside it
    n=1; while [ -e "$D-$n" ]; do n=$((n + 1)); done
    mv "$D" "$D-$n" && mkdir -m 700 "$D"
    [ ! -f "$D-$n/plan" ] || cp "$D-$n/plan" "$D/plan"
    start=0 want= strays=0 off_uv=0
fi
mountpoint -q "$P/sys/kernel/debug" || mount -t debugfs debugfs "$P/sys/kernel/debug" 2>/dev/null
killall reborn-splash 2>/dev/null
boot=$(line "$P/sys/firmware/y2_boot/metadata"); uv=$(volts)
if [ "$want" = poweroff ]; then
    note after_off uv "$uv" off_uv "$off_uv" boot "$boot" key "$(line "$P/sys/firmware/y2_pmic/power_status")"
    case $boot in *boot_reason=3*) if ! cable; then
        # Nobody pressed Power: off again, but never for ever.
        strays=$((strays + 1))
        [ "$strays" -ge 3 ] || finish poweroff
    fi ;; esac
    look after-off
    word='It stayed off.'; [ "$strays" = 0 ] || word="It came on $strays times!"
    want=done; save
fi
if [ "$want" = done ]; then
    tell 'Power test: finished' "${word:-The results are saved.}" 'Connect to a computer and' 'install the usual image.'
    [ -z "${ONCE:-}" ] || exit 0
    while :; do
        sleep 60; n=$((${n:-0} + 1)); [ "$n" != 10 ] || dark
        [ "$n" -lt 30 ] || cable || { note end; leave poweroff; }
    done
fi
start=$((start + 1)); want=; save
note start uv "$uv" boot "$boot" spm "$(line "$SPM")"
look start
waited=0
while cable || [ "$(cat "$BAT/voltage_now")" -lt "$BEGIN_UV" ]; do
    [ "$start" = 1 ] || cable || break
    if cable; then tell 'Power test' "Battery $(($(cat "$BAT/voltage_now") / 1000)) mV" 'Charge it to full,' 'then pull the cable.'
    else tell 'Power test' 'The battery is too low.' 'Charge it to full first.'; fi
    [ -z "${ONCE:-}" ] || exit 0
    if cable; then waited=0; else waited=$((waited + 1)); fi
    if [ "$waited" -ge 60 ]; then   # ten minutes awake without a cable: do not run it flat
        note too_low uv "$(volts)"; start=$((start - 1)); save
        leave poweroff
    fi
    sleep $((PAUSE * 10))
done
tell 'Power test' "Start $start of $STARTS" 'Leave it lying, no cable.' 'It takes a night or more.'; sleep $((PAUSE * 20))
measure bare
if [ $? = 2 ]; then start=$((start - 1)); fi   # the cable came: this start is made again
look slept
if [ -n "$rate" ] && [ "$rate" -ge "$FAST_UV_H" ]; then
    for name in radio sound card; do
        [ "$(cat "$BAT/voltage_now")" -ge "$STOP_UV" ] || break
        part "$name"; measure "$name"; look "$name"
    done
fi
if [ "$start" -ge "$STARTS" ] || [ "$(cat "$BAT/voltage_now")" -lt "$STOP_UV" ]; then finish poweroff; fi
finish reboot
