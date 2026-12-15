#!/usr/bin/env python3
"""Decompress ui/assets/fonts/*.woff2 into rust/assets/fonts/*.ttf."""

from pathlib import Path
import struct
from fontTools.ttLib import TTFont

REPO_ROOT = Path(__file__).resolve().parents[2]
SRC_DIR = REPO_ROOT / "ui" / "assets" / "fonts"
DST_DIR = REPO_ROOT / "rust" / "assets" / "fonts"


def main() -> None:
    DST_DIR.mkdir(parents=True, exist_ok=True)
    woff2_files = sorted(SRC_DIR.glob("*.woff2"))
    if not woff2_files:
        raise SystemExit(f"No .woff2 files found in {SRC_DIR}")

    for src in woff2_files:
        dst = DST_DIR / f"{src.stem}.ttf"
        font = TTFont(src)
        font.flavor = None
        font.save(dst)

        data = dst.read_bytes()
        if len(data) < 4:
            raise SystemExit(f"Output too small: {dst}")
        sfnt_tag = struct.unpack(">I", data[:4])[0]
        if sfnt_tag != 0x00010000:
            raise SystemExit(
                f"Unexpected SFNT header 0x{sfnt_tag:08x} in {dst} (expected 0x00010000)"
            )
        print(f"Converted {src.name} -> {dst.name} ({len(data)} bytes, sfnt=0x{sfnt_tag:08x})")


if __name__ == "__main__":
    main()
