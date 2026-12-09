#!/usr/bin/env python3
"""CLI surface parity: the Python Click tree vs the Rust clap tree (`wrapbook-cli debug commands`).

    ../wrapbook-cli-py/.venv/bin/python tools/cli_parity.py [--py-repo ../wrapbook-cli-py] [--bin target/debug/wrapbook-cli]

Needs the Python implementation (git tag v1-python), which is no longer in this tree:
`git worktree add ../wrapbook-cli-py v1-python`, then a venv there with `pip install -e .`, and run
this script with that venv's Python (it imports wrapbook_cli and click). The checkout is taken from
`--py-repo` or $WRAPBOOK_PY_REPO (default: ../wrapbook-cli-py next to this repo).

Reports commands missing on either side and, per command, options/arguments whose names,
types, required-ness, repeatability, defaults or choices differ. Exit code 1 on any gap.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import click

ROOT = Path(__file__).resolve().parent.parent
PY_REPO_DEFAULT = os.environ.get("WRAPBOOK_PY_REPO") or str(ROOT.parent / "wrapbook-cli-py")

GLOBAL = {"--json", "--dry-run", "--help", "--version"}


def _type(p: click.Parameter) -> str:
    if isinstance(p, click.Option) and p.is_flag:
        return "bool"
    t = p.type
    if isinstance(t, click.types.IntParamType):
        return "int"
    if isinstance(t, click.types.FloatParamType):
        return "float"
    if isinstance(t, click.types.BoolParamType):
        return "bool"
    return "str"


def _norm_default(d, typ):
    if d is None or d == () or d is False or not isinstance(d, (str, int, float)):
        return None  # includes Click's UNSET sentinel
    if typ in ("int", "float"):
        return float(d)
    return str(d)


def python_tree() -> dict:
    from wrapbook_cli.cli import cli

    out = {}

    def walk(cmd: click.Command, path: list[str]):
        if path:
            params = []
            for p in cmd.params:
                if any(o in GLOBAL for o in p.opts):
                    continue
                typ = _type(p)
                params.append({
                    "key": (next((o for o in p.opts if o.startswith("--")), p.opts[0]) if isinstance(p, click.Option) else f"<{p.name}>"),
                    "opts": sorted(p.opts) if isinstance(p, click.Option) else [],
                    "positional": isinstance(p, click.Argument),
                    "required": bool(p.required),
                    "flag": isinstance(p, click.Option) and p.is_flag,
                    "multiple": bool(getattr(p, "multiple", False)) or (isinstance(p, click.Argument) and p.nargs == -1),
                    "type": typ,
                    "choices": sorted(p.type.choices) if isinstance(p.type, click.Choice) else [],
                    "default": None if (isinstance(p, click.Option) and p.is_flag) else _norm_default(p.default, typ),
                    "name": p.name,
                })
            out[" ".join(path)] = {"params": params, "hidden": cmd.hidden, "group": isinstance(cmd, click.Group)}
        if isinstance(cmd, click.Group):
            for name, sub in cmd.commands.items():
                walk(sub, path + [name])

    walk(cli, [])
    return out


def rust_tree(binary: str) -> dict:
    data = json.loads(subprocess.run([binary, "debug", "commands"], capture_output=True, text=True, check=True).stdout)
    out = {}
    for c in data:
        params = []
        for p in c["params"]:
            opts = [o for o in (p["long"], p["short"]) if o] + p.get("aliases", []) + p.get("short_aliases", [])
            typ = p["type"]
            params.append({
                "key": p["long"] if p["long"] else f"<{p['name']}>",
                "opts": sorted(opts),
                "positional": p["positional"],
                "required": p["required"],
                "flag": p["flag"],
                "multiple": p["multiple"],
                "type": typ,
                "choices": sorted(p["choices"]),
                "default": None if p["flag"] else _norm_default(p["default"], typ),
                "name": p["name"],
            })
        out[c["path"]] = {"params": params, "hidden": c["hidden"]}
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--py-repo", default=PY_REPO_DEFAULT, help="Checkout of the Python version (tag v1-python); default $WRAPBOOK_PY_REPO or ../wrapbook-cli-py")
    ap.add_argument("--bin", default=str(ROOT / "target" / "debug" / "wrapbook-cli"))
    a = ap.parse_args(argv)
    if not (Path(a.py_repo) / "wrapbook_cli").is_dir():
        ap.error(f"{a.py_repo} is not a Python checkout (no wrapbook_cli/); see the docstring for `git worktree add ... v1-python`")
    sys.path.insert(0, str(Path(a.py_repo).resolve()))
    py, rs = python_tree(), rust_tree(a.bin)
    gaps = 0
    for path in sorted(py):
        if path not in rs:
            print(f"MISSING in rust: {path}")
            gaps += 1
            continue
        if py[path].get("group"):
            continue
        pp = {p["key"]: p for p in py[path]["params"] if not p["positional"]}
        rp = {p["key"]: p for p in rs[path]["params"] if not p["positional"]}
        for k, p in pp.items():
            r = rp.get(k)
            if not r:
                print(f"{path}: option {k} missing in rust")
                gaps += 1
                continue
            for f in ("opts", "required", "flag", "multiple", "type", "choices", "default"):
                if p[f] != r[f]:
                    print(f"{path}: option {k} {f}: python {p[f]!r} vs rust {r[f]!r}")
                    gaps += 1
        for k in rp:
            if k not in pp:
                print(f"{path}: option {k} only in rust")
        pa = [p for p in py[path]["params"] if p["positional"]]
        ra = [p for p in rs[path]["params"] if p["positional"]]
        if len(pa) != len(ra):
            print(f"{path}: arguments python {[p['name'] for p in pa]} vs rust {[p['name'] for p in ra]}")
            gaps += 1
        for p, r in zip(pa, ra):
            for f in ("required", "multiple", "type", "choices", "default"):
                if p[f] != r[f]:
                    print(f"{path}: argument {p['name']} {f}: python {p[f]!r} vs rust {r[f]!r}")
                    gaps += 1
            if p["name"] != r["name"]:
                print(f"{path}: argument name python {p['name']} vs rust {r['name']} (help text only)")
    for path in sorted(rs):
        if path not in py and not rs[path]["hidden"] and not path.startswith("debug"):
            print(f"only in rust: {path}")
    print(f"\n{len(py)} python commands/groups, {len(rs)} rust; {gaps} gaps")
    return 1 if gaps else 0


if __name__ == "__main__":
    sys.exit(main())
