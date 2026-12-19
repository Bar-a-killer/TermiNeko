"""Read and update the terminal cat's fur color."""

import re
from functools import lru_cache
from pathlib import Path
from tempfile import NamedTemporaryFile

from neko_api.store import default_path


def _color_path() -> Path:
    state = default_path()
    return state.with_name(state.name + ".fur-color")


def parse_color(value: str) -> int:
    if not re.fullmatch(r"#?[0-9a-fA-F]{6}", value):
        raise ValueError("毛色請輸入六位十六進位色碼，例如 '#6699CC'。")
    return int(value.removeprefix("#"), 16)


@lru_cache(maxsize=1)
def _read_color(path: Path, inode: int, mtime_ns: int) -> int:
    return parse_color(path.read_text(encoding="utf-8").strip())


def fur_color() -> int | None:
    path = _color_path()
    try:
        stamp = path.stat()
        return _read_color(path, stamp.st_ino, stamp.st_mtime_ns)
    except FileNotFoundError:
        return None


def set_fur_color(rgb: int | None) -> None:
    path = _color_path()
    if rgb is None:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False)
    pending = Path(tmp.name)
    try:
        with tmp:
            tmp.write(f"#{rgb:06X}\n")
        pending.replace(path)
    finally:
        pending.unlink(missing_ok=True)


def apply_fur_color(value: str) -> int | None:
    rgb = None if value == "reset" else parse_color(value)
    set_fur_color(rgb)
    return rgb
