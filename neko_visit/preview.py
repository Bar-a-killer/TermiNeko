"""Build the owner's small view with an explicit per-visit capture switch."""

from __future__ import annotations

from collections.abc import Callable, Iterable
from dataclasses import dataclass

from PIL import Image

Capture = Callable[[tuple[int, int, int, int]], Image.Image]
Sprite = tuple[Image.Image, int, int]


@dataclass(slots=True)
class CatPositions:
    """Independent screen positions for the host's and visitor's cats."""

    local: float = 0.5
    visitor: float = 0.5

    def local_screen_x(self, screen_width: int) -> int:
        return round(self.local * screen_width)

    def visitor_screen_x(self, screen_width: int) -> int:
        return round(self.visitor * screen_width)


@dataclass(slots=True)
class PreviewReceipt:
    """Rejects frames from a sharing mode that the host has already revoked."""

    revision: int = 0
    sharing: bool = False

    def change_mode(self, revision: int, sharing: bool) -> None:
        if revision > self.revision:
            self.revision = revision
            self.sharing = sharing

    def accept_frame(self, revision: int, sharing: bool) -> bool:
        return revision == self.revision and sharing == self.sharing


class VisitPreview:
    def __init__(self, width: int = 400, height: int = 240):
        if width <= 0 or height <= 0:
            raise ValueError("小視窗尺寸必須大於零")
        self.width = width
        self.height = height
        self.applications_shared = False

    def share_applications(self) -> None:
        self.applications_shared = True

    def stop_sharing(self) -> None:
        self.applications_shared = False

    def end_visit(self) -> None:
        self.stop_sharing()

    def frame(
        self,
        wallpaper: Image.Image,
        visitor_position: tuple[int, int],
        sprites: Iterable[Sprite],
        capture: Capture,
    ) -> Image.Image:
        left = max(0, min(visitor_position[0] - self.width // 2, wallpaper.width - self.width))
        top = max(0, min(visitor_position[1] - self.height // 2, wallpaper.height - self.height))
        rect = (left, top, self.width, self.height)
        if self.applications_shared:
            # Desktop capture includes the overlay where the compositor supports it.
            image = capture(rect)
            if image.size != (self.width, self.height):
                raise ValueError("擷取畫面尺寸不正確")
            return image.convert("RGB")

        image = wallpaper.crop((left, top, left + self.width, top + self.height)).convert("RGBA")
        for sprite, x, y in sprites:
            sprite = sprite.convert("RGBA")
            image.alpha_composite(sprite, (x - left, y - top))
        return image.convert("RGB")
