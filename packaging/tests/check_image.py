"""Runs the container image as an owner would.

    python3 packaging/tests/check_image.py WORK_DIRECTORY

WORK_DIRECTORY comes from `prepare.py --image`. Needs Docker on Linux.
"""

import re
import sys
import tempfile
from pathlib import Path

from check import check, run, serve_files, start_hub, wait_for

NAME = "crustline-image-test"


def main():
    work = Path(sys.argv[1]).resolve()
    text = (work / "distribution/distribution.toml").read_text()
    repo_id = re.search(r'repo_id = "(\w+)"', text)[1]
    serve_files(work / "site")
    hub = start_hub(work)
    run("docker", "volume", "create", NAME)
    base = ("docker", "run", "--network=host", "--read-only", "--cap-drop=ALL", "-v")
    base += (f"{NAME}:/crustline",)
    try:
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "image.tar"
            installer = work / "site/install/crustline-setup-linux-x86_64"
            options = ("--repo-id", repo_id, "--output", archive)
            output = run(installer, "--root", f"{directory}/trust", "image", *options)
            check("1.0.0" in output, "the image is downloaded and verified")
            image = re.search(r"Loaded image: (\S+)", run("docker", "load", "-i", archive))[1]

        output = run(*base, "--rm", image, expect=1)
        check("configure" in output, "a container without settings says what to do")
        # The phrase goes to the volume, because a test has no terminal.
        output = run(
            *base, "--rm", image, "configure", "--name", "Container", "--game",
            "org.example.game", "--address", "127.0.0.1:27015", "--max-players", 50,
            "--visibility", "public", "--phrase-to", "/crustline/phrase.txt",
        )  # fmt: skip
        print(output)
        run(*base, "--detach", "--restart=unless-stopped", "--name", NAME, image)

        def status():
            return run("docker", "exec", NAME, "crustline-setup", "status")

        wait_for(lambda: ": listed" in status(), "the Hub lists the server")
        print(status())
        server_id = re.search(r"ServerID:\s+(\w{64})", status())[1]
        output = run("docker", "exec", NAME, "crustline-setup", "update", "--check")
        check("1.0.0" in output, "the container knows its version")
        output = run("docker", "exec", NAME, "crustline-setup", "update", expect=1)
        check("replace the image" in output, "the container does not update itself")

        run("docker", "stop", NAME)
        code = run("docker", "inspect", "--format={{.State.ExitCode}}", NAME).strip()
        check(code == "0", "the node stops when it is asked to")
        run("docker", "rm", NAME)
        run(*base, "--detach", "--name", NAME, image)
        wait_for(lambda: server_id in status(), "a new container continues with the volume")
    finally:
        hub.kill()
        run("docker", "rm", "--force", NAME)
        run("docker", "volume", "rm", NAME)
    print("All checks have passed.")


if __name__ == "__main__":
    main()
