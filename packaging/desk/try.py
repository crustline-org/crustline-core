"""Starts the desk on Windows with start.cmd, as its owner would, and opens the page.

    python packaging/desk/try.py DIRECTORY

DIRECTORY has crustline-desk.exe and start.cmd. The computer needs Git and uv. A
directory with releases is put where the owner has theirs, so this is meant for a
computer that is thrown away.
"""

import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

PORT = 18099
SECONDS = 180
ROOT = Path(__file__).parents[2]


def main() -> None:
    directory = Path(sys.argv[1]).resolve()
    releases = Path("C:/crustline-release/repo")
    if not releases.exists():
        shutil.copytree(ROOT / "crates/crust-updater/tests/fixtures/older", releases)

    log = directory / "log.txt"
    with log.open("wb") as output:
        # A new console, like the window that a double click opens.
        desk = subprocess.Popen(
            ["cmd", "/c", str(directory / "start.cmd"), "--no-browser", "--port", str(PORT)],
            stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
            creationflags=subprocess.CREATE_NEW_CONSOLE,
        )  # fmt: skip
    try:
        page = wait_for_page(desk)
        # Problems of the first minute, such as with the Hubs, must not end it.
        time.sleep(15)
        is_running = desk.poll() is None
    finally:
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(desk.pid)], capture_output=True)
        print(log.read_text(errors="replace"))
    if "OpenTrack desk" not in page or not is_running:
        sys.exit("the desk did not stay open")
    print("The page was served, and the desk stayed open.")


def wait_for_page(desk: subprocess.Popen) -> str:
    for _ in range(SECONDS):
        if desk.poll() is not None:
            break
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/", timeout=5) as answer:
                return answer.read().decode()
        except (urllib.error.URLError, OSError):
            time.sleep(1)
    return ""


if __name__ == "__main__":
    main()
