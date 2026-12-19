"""Compose props and captions and encode the Claude Code Raster cells."""

import base64
from functools import lru_cache
from math import ceil, floor

import numpy as np

from .animation import fit_scale, now, read_pane, state, world_width
from .appearance import load_coat
from .colors import fur_color
from .poses import clamp
from .render import render

NONE = 0x01000000
PALETTE = {
    "k": 0x3A2618,
    "o": 0xF2A250,
    "s": 0xD8873A,
    "t": 0xB36A2A,
    "g": 0xE8974A,
    "V": 0xB9A690,
    "P": 0xD98494,
    "l": 0xFFC47E,
    "d": 0xCC7A2C,
    "D": 0xC27026,
    "K": 0x8F5220,
    "w": 0xFFF6EA,
    "W": 0xE0D2BF,
    "p": 0xF4A0B0,
    "n": 0xE7798C,
    "e": 0x2B1D14,
    "a": 0xA9C552,
    "m": 0x9A5440,
    "M": 0x5A2324,
    "b": 0x5B8DD9,
    "B": 0x3F6FB8,
    "c": 0xAACCF4,
    "u": 0x294C79,
    "f": 0x9A6232,
    "h": 0xD49955,
    "F": 0x8F5220,  # Food shadow, independent of the cat outline.
    "r": 0xE0483C,
    "R": 0xFF9A8A,
    "v": 0xBD3936,
    "q": 0x913032,
}
COLORS = np.full(256, NONE, dtype=np.uint32)
for char, color in PALETTE.items():
    COLORS[ord(char)] = color


@lru_cache(maxsize=16)
def coat_colors(coat, main=None):
    if coat is None and main is None:
        return COLORS
    if main is None:
        main = coat.main
    # A custom coat keeps its stripe color. The original tabby takes darker shades of the chosen fur.
    stripe = (coat.stripe, (1.17, 1, 0.74)) if coat is not None else (main, (0.93, 0.76, 0.68))
    colors = COLORS.copy()
    for chars, base, factors in (
        ("lost", main, (1.17, 1, 0.82, 0.64)),
        ("gdD", *stripe),
        ("kK", main, (0.24, 0.46)),
    ):
        for char, factor in zip(chars, factors, strict=True):
            rgb = [(base >> shift) & 255 for shift in (16, 8, 0)]
            rgb = [min(255, round(c * factor + (8 if factor > 1 else 0))) for c in rgb]
            colors[ord(char)] = rgb[0] << 16 | rgb[1] << 8 | rgb[2]
    return colors


def pixels(frame, w, h, k, coat=None):
    return render(frame.pose, w, h, k, frame.x, frame.f, frame.lift, frame.twist, coat)


def art(layer, k, x, top, rows):
    h, w = layer.shape
    for j, row in enumerate(rows):
        bottom = top - j
        y0, y1 = h - floor((bottom + 1) * k), h - floor(bottom * k)
        for i, char in enumerate(row):
            if char != ".":
                x0, x1 = floor((x + i) * k), floor((x + i + 1) * k)
                layer[max(0, y0) : max(0, min(h, y1)), max(0, x0) : max(0, min(w, x1))] = ord(char)


def draw_ball(layer, k, x, height):
    h, w = layer.shape
    diameter = max(2, floor(4 * k + 0.5))
    radius = diameter / 2
    left = floor(x * k - radius + 0.5)
    top = h - floor(height * k + 0.5) - diameter
    x0, x1 = max(0, left), min(w, left + diameter)
    y0, y1 = max(0, top), min(h, top + diameter)
    if x0 >= x1 or y0 >= y1:
        return

    # Sample the visible hemisphere at screen-pixel centers, lit from the upper left.
    rows, cols = np.ogrid[y0:y1, x0:x1]
    dx = (cols + 0.5 - left - radius) / radius
    dy = (rows + 0.5 - top - radius) / radius
    depth_sq = 1 - dx**2 - dy**2
    light = 0.65 * np.sqrt(np.maximum(depth_sq, 0)) - 0.45 * dx - 0.6 * dy
    colors = np.select([light > 0.89, light >= 0.4, light >= 0.05], [ord("R"), ord("r"), ord("v")], default=ord("q"))
    inside = depth_sq >= 0
    patch = layer[y0:y1, x0:x1]
    patch[inside] = colors[inside]


def bowl_layer(cat, k, x, level):
    layer = np.full_like(cat, 32)
    # Four sprite pixels per world unit, on the same ground line as the cat.
    scale, left = k / 4, x * 4
    art(
        layer,
        scale,
        left,
        15,
        (
            ".......BBBbbbbbbbbbbbbBBB.......",
            "....BBcccBBBBBBBBBBBBBBbbBBB....",
            "..BccBBuuuuuuuuuuuuuuuuuuBBBBB..",
            ".BcBBuuuuuuuuuuuuuuuuuuuuuuuBBB.",
            "BcBBuuuuuuuuuuuuuuuuuuuuuuuuuBBB",
            "BBuuuuuuuuuuuuuuuuuuuuuuuuuuuuBB",
        ),
    )
    if level > 0.02:
        food_top = 19 if level > 0.66 else 15 if level > 0.33 else 12
        art(
            layer,
            scale,
            left + 4,
            food_top,
            (
                ".......hhf..hfff........",
                "....hhfffffffFffF.hh....",
                "...hffffFffhhfFfffhff...",
                "..fffFhfffFffffhhfffff..",
                "..hhfffFFhfffhhfffFFhf..",
                ".hfffFfffffFffffFffhfff.",
                "fffFhffhhfFffhhfffFffffF",
                "FhhfffFFhhfffFhffFFhhfff",
                "FfffFFfFfffFFFfffFffffFF",
            ),
        )
    layer = np.where(cat != 32, cat, layer)
    art(
        layer,
        scale,
        left,
        13,
        (
            ".c............................B.",
            "ccB..........................bBB",
            "BcccBB....................BbbBBu",
            "BbbcccccccbbbbbbbbbbbbbbbbbBBBBu",
            "BbbbbbccccccccbbbbbbbbbbbbbBBBuu",
            ".BbcbbbbbbbbbbbbbbbbbbbbbbBBBuu.",
            ".BbcbbbbbbbbbbbbbbbbbbbbbbBBBuu.",
            "..BbcbbbbbbbbbbbbbbbbbbbbBBBuu..",
            "..BbcbbbbbbbbbbbbbbbbbbbBBBBuu..",
            "...BbbbbbbbbbbbbbbbbbbbBBBBuu...",
            "....BbbbbbbbbbbbbbbbbBBBBBuu....",
            ".....BBbbbbbbbbbbBBBBBBBuuu.....",
            "......uuuBBBBBBBBBBBBBuuuu......",
            "........uuuuuuuuuuuuuuuu........",
        ),
    )
    return layer


def scene(frame, w, h, k, t):
    coat = load_coat()
    try:
        main = fur_color()
    except (OSError, ValueError):
        main = None
    palette = coat_colors(coat, main)
    cat, hx, hy = pixels(frame, w, h, k, coat)
    if frame.bowl:
        bx, level = frame.bowl
        layer = bowl_layer(cat, k, floor(bx + 0.5) - 4, level)
    else:
        layer = cat
    if frame.ball:
        draw_ball(layer, k, *frame.ball)
    top, bottom = palette[layer[::2]], palette[layer[1::2]]
    cells = np.empty((h // 2, w, 3), dtype="<u4")
    cells[:, :, 0] = np.where(top != NONE, 0x2580, np.where(bottom != NONE, 0x2584, 32))
    cells[:, :, 1] = np.where(top == NONE, bottom, top)
    cells[:, :, 2] = np.where(top != NONE, bottom, NONE)
    hc, hr = floor(hx + 0.5), floor(hy / 2)
    direction = -1 if frame.f < 0 else 1

    def ki(n):
        return floor(n * k + 0.5)

    def label(x, y, string, rgb):
        if 0 <= y < h // 2:
            for i, char in enumerate(string, x):
                if 0 <= i < w and cells[y, i, 0] == 32:
                    cells[y, i] = ord(char), rgb, NONE

    if frame.node == "Sleep":
        label(hc + direction * ki(4), max(0, hr - ki(2)), ("z", "zZ", "zZz", "")[int(t * 1.3) % 4], 0x9AA7B8)
    if frame.anim == "Happy":
        for n in range(3):
            phase = int((t * 1.6 + n * 0.9) % 3)
            label(hc + direction * ki(4 + n * 3) + phase % 2, max(0, hr - phase * ki(1)), "♥", 0xF4728B)
    if frame.anim == "Meow" and int(t * 3) % 3 != 2:
        label(hc + ki(5) if direction > 0 else hc - ki(5) - 5, max(0, hr - ki(1)), "meow!", 0xE6E6E6)
    if frame.anim == "Eat" and int(t * 3) % 3 and frame.bowl:
        label(ki(frame.bowl[0]) + ki(3), int((h - 1 - 9 * k) / 2), "nom", 0xC9A26B)
    return cells


def raster(cols, k, name, path, status):
    nutrition = status.get().replace(f" {name} ", " ", 1)
    if status.dead:
        return "", False
    w = clamp(cols, 40, 400)
    k = fit_scale(w, k)
    rows = ceil(11 * k)
    width = world_width(w, k)
    t = now()
    fr = state(read_pane(path, width), t, width)
    data = base64.b64encode(scene(fr, w, rows * 2, k, t).tobytes()).decode("ascii")
    busy = fr.anim not in ("Idle", "Still", "Sleep") or fr.lift != 0 or fr.twist != 0
    return f"{w} {rows}\n{name} {fr.caption}\t{nutrition}\n{data}\n", busy


def rows_text(layer):
    return "".join(row.tobytes().decode("ascii").rstrip() + "\n" for row in layer)


def portrait(path):
    w, k = 48, 0.8
    width = world_width(w, k)
    fr = state(read_pane(path, width), now(), width)
    layer = pixels(fr, w, ceil(22 * k), k)[0]
    left = np.nonzero(layer != 32)[1].min(initial=w)
    colors = {
        c: emoji
        for chars, emoji in [
            (" ", "　"),
            ("kKdDtm", "🟫"),
            ("eM", "⬛"),
            ("wWV", "⬜"),
            ("npP", "🟥"),
            ("a", "🟩"),
            ("l", "🟨"),
        ]
        for c in chars
    }
    return "".join(
        "".join(colors.get(c, "🟧") for c in row[int(left) :]) + "\n" for row in rows_text(layer).splitlines() if row
    )
