"""Keeps one issue open for each multiplayer whose newest server does not work
with our adapter, and closes it once it does.

    python3 adapters/watch/report.py RESULTS ADDRESS

RESULTS is a directory with the results of `watch.py`, and ADDRESS the page with
the logs. It needs `gh`, with the right to write issues of GITHUB_REPOSITORY.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

TITLES = {
    "fastermp": "FasterMP",
    "americasm": "AmericasM",
    "vi-mp": "VI:MP",
    "vi-mp-beta": "VI:MP beta",
    "revivedmp": "ReVIvedMP",
}
STATES = {
    "failed": "Our adapter does not work with the newest server.",
    "unavailable": "The newest server could not be fetched or its signature is wrong, so nobody knows whether our adapter works with it.",
}
# Who else opens an issue with such a title has nothing to do with this.
AUTHOR = "github-actions[bot]"


def api(path, *fields, method="GET"):
    command = ["gh", "api", "--method", method, f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]
    for name, value in fields:
        command += ["--raw-field", f"{name}={value}"]
    return json.loads(subprocess.run(command, check=True, capture_output=True, text=True).stdout)


def plain(text):
    """Others may have written it, so it is no Markdown and mentions nobody."""
    text = "".join(char if char.isprintable() and char != "`" else " " for char in str(text))
    return text[:300]


def results(directory):
    known = {}
    for file in Path(directory).rglob("result.json"):
        result = json.loads(file.read_text())
        if result.get("name") in TITLES:
            known[result["name"]] = result
    missing = {"version": None, "state": "unavailable", "reason": "the check itself did not end"}
    return {name: known.get(name, missing) for name in TITLES}


def words(result, address):
    lines = [
        STATES[result["state"]],
        "",
        f"- Version: `{plain(result['version'] or 'unknown')}`",
        f"- Reason: `{plain(result['reason'])}`",
        f"- [Logs]({address})",
        "",
        "This issue closes by itself once the nightly check passes.",
    ]
    return "\n".join(lines)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    directory, address = sys.argv[1:]
    issues = api("issues?state=open&per_page=100&creator=" + AUTHOR.replace("[", "%5B").replace("]", "%5D"))
    open_issues = {issue["title"]: issue for issue in issues}
    for name, result in results(directory).items():
        title = f"{TITLES[name]}: the newest server does not pass our check"
        issue = open_issues.get(title)
        if result["state"] == "passed":
            if issue:
                number = issue["number"]
                text = f"It works with `{plain(result['version'])}`."
                api(f"issues/{number}/comments", ("body", text), method="POST")
                api(f"issues/{number}", ("state", "closed"), method="PATCH")
        elif issue:
            # Nobody hears of an edit, so the same failure disturbs only once.
            api(f"issues/{issue['number']}", ("body", words(result, address)), method="PATCH")
        else:
            owner = os.environ.get("ASSIGNEE")
            fields = [("title", title), ("body", words(result, address))]
            fields += [("assignees[]", owner)] if owner else []
            api("issues", *fields, method="POST")
        print(f"{name}: {result['state']}")


if __name__ == "__main__":
    main()
