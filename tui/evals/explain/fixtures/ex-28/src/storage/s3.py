"""Upload finished exports to S3."""

import os
from pathlib import Path

import boto3


class S3Uploader:
    def __init__(self) -> None:
        self.bucket = os.environ["S3_EXPORT_BUCKET"]
        self.prefix = os.environ.get("S3_EXPORT_PREFIX", "")
        region = os.environ["S3_EXPORT_REGION"]
        self.client = boto3.client("s3", region_name=region)

    def upload(self, path: Path) -> str:
        key = f"{self.prefix}{path.name}"
        self.client.upload_file(str(path), self.bucket, key)
        return f"s3://{self.bucket}/{key}"


def uploader_from_env():
    """The uploader EXPORT_TARGET picks, or None to keep exports on disk."""
    if os.environ.get("EXPORT_TARGET", "disk") == "s3":
        return S3Uploader()
    return None
