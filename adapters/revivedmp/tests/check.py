"""Temporary: shows how the server wants to be set up."""

import sys
from pathlib import Path

release = Path(sys.argv[2])
for name in ("README.txt", "revived-server.example.toml"):
    print(f"--- {name}\n{(release / name).read_text(errors='replace')[:14000]}")
sys.exit("not written yet")
