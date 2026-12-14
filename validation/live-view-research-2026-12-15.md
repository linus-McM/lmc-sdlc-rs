# Research: a live view of an lmc build (`/lmc-sdlc:view`)

Researched 2026-12-15 against plugin 0.9.0 (`f4cd3be`). The trial at the end was run the same day and corrects one finding: `live!` needs no asset step.

**Goal.** `/lmc-sdlc:view` opens a local HTML page with the whole plan and where work happens now, updated live, with the age of each step. From a linked worktree it shows that worktree's work. From the base worktree it shows every worktree and its agents. The preferred framework is Topcoat.

**How each statement was checked.** "Verified" passed a three-vote check against primary sources in the deep-research run. "Docs" was read directly in the official documentation, once. "Source" was read in this repository. "Judgement" is a recommendation. "Lead" is a search result that nobody opened.

## Answer

Topcoat can do the live page, but it does not belong in the `lmc` binary. Put the viewer in a separate crate that is built the first time someone runs `/lmc-sdlc:view`. Begin with a short Topcoat spike, and fall back to minimal axum with server-sent events (SSE) if the spike fails. (Judgement)

## Topcoat 0.12.1

| Point | Finding | Basis |
|---|---|---|
| Live updates | A `live!` region that calls `connected(cx)` keeps updating over a WebSocket. Each `emit!` replaces the region, and the DOM is morphed | Verified |
| Reconnect | Automatic, with a fresh render. The region must read the current state again on every run | Verified |
| Reconnect delay | 1 to 30 seconds, read on `main`, not in the published crate | Verified |
| SSE and Datastar | Optional features, off by default. SSE needs our own script or Datastar to change the page | Verified |
| Rust version | Needs 1.99. `lmc` declares 1.80 | Verified |
| Stability | The README says "Early-stage and experimental. Expect breaking changes." 25 versions; 0.1.0 was published on 2026-07-16 and 0.12.1 on 2026-11-10 | Verified |
| Dependencies | The default `serve` feature brings in tokio, hyper and tokio-tungstenite | Verified |
| Assets | `asset!` needs a step after `cargo build` that writes an `assets` folder. Embedding is requested in issue #638, which is open | Verified |
| Runtime script | The `live!` script appears to be an `asset!` itself, so `live!` would need that step too | One reading of the source |
| Licence | MIT | Verified |

## Alternatives

- **axum with SSE.** Allows one file, with the HTML and script embedded. In one third-party project, bare axum took the lockfile from 17 to 44 packages and the binary from 638 KB to 961 KB. That is a single data point.
- **tiny_http.** Avoid. The last release was in October 2022, two CVEs have no fix (CVE-2026-66752 and CVE-2026-66753), and its chunked encoder holds back small events. (Verified)
- **maud, askama, htmx and a static file.** Not assessed.

## What the view has to read

All from source:

- **State is per lmc root, not per worktree.** When `lmc init` makes a worktree for a feature, the code is in that worktree but `.checkpoint/` stays in the checkout where the session began (`Ctx::at`, `ctx.rs`). A view run in such a worktree must find the root whose state names it.
- **One root can hold several features.** The first is in `state.json` and the others are in `streams/<slug>.json`. `Ctx::features()` already reads both.
- **A feature can use more worktrees:** one for each experiment variant (`exp.trees`) and one for each second repository (`repos`).
- **The base view** therefore joins `git worktree list --porcelain` with the features of every root it finds, matched on `worktree.dir`.
- **The view must never write in `.checkpoint/`.** The state and the ledger are sealed, and a foreign write breaks the seal.
- **State is replaced by rename** (`Ctx::save`), so a reader sees a whole file. The ledger is appended to, so a reader must tolerate an incomplete last line.

## Watching for changes

Poll modification times about once a second for the few files above, and run `git worktree list` less often. (Judgement) The `notify` documentation lists gaps on network filesystems and WSL2 and recommends its own polling watcher there, so for a handful of files it adds a dependency for little gain. (Docs)

Elapsed time ticks in the browser from timestamps that the server sends. The server pushes only when the state changes. (Judgement)

## Is an agent alive?

Finding 6 of `surfseer-run-2026-12-13.md` applies here: `lmc` says "an agent at work" when the agent is dead. The view must not repeat that.

- `SubagentStart` and `SubagentStop` both carry `agent_id`, `agent_type`, `session_id` and `cwd`. (Docs)
- `PreToolUse` and `PostToolUse` also fire inside subagents and carry `agent_id`. (Docs)
- The plugin has no `SubagentStart` or `SessionEnd` hook today. Its `PostToolUse` matchers cover edits, Bash, MCP tools and questions, but not Read, Grep or Glob. (Source)
- `SessionEnd` hooks have a default budget of 1.5 seconds, and a plugin's own `timeout` does not raise it. (Docs) A killed process may never run the hook, so its absence proves nothing. (Judgement)

Proposal (judgement): add a `SubagentStart` hook, and show the time since the agent's last sign of life, taken from its hook events or the modification time of its transcript. Show "working", "quiet for N minutes" or "ended". Never claim "dead" from silence alone, because a long build is silent too. Show "ended with the session" when a restart is recorded.

## Server lifetime

- Background tasks are stopped when Claude Code exits, including processes that detached from the task's shell. (Docs)
- A server started through Bash therefore lives as long as its session. That is acceptable: the page says that the connection is lost, and the next `/lmc-sdlc:view` starts it again.
- Use one server per repository. Record its port and process id outside `.checkpoint/`, reuse it when it answers, and let the system choose a free port. (Judgement)

## Security

Bind to 127.0.0.1 only. Refuse a request whose `Host` is not the loopback name and port, which stops DNS rebinding, and check `Origin` on the WebSocket or event stream. Put a random token in the URL, because the page shows plan text and file paths to any local process. This follows general guidance found in one search, not a checked standard.

## Prior art

Leads only. None was opened or tested: `disler/claude-code-hooks-multi-agent-observability` (hook events to a web page), `epatel/claude-agents-dashboard` (a board with one worktree per task), `simple10/agents-observe`, `NikiforovAll/claude-code-kanban`, `claudedash` (a worktrees view), `octomux`, and `ccboard` (published on crates.io).

## Result of the trial

The same small page was built three ways and opened in headless Chrome: a state file with tasks, updated by rename, and ages that tick in the browser. Each was a clean release build with `lmc`'s own profile on an Apple M4 (10 cores), with the crates already downloaded. `lmc` 0.10.0 is there for scale.

| | Topcoat `live!` | Topcoat `sse` | axum with SSE | `lmc` |
|---|---|---|---|---|
| Clean build | 22 s | 20 s | 11 s | 51 s |
| Packages | 111 | 95 | 39 | 30 |
| Binary | 1.96 MB | 1.61 MB | 0.87 MB | 4.77 MB |
| Files to ship | 1 | 1 | 1 | 1 |
| Change on the page after | 0.3 to 0.5 s | 0.3 s | 0.3 s | |
| Back after a restart on the same port | 1.5 s | 1.5 s | not measured | |
| Own browser script | the clock only | fetch and swap the page | fetch and swap the page | |

- **`live!` ships as one file.** `AssetConfig::hosted_at` takes a `Manifest` made in code, so Topcoat's browser script (47 KB) comes out of the binary through a route of our own. The script is copied from `topcoat-runtime` and must change with the pinned version. No Topcoat CLI is needed.
- **Choice: Topcoat with `live!`.** The page is written once, in Rust, and no code of ours swaps the DOM. It costs 11 seconds and 72 packages more than axum, once, for people who use the view. axum stays the fallback.
- **Security.** Topcoat refuses a WebSocket from another `Origin` (403). It answers a request with a foreign `Host` (200), so the view needs a check of its own against DNS rebinding.
- The state was polled every 500 ms, which is most of the delay.
- Rust 1.99 is required. It was not tried on Linux, on Windows, or with an older toolchain.

The `live!` variant is the crate `lmc-sdlc/view`.

## The trial as it was planned

Build the same one-page view two ways and measure clean compile time, package count, binary size and the number of files to ship:

1. Topcoat with `live!` and the asset step.
2. Topcoat with `sse`, an inline script and no `asset!`.

Choose axum with SSE if neither ships cleanly or if Rust 1.99 is too new for the plugin's users.

## Decisions

Taken by the human on 2026-12-15:

1. **Rust 1.99** is the minimum for `lmc` too, so that both programs stay on one version. They are one cargo workspace (`lmc-sdlc/Cargo.toml`), which holds the version, the Rust version, the release profile and the lockfile.
2. **The view shows every feature**, active and finished, the newest first.
3. The Surf Seer findings on liveness and stale shims (1 and 6) were fixed before the view, in `fdf73ec`.

## What was built, and what it corrects

- The trial read `since` from each task of the state file. The real state has no such field: `start` is the number of a ledger row, and the time is in that row. So the page does not read the files. It shows what `lmc view --json` prints, and only `lmc` knows the format. On the Surf Seer repository (9 worktrees, a ledger of 611 rows) one read takes about 20 ms.
- `Host` is checked, and the address holds a secret. Measured: a foreign `Host` gets 403, a WebSocket from a foreign `Origin` 403, and a path without the secret 404.
- Topcoat's morph closes a `<details>` that the human opened, because the server's HTML has no `open`. `clock.js` opens it again.
- Chrome keeps the WebSocket of a page in its back/forward cache, so the server goes on reading for a while after the human navigates away. It stops when the tab is closed.
- A change is on the page 0.4 to 1.0 s after it is written: the state is read once a second.
- Not tried: Linux, Windows, and a live Claude Code session with the new `SubagentStart` hook.

## Sources

- https://github.com/tokio-rs/topcoat (`docs/view/live.md`, `docs/router/content/sse.md`, `docs/asset.md`)
- https://crates.io/crates/topcoat/0.12.1
- https://github.com/daniel-freiermuth/eisenpaper/pull/7
- https://tiny-http.github.io/tiny-http/src/tiny_http/src/response.rs.html
- https://code.claude.com/docs/en/hooks.md
- https://code.claude.com/docs/en/interactive-mode.md
- https://docs.rs/notify/latest/notify/
- https://github.com/nccgroup/singularity/wiki/Preventing-DNS-Rebinding-Attacks (from search results, not opened)
