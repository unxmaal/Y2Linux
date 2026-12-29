#!/bin/sh
# later.sh FOLDER PROGRAM ARGUMENTS...: cargo's runner in cargo_test.sh. Writes down how cargo would
# have started this test program, its folder, variables and words, and starts nothing.
set -eu
folder=$1; shift
run=$folder/$(find "$folder" -name '*.run' | wc -l | xargs printf %03d)
pwd > "$run.dir"
echo "$1" > "$run.name"
# As they were given: a shell keeps no variable with a dash in its name.
{ cat /proc/$$/environ; printf '%s\0' "$@"; } > "$run.run"
