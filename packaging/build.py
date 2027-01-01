"""Builds what owners download: the installers and the container image.

Usage, from anywhere:

    python3 packaging/build.py --distribution DIRECTORY --out DIRECTORY \\
        --url https://updates.example/install/

The distribution directory holds distribution.toml and 1.root.json, which become
part of the installer. Needs Rust, and for Linux files that run everywhere the
target x86_64-unknown-linux-musl with musl-tools.
"""

import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
LINUX = "x86_64-unknown-linux-musl"
# The certificate authorities that the container image knows.
CERTIFICATES = Path("/etc/ssl/certs/ca-certificates.crt")
WINDOWS = "x86_64-pc-windows-msvc"


def cargo(target, packages, debug, **environment):
    """Returns the directory with the programs."""
    command = ["cargo", "build", "--locked", "--target", target]
    if not debug:
        command.append("--release")
    for package in packages:
        command += ["--package", package]
    subprocess.run(command, cwd=HERE.parent, check=True, env={**os.environ, **environment})
    base = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parent / "target"))
    return base / target / ("debug" if debug else "release")


def write_script(program, urls, out):
    """Writes install.sh, which accepts only this program."""
    addresses = " ".join(f"{url.rstrip('/')}/{program.name}" for url in urls)
    # They end up inside a shell script.
    if not addresses or set(addresses) & set("'\"\\$`\n"):
        raise SystemExit("--url is needed, without quotes and other special characters")
    text = (HERE / "install.sh").read_text(encoding="utf-8")
    text = text.replace("@URLS@", addresses)
    text = text.replace("@SHA256@", hashlib.sha256(program.read_bytes()).hexdigest())
    script = out / "install.sh"
    script.write_text(text, encoding="utf-8", newline="\n")
    script.chmod(0o755)


def build_image(programs, version, tag, out):
    with tempfile.TemporaryDirectory() as context:
        context = Path(context)
        (context / "home").mkdir()
        for name in ("crustd", "crustline-setup"):
            shutil.copy(programs / name, context)
        shutil.copy(HERE / "Dockerfile", context)
        shutil.copy(CERTIFICATES, context)
        subprocess.run(
            ["docker", "build", "--build-arg", f"VERSION={version}", "--tag", tag, context],
            check=True,
        )
    archive = out / f"crustline-node-{version}-docker-x86_64.tar"
    subprocess.run(["docker", "save", "--output", archive, tag], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--distribution", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--url", action="append", default=[], help="where --out will be served")
    parser.add_argument("--version", help="of the release, which the node shows")
    parser.add_argument("--image", metavar="VERSION", help="also build the container image")
    parser.add_argument("--tag", default="crustline/node", help="name of the image")
    parser.add_argument("--debug", action="store_true", help="build faster, for tests")
    options = parser.parse_args()

    distribution = options.distribution.resolve()
    with (distribution / "distribution.toml").open("rb") as file:
        is_test = tomllib.load(file).get("test", False)
    out = options.out.resolve()
    out.mkdir(parents=True, exist_ok=True)

    is_windows = platform.system() == "Windows"
    target = WINDOWS if is_windows else LINUX
    environment = {"CRUSTLINE_DISTRIBUTION": str(distribution)}
    if version := options.version or options.image:
        environment["CRUSTLINE_VERSION"] = version
    programs = cargo(target, ["crustline-setup", "crustline-node"], options.debug, **environment)
    if is_windows:
        shutil.copy(programs / "crustline-setup.exe", out / "crustline-setup-windows-x86_64.exe")
    else:
        program = out / "crustline-setup-linux-x86_64"
        shutil.copy(programs / "crustline-setup", program)
        write_script(program, options.url, out)
        if options.image:
            build_image(programs, options.image, f"{options.tag}:{options.image}", out)
    print(f"Installers are in {out}")
    if is_test:
        print("They are for tests only: the distribution uses test keys.")


if __name__ == "__main__":
    main()
