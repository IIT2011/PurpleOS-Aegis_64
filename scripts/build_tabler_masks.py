"""Rasterize selected MIT licensed Tabler outline app glyphs into kernel alpha masks."""
from pathlib import Path
from PIL import Image
import cairosvg
import io

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "assets/icons/open-source/tabler/tabler-icons-main/icons/outline"
OUTPUT = ROOT / "assets/icons/tabler-apps.alpha"
NAMES = ("terminal-2", "folder", "activity", "code", "settings")

masks = bytearray()
for name in NAMES:
    svg = (SOURCE / f"{name}.svg").read_text(encoding="utf-8").replace("currentColor", "#ffffff")
    raster = cairosvg.svg2png(bytestring=svg.encode(), output_width=48, output_height=48)
    image = Image.open(io.BytesIO(raster)).convert("RGBA").resize((24, 24), Image.Resampling.LANCZOS)
    masks.extend(image.getchannel("A").tobytes())
OUTPUT.write_bytes(masks)
print(f"Wrote {OUTPUT} with {len(NAMES)} Tabler glyphs")
