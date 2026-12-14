---
description: Open a live page of the plan and of what is at work now, in this worktree or in every worktree of the repository. Reads only; changes nothing.
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/lmc *), Bash(open *)
---
1. Run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" view` with Bash `timeout` = 600000: the first time, it builds the page's server, which takes about a minute. It prints one JSON verdict.
2. When `running` is `false`, run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" view serve` with `run_in_background` = `true`. It is the server and does not end: never wait for its end. Once its output shows the line that begins with `http://127.0.0.1:`, run the command of step 1 once more.
3. When `running` is `true`, run the command in `open`. Your last line is `message`, verbatim. End your turn.

If a hook then says that the build loop is not complete, the page changes nothing about that: do not run `lmc next` for it unless this session was already building, and end your turn.

When `ok` is `false`, show `reason` and stop. When `running` is still `false` after step 2, show what the server printed and stop.
