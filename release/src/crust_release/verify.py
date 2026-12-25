"""Check a repository the way an ordinary client does, with python-tuf's own client."""

import tempfile
from collections.abc import Iterator
from pathlib import Path
from urllib.parse import unquote, urlsplit

from tuf.api.exceptions import DownloadError, DownloadHTTPError, RepositoryError
from tuf.ngclient import FetcherInterface, Updater

from crust_release.errors import ReleaseError
from crust_release.repository import Repository

_BASE = "repository:///"


class _DirectoryFetcher(FetcherInterface):
    """Serves a repository directory to the client without a network."""

    def __init__(self, base: Path):
        self._base = base.resolve()

    def _fetch(self, url: str) -> Iterator[bytes]:
        path = (self._base / unquote(urlsplit(url).path).lstrip("/")).resolve()
        if not path.is_relative_to(self._base) or not path.is_file():
            raise DownloadHTTPError(f"{path.name} not found", 404)
        with path.open("rb") as file:
            while chunk := file.read(1 << 16):
                yield chunk

    def fetch(self, url: str) -> Iterator[bytes]:
        # `_fetch` is a generator, so its errors appear while it is being read.
        try:
            yield from self._fetch(url)
        except OSError as error:
            raise DownloadError(f"cannot read {url}") from error


def verify_repository(repository: Repository, trusted_root: bytes) -> list[str]:
    """Download everything on offer and return the verified target paths."""
    state = repository.load()
    paths = sorted(path for role in state.channels.values() for path in role.signed.targets)
    with tempfile.TemporaryDirectory(prefix="crust-verify-") as cache:
        target_dir = Path(cache) / "targets"
        target_dir.mkdir()
        try:
            client = Updater(
                metadata_dir=str(Path(cache) / "metadata"),
                metadata_base_url=_BASE + "metadata/",
                target_dir=str(target_dir),
                target_base_url=_BASE + "targets/",
                fetcher=_DirectoryFetcher(repository.path),
                bootstrap=trusted_root,
            )
            client.refresh()
        except (RepositoryError, DownloadError, OSError) as error:
            raise ReleaseError(f"a client rejects the repository: {error}") from error
        for path in paths:
            try:
                info = client.get_targetinfo(path)
                if info is None:
                    raise ReleaseError(f"a client does not find {path}")
                downloaded = client.download_target(info)
            except (RepositoryError, DownloadError) as error:
                raise ReleaseError(f"a client rejects {path}: {error}") from error
            Path(downloaded).unlink()
    return paths
