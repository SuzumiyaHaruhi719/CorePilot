"""Pack the rendered app icon (assets/blender/model_logo.py -- icon) into icons/icon.ico.

    python branding/make_icon.py            preview only: branding/app-icon-1024.png and a size sheet
    python branding/make_icon.py --install  also replace icons/icon.ico, icons/32x32.png and 128x128.png
                                            (the icon it replaces is kept once as icons/icon-prev.ico)
The exe icon (crates/corepilot-ui/build.rs) and the tray icon (corepilot-core runtime.rs) both embed
icons/icon.ico, so a new one shows after the next build.
"""
import os
import shutil
import sys

from PIL import Image, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, ".tmp", "blender", "previews", "logo3d_icon.png")
ICONS = os.path.join(ROOT, "icons")
SIZES = [256, 128, 64, 48, 32, 24, 16]


def master() -> Image.Image:
    """The render cut to its alpha bounds and centred on a square with a 4 % margin."""
    im = Image.open(SRC).convert("RGBA")
    im = im.crop(im.getchannel("A").point(lambda a: 255 if a > 8 else 0).getbbox())
    side = round(max(im.size) / 0.92)
    out = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    out.alpha_composite(im, ((side - im.width) // 2, (side - im.height) // 2))
    return out.resize((1024, 1024), Image.LANCZOS)


def at(im: Image.Image, size: int) -> Image.Image:
    small = im.resize((size, size), Image.LANCZOS)
    # A downscaled render goes soft: the small sizes get their edges back.
    return small.filter(ImageFilter.UnsharpMask(radius=0.6, percent=70 if size <= 48 else 30, threshold=0))


def sheet(frames) -> Image.Image:
    """Every size at 1:1 on the dark and on the light taskbar colour, to judge them by eye."""
    w = sum(f.width for f in frames) + 16 * (len(frames) + 1)
    out = Image.new("RGB", (w, 2 * 288), "#1C1C1C")
    out.paste(Image.new("RGB", (w, 288), "#F3F3F3"), (0, 288))
    for row in (0, 1):
        x = 16
        for f in frames:
            out.paste(f, (x, row * 288 + (288 - f.height) // 2), f)
            x += f.width + 16
    return out


if __name__ == "__main__":
    big = master()
    frames = [at(big, s) for s in SIZES]
    big.save(os.path.join(ROOT, "branding", "app-icon-1024.png"))
    sheet(frames).save(os.path.join(ROOT, "branding", "app-icon-sizes.png"))
    if "--install" in sys.argv:
        prev = os.path.join(ICONS, "icon-prev.ico")
        if not os.path.exists(prev):
            shutil.copyfile(os.path.join(ICONS, "icon.ico"), prev)
        # BMP frames, not PNG: the resource compiler that embeds the icon in the exe refuses
        # PNG-compressed frames below 256 px.
        frames[0].save(os.path.join(ICONS, "icon.ico"), format="ICO", sizes=[(s, s) for s in SIZES],
                       append_images=frames[1:], bitmap_format="bmp")
        at(big, 32).save(os.path.join(ICONS, "32x32.png"))
        at(big, 128).save(os.path.join(ICONS, "128x128.png"))
        print("installed icons/icon.ico")
    print("sizes", SIZES)
