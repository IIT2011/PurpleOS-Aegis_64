"""Generate the Purple app icon pack as 64x64 antialiased RGBA PNGs."""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

OUTPUT = Path(__file__).resolve().parents[1] / "assets/icons/apps"
SIZE = 256
SCALE = 4
PALETTE = {
    "terminal": (72, 224, 198),
    "files": (255, 190, 108),
    "monitor": (116, 178, 255),
    "settings": (193, 149, 255),
}


def draw_icon(name, color):
    size = SIZE * SCALE
    image = Image.new("RGBA", (size, size))
    draw = ImageDraw.Draw(image)
    purple = (111, 55, 182, 255)
    dark = (30, 20, 48, 255)
    accent = (*color, 255)
    shadow = Image.new("RGBA", image.size)
    shadow_draw = ImageDraw.Draw(shadow)
    shadow_draw.rounded_rectangle((7*SCALE, 8*SCALE, 57*SCALE, 59*SCALE), 15*SCALE, fill=(0, 0, 0, 145))
    image.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(3*SCALE)), (0, 2*SCALE))
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle((6*SCALE, 5*SCALE, 58*SCALE, 57*SCALE), 15*SCALE, fill=(35, 23, 55, 142), outline=(*color, 205), width=1*SCALE)
    draw.rounded_rectangle((9*SCALE, 8*SCALE, 55*SCALE, 54*SCALE), 12*SCALE, fill=(30, 20, 48, 95), outline=(238, 221, 255, 100), width=SCALE)
    draw.rounded_rectangle((9*SCALE, 8*SCALE, 55*SCALE, 26*SCALE), 11*SCALE, fill=(111, 55, 182, 120))
    draw.rectangle((9*SCALE, 18*SCALE, 55*SCALE, 26*SCALE), fill=(111, 55, 182, 120))
    draw.line((12*SCALE, 26*SCALE, 52*SCALE, 26*SCALE), fill=(245, 231, 255, 195), width=SCALE)
    draw.arc((10*SCALE, 7*SCALE, 54*SCALE, 52*SCALE), 195, 345, fill=(255, 255, 255, 150), width=SCALE)
    if name == "terminal":
        draw.line([(20*SCALE, 32*SCALE), (27*SCALE, 38*SCALE), (20*SCALE, 44*SCALE)], fill=accent, width=3*SCALE, joint="curve")
        draw.line((31*SCALE, 44*SCALE, 43*SCALE, 44*SCALE), fill=accent, width=3*SCALE)
    elif name == "files":
        draw.rounded_rectangle((17*SCALE, 29*SCALE, 29*SCALE, 34*SCALE), 2*SCALE, fill=accent)
        draw.rounded_rectangle((15*SCALE, 32*SCALE, 49*SCALE, 47*SCALE), 3*SCALE, fill=accent)
        draw.rounded_rectangle((18*SCALE, 35*SCALE, 46*SCALE, 44*SCALE), 2*SCALE, fill=(255, 228, 184, 255))
        draw.line((21*SCALE, 39*SCALE, 39*SCALE, 39*SCALE), fill=(191, 126, 58, 255), width=SCALE)
    elif name == "monitor":
        draw.rounded_rectangle((16*SCALE, 30*SCALE, 48*SCALE, 45*SCALE), 3*SCALE, outline=accent, width=2*SCALE)
        draw.line((25*SCALE, 49*SCALE, 39*SCALE, 49*SCALE), fill=accent, width=2*SCALE)
        draw.line((32*SCALE, 45*SCALE, 32*SCALE, 49*SCALE), fill=accent, width=2*SCALE)
        draw.line([(19*SCALE, 39*SCALE), (24*SCALE, 39*SCALE), (28*SCALE, 34*SCALE), (33*SCALE, 42*SCALE), (37*SCALE, 37*SCALE), (44*SCALE, 37*SCALE)], fill=accent, width=2*SCALE, joint="curve")
    elif name == "settings":
        draw.ellipse((20*SCALE, 31*SCALE, 44*SCALE, 51*SCALE), outline=accent, width=3*SCALE)
        draw.ellipse((28*SCALE, 37*SCALE, 36*SCALE, 45*SCALE), outline=accent, width=2*SCALE)
        for x1, y1, x2, y2 in ((32,28,32,33),(32,49,32,54),(16,41,21,41),(43,41,48,41),(20,30,24,34),(40,48,44,52),(20,52,24,48),(40,34,44,30)):
            draw.line((x1*SCALE,y1*SCALE,x2*SCALE,y2*SCALE), fill=accent, width=2*SCALE)
    return image.resize((SIZE, SIZE), Image.Resampling.LANCZOS)


if __name__ == "__main__":
    OUTPUT.mkdir(parents=True, exist_ok=True)
    for name, color in PALETTE.items():
        draw_icon(name, color).save(OUTPUT / f"{name}.png")
