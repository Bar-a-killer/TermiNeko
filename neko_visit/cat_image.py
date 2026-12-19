"""Reuse the existing animation renderer for transparent desktop sprites."""

from __future__ import annotations

from dataclasses import dataclass, replace
from functools import lru_cache

import numpy as np
from PIL import Image

from neko_terminal.animation import Frame
from neko_terminal.scene import COLORS, NONE, bowl_layer, draw_ball, pixels


def desktop_frame_x(frame_x: float, idle_salt: int, world_width: int) -> float:
    """Give each desktop cat its own resting position without changing its animation."""
    offset = idle_salt % 81 - 40
    home = world_width // 2
    # Shorten the desktop stride while keeping the paw animation at its original cadence.
    return max(17, min(world_width - 17, home + offset + (frame_x - home) * 0.875))


def cat_sprite(frame: Frame, width: int = 96, height: int = 64, scale: float = 2.0) -> Image.Image:
    local_frame = replace(frame, x=width / scale / 2)
    chars = pixels(local_frame, width, height, scale)[0]
    return _rgba(chars)


def _rgba(chars):
    colors = COLORS[chars]
    rgba = np.empty((*chars.shape, 4), dtype=np.uint8)
    rgba[:, :, 0] = (colors >> 16) & 255
    rgba[:, :, 1] = (colors >> 8) & 255
    rgba[:, :, 2] = colors & 255
    rgba[:, :, 3] = np.where(colors == NONE, 0, 255)
    return Image.fromarray(rgba, "RGBA")


@dataclass(frozen=True)
class FoodBowl:
    # Eating position in normalized coordinates, plus the offset to the cat's mouth in sprite pixels.
    x: float
    offset: float
    level: float
    lift = 0

    def left(self, area_width, sprite_width=0, scale=1):
        center = self.x * (area_width - sprite_width) + sprite_width / 2
        return round(center + (self.offset - 8) * scale)

    def image(self, scale: int = 1):
        level = 1.0 if self.level > 0.66 else 0.5 if self.level > 0.33 else 0.1 if self.level > 0.02 else 0
        return _bowl_image(level, scale)


@lru_cache(maxsize=8)
def _bowl_image(level, scale):
    canvas = np.full((10 * scale, 16 * scale), 32, dtype=np.uint8)
    return _rgba(bowl_layer(canvas, 2 * scale, 0, level))


@dataclass(frozen=True)
class PlayBall:
    x: float
    lift: float  # Pixels above the ground at the default desktop zoom.

    def left(self, area_width, sprite_width=0, scale=1):
        center = self.x * (area_width - sprite_width) + sprite_width / 2
        return round(center - 4 * scale)

    def image(self, scale: int = 1):
        return _ball_image(scale)


@lru_cache(maxsize=2)
def _ball_image(scale):
    canvas = np.full((8 * scale, 8 * scale), 32, dtype=np.uint8)
    draw_ball(canvas, 2 * scale, 2, 0)
    return _rgba(canvas)
