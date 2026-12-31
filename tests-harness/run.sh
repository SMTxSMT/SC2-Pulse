#!/bin/bash
# run.sh <scratch folder with larp-image-*.dll and SDL3.dll> [modes]
S="$1"; shift; cp target/release/SC2Haptics.dll "$S/"
for m in ${@:-virtual xbox dry}; do
 ( [ $m = dry ] && export SC2H_DRY_RUN=1; SC2H_BACKGROUND=1 SC2H_LOG="$S/$m.log" timeout 60 target/release/examples/harness.exe "$S/SC2Haptics.dll" "$S"/larp-image-*.dll "$S/SDL3.dll" $m >"$S/$m.out" 2>&1; echo "exit $?" >>"$S/$m.out" ) &
done; wait
for m in ${@:-virtual xbox dry}; do echo "== $m"; cat "$S/$m.out" "$S/$m.log"; done
