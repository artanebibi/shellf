"""Draws shellf's application icon (original design, decision 155) into a multi-size .ico,
plus a 128 px PNG the app shows in its title bar and home screen.

The idea: a seashell ("shellf") whose spiral unwinds into a prompt chevron, in the warm
palette of the "shellf Warm" window theme: a copper spiral on warm charcoal, the chevron
and cursor in cream. Small sizes (16 to 24 px) get a simpler, bolder drawing.

Run: python3 scripts/make-app-icon.py crates/app/resources/shellf.ico assets/brand/shellf-128.png
"""
import math
import sys

from PIL import Image, ImageDraw

S = 1024
CREAM = (246, 234, 216)
AMBER = (240, 184, 102)
COPPER_IN = (244, 178, 112)
COPPER_OUT = (198, 108, 52)
BG_TOP = (52, 44, 38)
BG_BOTTOM = (26, 22, 19)


def lerp(a, b, t):
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(len(a)))


def tile(radius):
    """The rounded square with a warm charcoal gradient and a soft copper rim."""
    grad = Image.new('RGBA', (S, S))
    gd = ImageDraw.Draw(grad)
    for y in range(S):
        gd.line([(0, y), (S, y)], fill=lerp(BG_TOP, BG_BOTTOM, y / (S - 1)) + (255,))
    pad = 24
    mask = Image.new('L', (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([pad, pad, S - pad, S - pad], radius=radius, fill=255)
    icon = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    icon.paste(grad, (0, 0), mask)
    rim = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(rim).rounded_rectangle(
        [pad, pad, S - pad, S - pad], radius=radius, outline=(214, 140, 84, 120), width=10)
    return Image.alpha_composite(icon, rim)


def spiral(d, centre, r0, k, turns, w0, w1, steps=1200):
    """A tapered logarithmic spiral turning clockwise on screen, thin and light at the
    centre, broad and deep copper outside. Ends at angle 0 (the right side, heading down)."""
    cx, cy = centre
    total = turns * 2 * math.pi
    for i in range(steps + 1):
        t = i / steps
        th = t * total
        r = r0 * math.exp(k * th)
        a = th - total  # so the outer end sits at angle 0
        x, y = cx + r * math.cos(a), cy + r * math.sin(a)
        w = w0 + (w1 - w0) * t ** 0.8
        colour = lerp(COPPER_IN, COPPER_OUT, t) + (255,)
        d.ellipse([x - w / 2, y - w / 2, x + w / 2, y + w / 2], fill=colour)
    return cx + r0 * math.exp(k * total), cy


def stroke(d, points, width, colour):
    d.line(points, fill=colour, width=int(width), joint='curve')
    for p in points:
        d.ellipse([p[0] - width / 2, p[1] - width / 2, p[0] + width / 2, p[1] + width / 2],
                  fill=colour)


def tail(d, start, tip, foot, w, steps=200):
    """The spiral's end unwinding into the chevron: copper fading to cream on the way to
    the tip, cream back down to the foot."""
    for i in range(steps + 1):
        t = i / steps
        x = start[0] + (tip[0] - start[0]) * t
        y = start[1] + (tip[1] - start[1]) * t
        c = lerp(COPPER_OUT, CREAM, min(1.0, t * 1.6)) + (255,)
        d.ellipse([x - w / 2, y - w / 2, x + w / 2, y + w / 2], fill=c)
    stroke(d, [tip, foot], w, CREAM + (255,))


def draw(radius, r0, k, turns, w0, w1, arm, fill):
    """Draws the mark on its own layer, then scales it to `fill` of the tile, centred."""
    layer = Image.new('RGBA', (2 * S, 2 * S), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    ex, ey = spiral(d, (S, S), r0, k, turns, w0, w1)
    tip = (ex + arm, ey + arm)
    foot = (ex + arm * 0.05, ey + arm * 2)
    tail(d, (ex, ey), tip, foot, w1)
    mark = layer.crop(layer.getbbox())
    scale = fill * S / max(mark.size)
    mark = mark.resize((int(mark.width * scale), int(mark.height * scale)), Image.LANCZOS)
    icon = tile(radius)
    icon.alpha_composite(mark, ((S - mark.width) // 2, (S - mark.height) // 2))
    return icon


def large():
    return draw(220, 20, 0.28, 1.55, 30, 118, 170, 0.70)


def small():
    """16 to 24 px: fewer turns and heavier strokes, nothing thinner than 2 px."""
    return draw(200, 70, 0.3, 1.05, 120, 175, 190, 0.80)


def main():
    ico, png = sys.argv[1], sys.argv[2]
    big, little = large(), small()
    frames = {}
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256]:
        source = little if size <= 24 else big
        frames[size] = source.resize((size, size), Image.LANCZOS)
    frames[256].save(ico, sizes=[(s, s) for s in frames], append_images=list(frames.values()))
    big.resize((128, 128), Image.LANCZOS).save(png)
    if len(sys.argv) > 3:
        sheet = Image.new('RGBA', (16 + 24 + 32 + 48 + 256 + 60, 256), (240, 236, 228, 255))
        x = 0
        for size in [16, 24, 32, 48, 256]:
            sheet.paste(frames[size], (x, 0), frames[size])
            x += size + 12
        sheet.save(sys.argv[3])


main()
