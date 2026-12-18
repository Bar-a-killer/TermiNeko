"""Local coat settings shared by the desktop and terminal renderers."""

import json
import os
from dataclasses import asdict, dataclass
from functools import lru_cache
from pathlib import Path
from tempfile import NamedTemporaryFile

from neko_api.store import default_path


@dataclass(frozen=True)
class Coat:
    main: int = 0xF2A250
    stripe: int = 0xCC7A2C
    stripes: bool = True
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
        if type(self.stripes) is not bool:
            raise ValueError("無效的斑紋設定")


def coat_path():
    path = default_path()
    return path.with_name(path.name + ".coat.json")


@lru_cache(maxsize=4)
def _read_coat(path: Path, modified: int):
    return Coat(**json.loads(path.read_text(encoding="utf-8")))


def load_coat():
    path = coat_path()
    try:
        return _read_coat(path, path.stat().st_mtime_ns)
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
