"""Turns a picture on a plain background into a reaction: add-reaction.py IMAGE NAME"""
import re, sys
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

if len(sys.argv) != 3 or not re.fullmatch(r"[a-z0-9_-]{1,32}", sys.argv[2]):
    sys.exit(__doc__ + "\nNAME uses a-z, 0-9, - and _.")
picture = Image.open(sys.argv[1]).convert("RGBA")
flat = picture.convert("RGB")
width, height = flat.size
key = (255, 0, 255)
# Only the background reaching a corner is cleared, so white eyes and teeth stay.
for corner in ((0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)):
    if flat.getpixel(corner) != key:
        ImageDraw.floodfill(flat, corner, key, thresh=40)
kept = ImageChops.difference(flat, Image.new("RGB", flat.size, key)).convert("RGB")
kept = kept.point(lambda v: 255 if v else 0).convert("L").point(lambda v: 255 if v else 0)
picture.putalpha(ImageChops.multiply(picture.getchannel("A"), kept))
box = picture.getchannel("A").getbbox()
if box is None:
    sys.exit("Nothing is left after removing the background.")
picture = picture.crop(box)
side = max(picture.size)
square = Image.new("RGBA", (side, side), (0, 0, 0, 0))
square.paste(picture, ((side - picture.width) // 2, (side - picture.height) // 2))
target = Path(__file__).resolve().parent / "reactions" / f"{sys.argv[2]}.png"
square.resize((128, 128), Image.LANCZOS).save(target, optimize=True)
print("added", target)
