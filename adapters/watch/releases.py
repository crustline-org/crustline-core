"""Shows the newest releases of the multiplayers for which we have an adapter.

    python3 adapters/watch/releases.py

It reads only the pages with their releases, never their source.
"""

import json
import sys
import urllib.request

FASTERMP = "https://fastermp.app/downloads/update.json"
LISTS = {
    "AmericasM": "https://git.gtahub.st/api/v1/repos/Vonsek/AmericasM/releases?limit=3",
    "VI:MP": "https://api.github.com/repos/VI-MP/VI-MP/releases?per_page=3",
    "ReVIvedMP": "https://git.revive.mp/api/v1/repos/ReVIved/ReVIved-MP/releases?limit=3",
}


def read(url):
    request = urllib.request.Request(url, headers={"User-Agent": "crustline-watch"})
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.loads(answer.read(4 * 1024 * 1024))


def main():
    failed = False
    try:
        print("FasterMP: build", read(FASTERMP)["build"])
    except Exception as error:
        failed = True
        print("FasterMP:", error)
    for name, url in LISTS.items():
        try:
            for release in read(url):
                print(f"{name}: {release['tag_name']} of {release['published_at']}")
                for asset in release["assets"]:
                    print(f"    {asset['size']:>12} {asset['name']}")
        except Exception as error:
            failed = True
            print(f"{name}: {error}")
    sys.exit(failed)


if __name__ == "__main__":
    main()
