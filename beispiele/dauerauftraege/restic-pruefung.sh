#!/bin/bash
# Routine: check the restic backup.
#
# Prints one line per finding and exits with 0 (all good) or 1 (error).
# The routine reports output and exit code back to AI Brain.
set -u

ENV_FILE="$HOME/.local/share/restic-backup/backup.env"
MAX_AGE_HOURS=26              # daily run plus slack
MAX_CHECK_DAYS=9              # weekly integrity run plus slack

failed=0
report() { printf '%s\n' "$1"; }
bad() { report "ERROR: $1"; failed=1; }

# Does the unit exist at all?
#
# Without this check `systemctl show` returns empty values for an unknown
# unit, and every evaluation built on them reads into them what it likes. For
# the integrity run that meant: if the service is missing, the fallback takes
# the timestamp of the TIMER, and the check reports health although nothing
# ran. Found with a mutation probe.
exists() {
    [ "$(systemctl show "$1" -p LoadState --value 2>/dev/null)" = "loaded" ]
}

for unit in restic-backup.service restic-backup.timer restic-check.service restic-check.timer; do
    exists "$unit" || bad "$unit does not exist on this machine"
done

# 1) Did the last run go through?
result=$(systemctl show restic-backup.service -p Result --value 2>/dev/null)
[ "$result" = "success" ] || bad "last backup run: $result"

# 2) Is the timer on at all? A disabled timer is silent.
timer=$(systemctl is-active restic-backup.timer 2>/dev/null)
[ "$timer" = "active" ] || bad "restic-backup.timer is $timer"

# 3) How old is the latest snapshot?
#
# Deliberately the maximum across ALL groups, not per group. `restic
# snapshots --latest 1` returns one entry per path combination, and the
# backup's path list has changed over the years: the repository held six
# historical groups, the oldest 204 days old. A check per group raised six
# false alarms, and after three false alarms nobody looks any more.
if [ ! -r "$ENV_FILE" ]; then
    bad "$ENV_FILE not readable — no credentials, no check"
else
    set -a; . "$ENV_FILE"; set +a

    raw=$(timeout 120 restic snapshots --latest 1 --json 2>&1)

    if [ $? -ne 0 ]; then
        bad "repository unreachable: $(printf '%s' "$raw" | tail -1)"
    else
        age=$(printf '%s' "$raw" | python3 -c '
import json,sys,datetime
try:
    d=json.load(sys.stdin)
except Exception:
    print("-1"); raise SystemExit
if not d:
    print("-1"); raise SystemExit
now=datetime.datetime.now(datetime.timezone.utc)
latest=max(datetime.datetime.fromisoformat(s["time"]) for s in d)
print(int((now-latest).total_seconds()//3600))
')

        if [ "$age" = "-1" ]; then
            bad "snapshot list cannot be parsed"
        elif [ "$age" -gt "$MAX_AGE_HOURS" ]; then
            bad "latest snapshot is ${age}h old (limit ${MAX_AGE_HOURS}h)"
        else
            report "latest snapshot: ${age}h old"
        fi
    fi
fi

# 4) How long ago was the integrity run?
#
# `ExecMainExitTimestamp`, not `ActiveEnterTimestamp`: with `Type=oneshot`
# the latter is EMPTY once the unit has ended. A check on it reports "never
# happened" although the run was four days ago, measured on
# restic-check.service after a successful run. The timer (`LastTriggerUSec`)
# is the fallback in case the unit was reloaded in between.
checked=$(systemctl show restic-check.service -p ExecMainExitTimestamp --value 2>/dev/null)

if [ -z "$checked" ] || [ "$checked" = "n/a" ]; then
    checked=$(systemctl show restic-check.timer -p LastTriggerUSec --value 2>/dev/null)
fi

if [ -z "$checked" ] || [ "$checked" = "n/a" ]; then
    bad "integrity check has never run"
else
    then_s=$(date -d "$checked" +%s 2>/dev/null || echo 0)
    if [ "$then_s" -eq 0 ]; then
        bad "time of the integrity check not readable: $checked"
    else
        days=$(( ( $(date +%s) - then_s ) / 86400 ))
        if [ "$days" -gt "$MAX_CHECK_DAYS" ]; then
            bad "integrity check was $days days ago (limit $MAX_CHECK_DAYS)"
        else
            report "integrity check: $days days ago"
        fi
    fi
fi

check_result=$(systemctl show restic-check.service -p Result --value 2>/dev/null)
[ "$check_result" = "success" ] || bad "last integrity check: $check_result"

exit $failed
