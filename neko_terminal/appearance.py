"""Local coat settings shared by the desktop and terminal renderers."""

import json
import os
from dataclasses import asdict, dataclass
from enum import IntEnum
from functools import lru_cache
from pathlib import Path
from tempfile import NamedTemporaryFile

from neko_api.store import default_path


class Pattern(IntEnum):
    SOLID = 0
    TABBY = 1
    SPOTS = 2
    PATCHES = 3
    POINTS = 4


@dataclass(frozen=True)
class Coat:
    main: int = 0xF2A250
    stripe: int = 0xCC7A2C
    pattern: Pattern = Pattern.TABBY
    chest: int = 50
    front: int = 35
    rear: int = 0
    tip: int = 0

    def __post_init__(self):
        for value, limit in (
            (self.main, 0xFFFFFF),
            (self.stripe, 0xFFFFFF),
            (self.chest, 100),
            (self.front, 100),
            (self.rear, 100),
            (self.tip, 100),
        ):
            if type(value) is not int or not 0 <= value <= limit:
                raise ValueError("無效的外觀設定")
        if not isinstance(self.pattern, Pattern):
            raise ValueError("無效的斑紋設定")


PRESETS = {
    "橘虎斑": Coat(),
    "黑貓白襪": Coat(main=0x383940, pattern=Pattern.SOLID, chest=70, front=48, rear=18),
    "銀灰斑點": Coat(main=0xB4B1AC, stripe=0x4A484E, pattern=Pattern.SPOTS, chest=12, front=0),
    "黑白乳牛": Coat(main=0xEDE6DC, stripe=0x322F32, pattern=Pattern.PATCHES, chest=25, front=0),
    "暹羅重點色": Coat(main=0xDECAAE, stripe=0x59463E, pattern=Pattern.POINTS, chest=0, front=0),
}


def coat_path():
    path = default_path()
    return path.with_name(path.name + ".coat.json")


@lru_cache(maxsize=4)
def _read_coat(path: Path, modified: int, size: int, inode: int):
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("無效的外觀設定")
    if "stripes" in data:
        stripes = data.pop("stripes")
        if type(stripes) is not bool:
            raise ValueError("無效的斑紋設定")
        data.setdefault("pattern", int(stripes))
    if "pattern" in data:
        if type(data["pattern"]) is not int:
            raise ValueError("無效的花紋樣式")
        data["pattern"] = Pattern(data["pattern"])
    return Coat(**data)


def load_coat():
    path = coat_path()
    try:
        stat = path.stat()
        return _read_coat(path, stat.st_mtime_ns, stat.st_size, stat.st_ino)
    except (OSError, TypeError, ValueError):
        return None


def save_coat(coat):
    path = coat_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        name = Path(temp.name)
    try:
        name.write_text(json.dumps(asdict(coat)), encoding="utf-8")
        os.replace(name, path)
        _read_coat.cache_clear()
    finally:
        name.unlink(missing_ok=True)
