"""One turn of a nested, real Claude Code session with the plugin under test loaded.

AskUserQuestion is answered through Claude Code's own permission channel (can_use_tool), the
same channel the interactive pop-up uses, so the PreToolUse and PostToolUse hooks fire for real.
The question is written to <run>/ask/q-<n>.json; the turn blocks until <run>/ask/a-<n>.json
appears (written by `h answer`, i.e. by the agent standing in for the human).

argv: <run-dir> <turn-number> <prompt-file> <resume-session-id or ''>
env:  LMC_T_PLUGIN (plugin root), LMC_T_CLI (claude binary)
"""
import asyncio
import dataclasses
import json
import os
import signal
import sys
import time
import traceback
from pathlib import Path

from claude_agent_sdk import ClaudeAgentOptions, ResultMessage, query
from claude_agent_sdk.types import HookMatcher, PermissionResultAllow

run = Path(sys.argv[1])
turn = int(sys.argv[2])
prompt = Path(sys.argv[3]).read_text()
resume = sys.argv[4] if len(sys.argv) > 4 and sys.argv[4] else None
proj = run / "proj"
ask = run / "ask"
turns = run / "turns"
log = (turns / f"turn-{turn}.jsonl").open("a")


def emit(obj):
    log.write(json.dumps(obj, default=str) + "\n")
    log.flush()


def ser(m):
    d = dataclasses.asdict(m) if dataclasses.is_dataclass(m) else {"repr": repr(m)}
    d["_type"] = type(m).__name__
    return d


async def can_use_tool(tool_name, input_data, context):
    if tool_name != "AskUserQuestion":
        emit({"_type": "HarnessPermission", "tool": tool_name, "input": input_data, "decision": "allow"})
        return PermissionResultAllow(updated_input=input_data)
    n = len(list(ask.glob("q-*.json"))) + 1
    q = {"n": n, "turn": turn, "asked_at": time.time(), "questions": input_data.get("questions", []),
         "prefilled_answers": input_data.get("answers")}
    (ask / f"q-{n}.json").write_text(json.dumps(q, indent=1))
    emit({"_type": "HarnessQuestion", **q})
    a = ask / f"a-{n}.json"
    while not a.exists():
        await asyncio.sleep(1)
    await asyncio.sleep(0.3)
    answers = json.loads(a.read_text())["answers"]
    emit({"_type": "HarnessAnswer", "n": n, "answers": answers})
    return PermissionResultAllow(
        updated_input={"questions": input_data.get("questions", []), "answers": answers}
    )


async def dummy_hook(input_data, tool_use_id, context):
    return {"continue_": True}


async def prompt_stream():
    yield {"type": "user", "message": {"role": "user", "content": prompt}}


def dump_hook(event):
    # An observer only: copies the event Claude Code sends for AskUserQuestion, so the recorder
    # can compare the real payload with what lmc recorded.
    cmd = f'cat > "$(mktemp "{ask}/payload-{event}-XXXXXX")"'
    return {"matcher": "AskUserQuestion", "hooks": [{"type": "command", "command": cmd, "timeout": 10}]}


settings = {
    # Only the plugin under test, never the installed copy. The user's other plugins are off too:
    # they add ~20k tokens to every request of the nested session and are not what is being tested.
    "enabledPlugins": {"lmc-sdlc@lmc-sdlc-rs": False, "caveman@caveman": False, "floorplan@floorplan": False,
                       "ui-ux-pro-max@ui-ux-pro-max-skill": False, "cc-plugin-you-should-know@builtin": False},
    "hooks": {"PreToolUse": [dump_hook("pre")], "PostToolUse": [dump_hook("post")]},
}


async def main():
    opts = ClaudeAgentOptions(
        cwd=str(proj),
        cli_path=os.environ["LMC_T_CLI"],
        plugins=[{"type": "local", "path": os.environ["LMC_T_PLUGIN"]}],
        settings=json.dumps(settings),
        strict_mcp_config=True,  # no MCP connectors in the nested session: the plugin uses none
        model=os.environ.get("LMC_T_MODEL") or None,
        system_prompt={"type": "preset", "preset": "claude_code"},
        resume=resume,
        can_use_tool=can_use_tool,
        hooks={"PreToolUse": [HookMatcher(matcher=None, hooks=[dummy_hook])]},
        include_hook_events=True,
        stderr=lambda s: emit({"_type": "Stderr", "text": s}),
    )
    emit({"_type": "HarnessTurnStart", "turn": turn, "resume": resume, "prompt": prompt, "at": time.time()})
    result = None
    async for m in query(prompt=prompt_stream(), options=opts):
        emit(ser(m))
        if isinstance(m, ResultMessage):
            result = ser(m)
            break
    (turns / f"turn-{turn}.result.json").write_text(json.dumps(result or {"missing": True}, default=str, indent=1))
    log.flush()
    # The turn is over. The CLI can linger for minutes after its result; do not wait for it.
    await asyncio.sleep(1)
    os.killpg(os.getpgid(0), signal.SIGTERM)


try:
    asyncio.run(main())
except BaseException as e:  # noqa: BLE001 - the harness must always leave a result file
    emit({"_type": "HarnessError", "error": repr(e), "trace": traceback.format_exc()})
    r = turns / f"turn-{turn}.result.json"
    if not r.exists():
        r.write_text(json.dumps({"harness_error": repr(e)}, indent=1))
    raise
