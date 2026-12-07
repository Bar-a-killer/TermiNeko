"""Reuse the existing animation renderer for transparent desktop sprites."""

from __future__ import annotations

from dataclasses import replace

import numpy as np
from PIL import Image

from neko_terminal.animation import Frame
from neko_terminal.scene import COLORS, NONE, pixels


def desktop_frame_x(frame_x: float, idle_salt: int, world_width: int) -> float:
    """Give each desktop cat its own resting position without changing its animation."""
    offset = idle_salt % 81 - 40
    home = world_width // 2
    # Shorten the desktop stride while keeping the paw animation at its original cadence.
    return max(17, min(world_width - 17, home + offset + (frame_x - home) * 0.875))


def cat_sprite(frame: Frame, width: int = 96, height: int = 64, scale: float = 2.0) -> Image.Image:
    local_frame = replace(frame, x=width / scale / 2)
    chars = pixels(local_frame, width, height, scale)[0]
    colors = COLORS[chars]
    rgba = np.empty((*chars.shape, 4), dtype=np.uint8)
    rgba[:, :, 0] = (colors >> 16) & 255
    rgba[:, :, 1] = (colors >> 8) & 255
    rgba[:, :, 2] = colors & 255
    rgba[:, :, 3] = np.where(colors == NONE, 0, 255)
    return Image.fromarray(rgba, "RGBA")
