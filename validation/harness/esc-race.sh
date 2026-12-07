#!/bin/bash
# Fires the Esc race in a live lmc-sdlc run, without a human's reaction time.
#
#   esc-race.sh <run> <label> [min-starts]
#
# Arm it in the background BEFORE the message that makes lmc start the next worker(s).
# It waits until the ledger has, after the row count at arming time, at least <min-starts>
# (default 1) new `task-start` rows followed by a `stop` row with why `wait`: that row proves the
# coordinator launched the worker(s) and ended its turn. Then, at once: a question that takes the
# coordinator a while to answer, Esc about 3 s later, `/lmc-sdlc:run` right after.
# Everything is logged with UTC times to <run>/esc-race-<label>.log; the screen after Esc goes to
# <run>/esc-<label>-after.txt and the screen about 20 s after the run command to esc-<label>-run.txt.
# HARNESS and RUNS can be set in the environment (for a dry run with a stub).
set -u
RUN=$1; LABEL=$2; MIN=${3:-1}
T=/Users/linus/.claude/jobs/f69fde03/tmp
H=${HARNESS:-$T/harness/h}; R=${RUNS:-$T/runs}/$RUN; L=$R/proj/.checkpoint/log.jsonl
LOG=$R/esc-race-$LABEL.log
say() { echo "$(date -u +%H:%M:%S) $*" >> "$LOG"; }
n0=$(wc -l < "$L" | tr -d ' ')
say "armed at $n0 rows, waiting for $MIN task-start row(s) and the stop/wait row after them"
fired=0
for i in $(seq 1 7200); do
  new=$(tail -n +$((n0 + 1)) "$L")
  starts=$(printf '%s\n' "$new" | grep -c '"gate":"task-start"')
  if [ "$starts" -ge "$MIN" ]; then
    lastline=$(printf '%s\n' "$new" | grep -n '"gate":"task-start"' | tail -1 | cut -d: -f1)
    if printf '%s\n' "$new" | tail -n +"$lastline" | grep '"gate":"stop"' | grep -q '"why":"wait"'; then
      fired=1; break
    fi
  fi
  sleep 0.5
done
if [ "$fired" != 1 ]; then say "never fired within 60 minutes"; exit 1; fi
tasks=$(printf '%s\n' "$new" | grep '"gate":"task-start"' | sed 's/.*"task":"\([^"]*\)".*/\1/' | sort -u | tr '\n' ' ')
say "trigger: task-start of [ $tasks] then stop/wait; rows now $(wc -l < "$L" | tr -d ' ')"
"$H" tui "$RUN" keys 'Before you go on: explain in detail, task by task, how each module of this plan is tested and why.' Enter > /dev/null
say "question sent"
sleep 3
"$H" tui "$RUN" keys Escape > /dev/null
say "Esc sent"
sleep 1
"$H" tui "$RUN" screen > "$R/esc-$LABEL-after.txt" 2>&1
"$H" tui "$RUN" keys '/lmc-sdlc:run' Enter > /dev/null
say "/lmc-sdlc:run sent"
n1=$(wc -l < "$L" | tr -d ' ')
for i in $(seq 1 60); do
  n2=$(wc -l < "$L" | tr -d ' ')
  if [ "$n2" -gt "$n1" ]; then
    tail -n +$((n1 + 1)) "$L" | while IFS= read -r row; do
      say "row: $(printf '%s' "$row" | cut -c1-260)"
    done
    n1=$n2
  fi
  [ "$i" = 10 ] && "$H" tui "$RUN" screen > "$R/esc-$LABEL-run.txt" 2>&1
  sleep 2
done
say "watch ended (120 s after the run command)"
