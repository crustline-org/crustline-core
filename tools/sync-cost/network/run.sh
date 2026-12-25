#!/bin/bash
# Runs one side of the measurement between two machines as a systemd unit with
# limits. It goes on without a terminal and ends by itself. See the README.
#
#   run.sh there <address of the first machine>    on the second machine, first
#   run.sh here <address of the second machine>    on the first machine
#   run.sh stop                                    ends it at once
#   run.sh clean                                   removes the unit and the files
#
# The programs crustline-hub and crustline-sync-cost are beside this script.
set -euo pipefail

port=7443
unit=crustline-load
network=73796e632d6b3600 # of crustline-sync-cost
here=$(cd "$(dirname "$0")" && pwd)
work=$here/work

start() { # side, address of the other machine
    # A former name of the limit is needed before systemd 231.
    local memory=MemoryMax
    if (($(systemctl --version | awk 'NR == 1 { print $2 }') < 231)); then
        memory=MemoryLimit
    fi
    if ss -ltn "sport = :$port" | grep -q LISTEN; then
        echo "port $port is in use" >&2
        exit 1
    fi
    mkdir "$work"
    systemd-run --unit="$unit" -p CPUQuota=50% -p "$memory=512M" \
        /usr/bin/timeout --signal=KILL 45m "$here/run.sh" "unit-$1" "$2"
    echo "running; the log is $work/log"
}

hub() { # address of the other machine, how long
    timeout --signal=KILL "$2" "$here/crustline-hub" --listen "0.0.0.0:$port" \
        --peer "https://$1:$port" --neighbours 0 || true
}

case "${1:-}" in
    here | there)
        start "$1" "${2:?the address of the other machine is missing}"
        ;;
    unit-here)
        exec >"$work/log" 2>&1
        export TMPDIR=$work
        nice -n 19 "$here/crustline-sync-cost" "$here/crustline-hub" \
            network "0.0.0.0:$port" "$2:$port"
        ;;
    unit-there)
        exec >"$work/log" 2>&1
        cd "$work"
        renice -n 19 $$
        "$here/crustline-hub" init --network "$network" >/dev/null
        date -u
        hub "$2" 14m # as if the machine had failed
        date -u
        sleep 5m
        date -u
        hub "$2" 25m
        ;;
    stop)
        systemctl stop "$unit"
        ;;
    clean)
        systemctl stop "$unit" 2>/dev/null || true
        systemctl reset-failed "$unit" 2>/dev/null || true
        rm -rf "$work"
        ;;
    *)
        grep '^#   ' "$0" >&2
        exit 2
        ;;
esac
