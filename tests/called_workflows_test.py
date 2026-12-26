#!/usr/bin/env python3
"""GitHub starts none of a workflow's jobs when one of them calls a workflow that asks for more than the job was given."""
import pathlib
import sys

import yaml

LEVEL = {"none": 0, "read": 1, "write": 2}
folder = pathlib.Path(__file__).parent.parent / ".github/workflows"
load = lambda path: yaml.safe_load(path.read_text())


def missing(given, asked):
    return [f"{name}: {level}" for name, level in (asked or {}).items() if LEVEL[level] > LEVEL[(given or {}).get(name, "none")]]


assert missing({}, {"contents": "read"}) == ["contents: read"]
assert missing({"contents": "read"}, {"contents": "read"}) == []

problems = []
for path in sorted(folder.glob("*.yml")):
    workflow = load(path)
    for name, job in workflow["jobs"].items():
        if not str(job.get("uses", "")).startswith("./"):
            continue
        called = load(folder.parent.parent / job["uses"])
        given = job.get("permissions", workflow.get("permissions"))
        for inner_name, inner in called["jobs"].items():
            for lack in missing(given, inner.get("permissions", called.get("permissions"))):
                problems.append(f"{path.name}: job {name} does not give {lack}, which {inner_name} asks for")
print("\n".join(problems) or "ok")
sys.exit(bool(problems))
