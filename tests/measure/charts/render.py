"""Render chart NN from specs.json to NN.png: python3 render.py 01 [02 ...] (or: all)."""
import json, sys
from PIL import Image, ImageDraw
specs = json.load(open("specs.json"))
ids = sorted(specs) if sys.argv[1:] == ["all"] else sys.argv[1:]
for i in ids:
    s = specs[i]
    dark = s.get("background") == "dark"
    img = Image.new("RGB", (640, 400), (30, 30, 40) if dark else (255, 255, 255))
    d = ImageDraw.Draw(img)
    d.text((20, 12), s["title"], fill=(220, 220, 220) if dark else (20, 20, 20))
    for k, v in enumerate(s["values"]):
        x = 60 + k * 90
        top = 360 - v * 3
        if s.get("bars") == "drop":
            d.rectangle([x, top, x + 50, top + 12], fill=tuple(s["color"]))
            d.line([x + 25, top + 12, x + 25, 360], fill=tuple(s["color"]), width=2)
        else:
            d.rectangle([x, top, x + 50, 360], fill=tuple(s["color"]))
    d.line([40, 360, 620, 360], fill=(128, 128, 128), width=2)
    img.save(f"{i}.png")
    print(f"rendered {i}.png")
