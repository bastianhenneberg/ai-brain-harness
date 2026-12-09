# Examples of routines

A *routine* is a recurring job that lives in AI Brain as **data** and runs on
a machine. The harness fetches what is due with
`ai-brain-harness routines --run` and reports back.

The examples here are the templates a harness uses to create its own — and
they show what goes wrong in a check when you do not know it.

## `restic-pruefung.sh`

Checks this machine's restic backup: did the last run go through, is the
timer on, how old is the latest snapshot, when was the integrity check.

Create it as a routine (`art: befehl`, no model involved). The field names and
the value `befehl` are what AI Brain reads, so they stay as they are:

```
create-device-job-tool
  name:                Check restic backup
  art:                 befehl
  inhalt:              ~/.local/share/restic-backup/restic-pruefung.sh
  takt_minuten:        1440
  stillfrist_minuten:  2160
  grund:               Everyone relies on the backup; nobody has checked it so far
```

### Three things measured while building it

**The latest snapshot across all groups, not per group.**
`restic snapshots --latest 1` returns one entry per path combination, and
the path list of a backup changes over the years. When it was built, this
repository held seven groups — the oldest 204 days old, because its paths
(`.clawdbot`, `.openclaw`) have not been backed up for a long time. A check per
group would have raised **six false alarms**. After three false alarms nobody
looks any more, and then the check would be worse than none.

**`ExecMainExitTimestamp`, not `ActiveEnterTimestamp`.**
With `Type=oneshot`, `ActiveEnterTimestamp` is **empty** after the unit ends. An
age check on it reports "never happened" — measured on
`restic-check.service`, which had run successfully four days earlier.

**Check that the unit exists first, then the timestamp.**
`systemctl show` returns empty values for an unknown unit without
failing. For the integrity check that meant: if the service is missing, the
fallback fetches the *timer's* timestamp — and the check reports health although
nothing ran. Found with a mutation probe, not by reading.

### Mutation probes

A check that *cannot* fail checks nothing. Five probes, all of them
trigger: snapshot limit set to 1 h, integrity limit set to 1 day,
credentials missing, timer does not exist, service does not exist.
