"""Temporary: lists what is in the newest releases, and runs nothing."""

import io
import json
import re
import tarfile
import urllib.request
import zipfile

from releases import FASTERMP, LISTS, read


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "crustline-watch"})
    with urllib.request.urlopen(request, timeout=120) as answer:
        return answer.read()


print("FasterMP manifest", json.dumps(read(FASTERMP)))
page = get("https://fastermp.app/").decode(errors="replace")
print("FasterMP links", sorted(set(re.findall(r'(?:href|src)="([^"]+)"', page)))[:80])

for name, url in LISTS.items():
    is_done = False
    for release in read(url.replace("=3", "=20")):
        print("RELEASE", name, release["tag_name"], release["prerelease"], release["published_at"])
        if is_done:
            continue
        for asset in release["assets"]:
            file, size = asset["name"], asset["size"]
            print("   asset", size, file)
            is_archive = file.endswith((".zip", ".tar.gz")) and size < 250e6
            if is_archive and re.search("linux-x|win64|windows-x64|ReVIved", file) and "auncher" not in file:
                is_done = True
                data = io.BytesIO(get(asset["browser_download_url"]))
                if file.endswith(".zip"):
                    names = zipfile.ZipFile(data).namelist()
                else:
                    names = tarfile.open(fileobj=data).getnames()
                print("   contents", len(names), [one for one in names if one.count("/") < 3][:80])
            if "SUMS" in file and size < 1000:
                print("   sums", get(asset["browser_download_url"])[:600])
