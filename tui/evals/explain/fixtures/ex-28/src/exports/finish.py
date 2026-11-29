"""The last step of an export: move the file where it belongs."""

from pathlib import Path

from storage.s3 import uploader_from_env


def finish(path: Path) -> str:
    """Upload the export when EXPORT_TARGET says so, else keep it on disk."""
    uploader = uploader_from_env()
    if uploader is None:
        return str(path)
    return uploader.upload(path)
