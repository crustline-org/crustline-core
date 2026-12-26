"""Installs, updates and removes a node on this machine as an owner would.

    python3 packaging/tests/check.py WORK_DIRECTORY

WORK_DIRECTORY comes from prepare.py. Run it as root or administrator, and only
on a machine that can be thrown away: it installs a service and an account.
"""

import functools
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import threading
import time
from datetime import UTC, datetime, timedelta
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HUB_PORT = 18443
FILE_PORT = 18080
IS_WINDOWS = platform.system() == "Windows"
ROOT = Path(r"C:\Program Files\Crustline" if IS_WINDOWS else "/opt/crustline")
SETUP = ROOT / "boot" / ("crustline-setup.exe" if IS_WINDOWS else "crustline-setup")
PHRASE = r"^(?:[a-z]+ ){23}[a-z]+$"


def check(condition, what):
    if not condition:
        raise AssertionError(what)
    print(f"ok: {what}", flush=True)


def wait_for(condition, what, patience=40):
    end = time.monotonic() + patience
    while not condition():
        if time.monotonic() > end:
            raise AssertionError(f"timeout: {what}")
        time.sleep(0.5)
    print(f"ok: {what}", flush=True)


def run(*command, expect=0, **options):
    command = [str(part) for part in command]
    result = subprocess.run(
        command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, encoding="utf-8", errors="replace", timeout=180, **options,
    )  # fmt: skip
    if result.returncode != expect:
        raise AssertionError(f"{command} returned {result.returncode}:\n{result.stdout}")
    return result.stdout


def setup(*arguments, expect=0):
    return run(SETUP, *arguments, expect=expect)


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def serve_files(directory):
    handler = functools.partial(QuietHandler, directory=directory)
    server = ThreadingHTTPServer(("127.0.0.1", FILE_PORT), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()


def start_hub(work):
    program = work / "programs" / ("crustline-hub.exe" if IS_WINDOWS else "crustline-hub")
    log = (work / "hub.log").open("w")
    command = [program, "--listen", f"127.0.0.1:{HUB_PORT}"]
    return subprocess.Popen(command, cwd=work, stdout=log, stderr=log)


def install(work, *answers, expect=0):
    """Runs the installer the way that the documentation shows."""
    if IS_WINDOWS:
        program = work / "site/install/crustline-setup-windows-x86_64.exe"
        return run(program, "install", *answers, expect=expect)
    script = f"curl -fsSL http://127.0.0.1:{FILE_PORT}/install/install.sh | sh -s -- install"
    return run("sh", "-c", script + ' "$@"', "sh", *answers, expect=expect)


def interactive_install(work):
    """Answers the questions on a terminal. Returns the phrase and the output."""
    import pty

    pid, terminal = pty.fork()
    if pid == 0:
        script = f"curl -fsSL http://127.0.0.1:{FILE_PORT}/install/install.sh | sh"
        os.execvp("sh", ["sh", "-c", script])
    output, position = "", 0

    def read_until(text):
        nonlocal output, position
        end = time.monotonic() + 90
        while text not in output[position:]:
            if time.monotonic() > end:
                raise AssertionError(f"no question {text!r} in:\n{output}")
            try:
                output += os.read(terminal, 4096).decode().replace("\r\n", "\n")
            except OSError:
                raise AssertionError(f"ended before {text!r}:\n{output}") from None
        position = output.index(text, position) + len(text)

    def answer(question, text):
        read_until(question)
        os.write(terminal, f"{text}\n".encode())

    answer("Is it the same? (yes/no): ", "yes")
    answer("Number: ", "1")  # the game
    answer("Public address or domain", "127.0.0.1")
    answer("Port of the game server [27015]: ", "")
    answer("Name of your server: ", "Interactive")
    answer("How many players fit on it: ", "50")
    answer("Number: ", "3")  # not one of the options
    answer("Number: ", "1")  # public
    answer("Number: ", "1")  # updates by themselves
    answer("Number: ", "1")  # although the node does not see the players
    answer("Number: ", "1")  # a new server
    read_until("Recovery phrase:")
    start = position
    read_until("enter word ")
    words = re.findall(r"\d+\. ([a-z]+)", output[start:position])
    read_until(": ")
    number = int(re.search(r"enter word (\d+): $", output)[1])
    os.write(terminal, b"0\n")  # not a word of any phrase, unlike "wrong"
    answer(f"enter word {number}: ", words[number - 1])
    read_until("crustline-setup update")
    os.close(terminal)
    check(os.waitpid(pid, 0)[1] in (0, 1), "the installer has ended")
    return " ".join(words), output


def server_id():
    return re.search(r"ServerID:\s+(\w{64})", setup("status"))[1]


def is_listed():
    return re.search(rf":{HUB_PORT}: listed$", setup("status"), re.MULTILINE)


def check_permissions():
    identity = ROOT / "keys/server.identity"
    if IS_WINDOWS:
        rights = run("icacls", identity)
        print(rights)
        check(r"NT SERVICE\Crustline" in rights, "the service can read its key")
        check("Users" not in rights and "Everyone" not in rights, "other users cannot")
        return
    user = ("setpriv", "--reuid=nobody", "--regid=nogroup", "--clear-groups")
    run(*user, "cat", identity, expect=1)
    check(True, "other users cannot read the key")
    (process,) = run("pgrep", "-x", "crustd").split()
    owner = run("ps", "-o", "user=", "-p", process).strip()
    check(owner == "crustline", "the node runs under its own account")


def crash(name="crustd"):
    """Ends a program without warning. Returns a function that finds a new one."""
    if IS_WINDOWS:

        def process():
            listing = run("tasklist", "/fi", f"imagename eq {name}.exe", "/fo", "csv", "/nh")
            found = re.search(rf'"{name}.exe","(\d+)"', listing)
            return found and found[1]

        old = process()
        run("taskkill", "/f", "/pid", old)
    else:

        def process():
            result = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True)
            return result.stdout.strip()

        old = process()
        run("kill", "-9", old)
    return lambda: process() and process() != old


def check_stop_after_crash():
    """An update may stop the service while a restart is still due after a failure."""

    def state():
        return re.search(r"STATE\s+: \d+\s+(\w+)", run("sc", "query", "Crustline"))[1]

    crash()
    time.sleep(1)
    # Something else may start it before the restart is due.
    subprocess.run(["sc", "start", "Crustline"], capture_output=True)
    wait_for(lambda: state() == "RUNNING", "the service runs after a crash")
    run("sc", "stop", "Crustline")
    wait_for(lambda: state() == "STOPPED", "it can be stopped at once")
    time.sleep(8)
    check(state() == "STOPPED", "Windows does not start it again")
    run("sc", "start", "Crustline")


def publish(work, version):
    shutil.rmtree(work / "site/updates")
    shutil.copytree(work / "releases" / version, work / "site/updates")


def version():
    return re.search(r"Version:\s+(\S+)", setup("status"))[1]


def is_settled():
    """Whether no version is on trial, and nobody looks for one."""
    if "on trial" in setup("status"):
        return False
    if IS_WINDOWS:
        state = run("powershell", "-Command", "(Get-ScheduledTask 'Crustline update').State")
        return "Running" not in state
    state = run("systemctl", "show", "--property=ActiveState", "crustline-update.service")
    return "inactive" in state


def update_settings(**changes):
    """Edits the [update] table as an owner would. The updater reads it each time."""
    file = ROOT / "config/crustd.toml"
    text = file.read_text(encoding="utf-8")
    for name, value in changes.items():
        text, count = re.subn(rf"^{name} = .*$", f"{name} = {value}", text, flags=re.MULTILINE)
        assert count == 1, f"{name} in\n{text}"
    file.write_text(text, encoding="utf-8")


def check_automatic_updates(work, first_id):
    wait_for(is_settled, "the first look for updates has ended")
    publish(work, "1.2.0")
    setup("update", "--scheduled")
    status = setup("status")
    check("1.2.0 is available: it is installed after" in status, "a new release waits")
    check(version() == "1.1.0", "it is not installed early")

    update_settings(delay_days=0, window='"00:00-00:00"')
    setup("update", "--scheduled")
    check("players" in setup("status"), "without knowing the players, it still waits")

    update_settings(with_players='"allowed"')
    print(setup("update", "--scheduled"))
    status = setup("status")
    print(status)
    check(version() == "1.1.0" and "running" in status, "after a broken release, the old one runs")
    check("1.2.0 was replaced by the version before" in status, "the owner is told")
    check(server_id() == first_id, "it is still the same server")
    output = setup("update", "--scheduled") + setup("update")
    check("Installing" not in output and "did not work here" in output, "it is not tried again")
    wait_for(is_listed, "the server is listed after that")

    publish(work, "1.3.0")
    command = [str(SETUP), "update", "--scheduled"]
    with (work / "interrupted.log").open("w") as log:
        update = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        try:
            wait_for(lambda: version() == "1.3.0", "the next release is on trial")
        finally:
            update.kill()
            update.wait()
            print((work / "interrupted.log").read_text())
    check("on trial" in setup("status"), "the update is interrupted")
    setup("update", "--scheduled")
    status = setup("status")
    check(version() == "1.3.0" and "on trial" not in status, "it goes on after that")
    check("running" in status, "the release after the broken one runs")
    kept = sorted(path.name for path in (ROOT / "releases").iterdir())
    check(kept == ["1.1.0", "1.3.0"], "only the version before is kept")

    setup("update", "--previous")
    check(version() == "1.1.0", "the owner can go back")
    setup("update", "--previous", expect=1)
    check(True, "but not further")


def check_important_update(work):
    """The owner allows nothing, and still gets a release that closes a hole."""
    update_settings(mode='"manual"', with_players='"never"', window='"02:00-02:01"')
    publish(work, "1.4.0")
    setup("update", "--scheduled")
    status = setup("status")
    check("1.4.0 is important" in status, "the owner hears of an important release")
    check(version() == "1.1.0", "it waits for the players at first")

    # As if it had been offered two days ago.
    report = ROOT / "state/updates.json"
    content = json.loads(report.read_text())
    seen = datetime.now(UTC) - timedelta(days=2)
    content["first_seen"]["1.4.0"] = seen.strftime("%Y-%m-%dT%H:%M:%SZ")
    report.write_text(json.dumps(content))
    setup("update", "--scheduled")
    check(version() == "1.4.0", "but not longer than a day")


def main():
    work = Path(sys.argv[1]).resolve()
    check(not ROOT.exists(), "the machine has no node yet")
    text = (work / "distribution/distribution.toml").read_text()
    repo_id = re.search(r'repo_id = "(\w+)"', text)[1]
    serve_files(work / "site")
    hub = start_hub(work)
    phrase_file = work / "phrase.txt"
    phrase_file.unlink(missing_ok=True)
    answers = (
        "--name", "Test server", "--game", "org.example.game", "--address", "127.0.0.1:27015",
        "--max-players", 50, "--visibility", "public",
    )  # fmt: skip
    try:
        output = install(work, *answers, expect=1)
        check("--repo-id is needed" in output, "nothing is trusted without the RepoID")
        output = install(work, "--repo-id", "0" * 64, *answers, expect=1)
        check("differs from the expected" in output, "a wrong RepoID stops the installation")
        output = install(work, "--repo-id", repo_id, *answers, expect=1)
        check("--phrase-to is needed" in output, "the phrase is never lost")

        output = install(work, "--repo-id", repo_id, *answers, "--phrase-to", phrase_file)
        print(output)
        check("TEST" in output, "a test version says so")
        check("Important updates are installed" in output, "the owner is told about updates")
        phrase = phrase_file.read_text().strip()
        check(re.match(PHRASE, phrase) and phrase not in output, "the phrase is only in the file")
        check(is_listed(), "the Hub lists the server")
        check("1.0.0" in setup("status"), "the first release is installed")
        first_id = server_id()
        check_permissions()

        check("http://127.0.0.1:" in setup("panel"), "the owner gets a link to the panel")

        has_restarted = crash()
        wait_for(has_restarted, "the node starts again after a crash")

        output = install(work, "--repo-id", repo_id)
        check(server_id() == first_id, "installing again keeps the server")

        wait_for(is_settled, "the system looks for updates")
        if IS_WINDOWS:
            check_stop_after_crash()
            has_restarted = crash("crustline-setup")
            wait_for(has_restarted, "the program that runs the node starts again too")
        wait_for(lambda: "running\n" in setup("status"), "players can sign in after that")
        publish(work, "1.1.0")
        check("1.1.0 is available" in setup("update", "--check"), "the update is announced")
        setup("update")
        status = setup("status")
        check("1.1.0" in status and "running" in status, "the second release runs")
        check(server_id() == first_id, "the update keeps the server")
        wait_for(is_listed, "the server is listed after the update")
        wait_for(is_settled, "the second release passes its trial")
        check_automatic_updates(work, first_id)
        check_important_update(work)

        check("Own Hub" not in setup("status"), "the Hub is off by default")
        hub_phrase = work / "hub-phrase.txt"
        hub_phrase.unlink(missing_ok=True)
        setup("hub", "on", "--phrase-to", hub_phrase)
        own = re.search(r"Own Hub:\s+(https://\S+)", setup("status"))[1]
        client = work / "programs" / ("crustline.exe" if IS_WINDOWS else "crustline")

        def own_hub_lists_it():
            command = [client, "servers", "--network", "0011223344556677", "--hub", own]
            result = subprocess.run(command, cwd=work, capture_output=True, text=True)
            return first_id in result.stdout

        wait_for(own_hub_lists_it, "the own Hub lists the server")
        setup("hub", "off")
        check("Own Hub" not in setup("status"), "the Hub is off again")

        shutil.copy(SETUP, work / SETUP.name)
        setup("uninstall")
        wait_for(lambda: not SETUP.exists(), "the program is removed")
        check((ROOT / "keys/server.identity").exists(), "the identity stays")
        install(work, "--repo-id", repo_id)
        check(server_id() == first_id, "installing after that brings the server back")

        setup("uninstall", "--delete-data")
        wait_for(lambda: not ROOT.exists(), "nothing is left")
        # The new key has to be younger than the old one, counted in seconds.
        time.sleep(1.1)
        install(work, "--repo-id", repo_id, *answers, "--phrase-from", phrase_file)
        check(server_id() == first_id, "the phrase alone brings the server back")
        setup("uninstall", "--delete-data")
        wait_for(lambda: not ROOT.exists(), "nothing is left again")

        if not IS_WINDOWS:
            phrase, output = interactive_install(work)
            print(output)
            check(len(phrase.split()) == 24, "the wizard shows the phrase")
            check(is_listed(), "a server from the wizard is listed")
            setup("uninstall", "--delete-data")
    finally:
        hub.kill()
    print("All checks have passed.")


if __name__ == "__main__":
    main()
