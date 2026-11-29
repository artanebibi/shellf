"""Draws shellf's application icon (original design, decision 143; run: python3 scripts/make-app-icon.py crates/app/resources/shellf.ico) into a multi-size .ico."""
import sys
from PIL import Image, ImageDraw

S = 1024
out = sys.argv[1]

def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))

top, bottom = (58, 150, 221), (22, 78, 160)   # accent blue to deep blue
grad = Image.new('RGBA', (S, S))
gd = ImageDraw.Draw(grad)
for y in range(S):
    gd.line([(0, y), (S, y)], fill=lerp(top, bottom, y / (S - 1)) + (255,))

mask = Image.new('L', (S, S), 0)
pad = 40
ImageDraw.Draw(mask).rounded_rectangle([pad, pad, S - pad, S - pad], radius=220, fill=255)
icon = Image.new('RGBA', (S, S), (0, 0, 0, 0))
icon.paste(grad, (0, 0), mask)

d = ImageDraw.Draw(icon)
# A soft highlight band across the top.
hl = Image.new('RGBA', (S, S), (0, 0, 0, 0))
ImageDraw.Draw(hl).rounded_rectangle([pad, pad, S - pad, S // 2], radius=220, fill=(255, 255, 255, 28))
hl_mask = Image.new('L', (S, S), 0)
hl_mask.paste(mask)
icon = Image.alpha_composite(icon, Image.composite(hl, Image.new('RGBA', (S, S)), hl_mask))
d = ImageDraw.Draw(icon)

white = (255, 255, 255, 255)
w = 92
# The prompt chevron ">".
d.line([(250, 330), (470, 512), (250, 694)], fill=white, width=w, joint='curve')
for p in [(250, 330), (470, 512), (250, 694)]:
    d.ellipse([p[0] - w / 2, p[1] - w / 2, p[0] + w / 2, p[1] + w / 2], fill=white)
# The cursor underscore, in a warm accent.
d.rounded_rectangle([540, 640, 780, 640 + w], radius=w // 2, fill=(255, 196, 64, 255))

sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
icon.resize((256, 256), Image.LANCZOS).save(out, sizes=[(s, s) for s in sizes])
icon.resize((256, 256), Image.LANCZOS).save(out.replace('.ico', '.png'))
