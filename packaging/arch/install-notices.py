"""Install original notices that cargo-about reports as generic licenses."""

import json
from pathlib import Path
from shutil import copyfile
import sys


notices = {
    "ab_glyph": ("LICENSE",),
    "ab_glyph_rasterizer": ("LICENSE",),
    "chrono": ("LICENSE.txt",),
    "dpi": ("LICENSE", "LICENSE-LIBM-MIT"),
    "epaint_default_fonts": ("fonts/*.txt",),
    "libm": ("LICENSE.txt",),
    "owned_ttf_parser": ("LICENSE",),
    "type-map": ("LICENSE-MIT",),
}

metadata = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
output = Path(sys.argv[2])
for package in metadata["packages"]:
    paths = notices.get(package["name"], ())
    if not paths:
        continue
    source = Path(package["manifest_path"]).parent
    destination = output / f"{package['name']}-{package['version']}"
    destination.mkdir(exist_ok=True)
    for pattern in paths:
        files = sorted(source.glob(pattern))
        if not files:
            raise FileNotFoundError(source / pattern)
        for file in files:
            copyfile(file, destination / file.name)
