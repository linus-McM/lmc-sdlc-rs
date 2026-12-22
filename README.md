# lmc-sdlc-rs

A Claude Code plugin marketplace with one plugin, `lmc-sdlc`. You give the plugin a specification. It plans the work, asks you its open questions, and builds the plan task by task after one approval. The build ends in a pull request that you review and merge.

## Requirements

- [Claude Code](https://code.claude.com/docs)
- `git`
- Rust 1.99 or later, with `cargo` on your `PATH` ([rustup.rs](https://rustup.rs))
- [GitHub CLI](https://cli.github.com) (`gh`), signed in, for the pull request

The [plugin README](lmc-sdlc/README.md#install) lists the optional tools.

## Install

In a terminal:

```sh
claude plugin marketplace add linus-McM/lmc-sdlc-rs
claude plugin install lmc-sdlc@lmc-sdlc-rs
```

Or in a Claude Code session:

```
/plugin marketplace add linus-McM/lmc-sdlc-rs
/plugin install lmc-sdlc@lmc-sdlc-rs
```

Then start a new Claude Code session. The first session builds the plugin's Rust binary, which takes about a minute.

To check the installation, run `claude plugin list`. It shows `lmc-sdlc@lmc-sdlc-rs` as enabled.

## Use

Run these in a Claude Code session, in the repository you want to change:

| Command | What it does |
|---|---|
| `/lmc-sdlc:create-spec <idea>` | Turns an idea into a specification |
| `/lmc-sdlc:plan <spec.md>` | Plans a specification, asks for your approval, then builds it |
| `/lmc-sdlc:run` | Resumes a build where it stopped |
| `/lmc-sdlc:view` | Opens a live page of the plan and the work in progress |
| `/lmc-sdlc:stretch <roadmap.md>` | Writes a stretch brief from a roadmap or a backlog; builds nothing |

The [plugin README](lmc-sdlc/README.md) describes the gates, the settings and the files the plugin writes.

## Update

```sh
claude plugin marketplace update lmc-sdlc-rs
claude plugin update lmc-sdlc@lmc-sdlc-rs
```

Then start a new session.

## Uninstall

```sh
claude plugin uninstall lmc-sdlc@lmc-sdlc-rs
claude plugin marketplace remove lmc-sdlc-rs
```

## Run from a clone

To try the plugin without installing it:

```sh
git clone https://github.com/linus-McM/lmc-sdlc-rs.git
claude --plugin-dir ./lmc-sdlc-rs/lmc-sdlc
```
