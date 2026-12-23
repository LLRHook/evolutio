#!/usr/bin/env python3
"""Render packaging/icon.svg into PNG sizes, Windows .ico, and macOS .icns."""
import os
import struct
import subprocess
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
SVG = os.path.join(ROOT, "icon.svg")
OUT_DIR = os.path.join(ROOT, "icons")
os.makedirs(OUT_DIR, exist_ok=True)

PNG_SIZES = [16, 32, 48, 64, 128, 256, 512, 1024]

def render_png(size: int) -> str:
    out = os.path.join(OUT_DIR, f"evolutio-{size}.png")
    subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), SVG, "-o", out],
        check=True,
    )
    return out

pngs = {size: render_png(size) for size in PNG_SIZES}

# Windows .ico with embedded PNG frames (16, 32, 48, 64, 128, 256).
ico_sizes = [16, 32, 48, 64, 128, 256]
ico_path = os.path.join(OUT_DIR, "evolutio.ico")
subprocess.run(
    ["magick", *[pngs[s] for s in ico_sizes], ico_path],
    check=True,
)

# macOS .icns (Apple Icon Image format with PNG chunks).
ICNS_TYPES = [
    (16, b"icp4"),
    (32, b"icp5"),
    (64, b"icp6"),
    (128, b"ic07"),
    (256, b"ic08"),
    (512, b"ic09"),
    (1024, b"ic10"),
]
chunks = bytearray()
for size, tag in ICNS_TYPES:
    with open(pngs[size], "rb") as f:
        data = f.read()
    chunks.extend(tag)
    chunks.extend(struct.pack(">I", len(data) + 8))
    chunks.extend(data)

icns_path = os.path.join(OUT_DIR, "evolutio.icns")
with open(icns_path, "wb") as f:
    f.write(b"icns")
    f.write(struct.pack(">I", len(chunks) + 8))
    f.write(chunks)

print(f"Generated {len(PNG_SIZES)} PNGs, {ico_path}, and {icns_path}")
