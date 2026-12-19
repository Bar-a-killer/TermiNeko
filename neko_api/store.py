"""讀寫 state.json（原子寫入 + 檔案鎖）。API 和 neko-core 都經過這裡。"""

from __future__ import annotations

import json
import math
import os
import time
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

from .file_lock import exclusive_file_lock
from .model import Cat


def default_path() -> Path:
    """NEKO_STATE，不然就是 ~/neko/state.json。"""
    p = os.environ.get("NEKO_STATE")
    if p:
        return Path(p)
    return Path.home() / "neko" / "state.json"


class StateReadError(ValueError):
    """現有存檔無法讀取。"""


class Store:
    def __init__(self, path: Path | str | None = None):
        self.path = Path(path) if path else default_path()

    def load(self, now: float | None = None) -> Cat:
        cat, _ = self._load(now)
        return cat

    def _load(self, now: float | None) -> tuple[Cat, bool]:
        """回傳貓，以及是否需要保存首次領養或舊存檔的時間基準。"""
        try:
            d = json.loads(self.path.read_text(encoding="utf-8"))
            w = d.get("w") if isinstance(d, dict) else None
            if type(w) not in (int, float) or not math.isfinite(w) or w <= 0:
                raise ValueError("缺少有效體重")
            cat = Cat.from_dict(d, now)
            needs_save = any(
                not isinstance(d.get(key), (float, int)) or not math.isfinite(d[key]) for key in ("born", "t")
            )
            return cat, needs_save or (cat.dead and d.get("dead") is not True)
        except FileNotFoundError:
            return Cat.new(now=now), True
        except (OSError, ValueError, TypeError, OverflowError) as exc:
            raise StateReadError(f"無法讀取貓咪存檔 {self.path}：{exc}") from exc

    def save(self, cat: Cat) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".json.tmp")
        tmp.write_text(json.dumps(cat.to_dict(), ensure_ascii=False, indent=2), encoding="utf-8")
        os.replace(tmp, self.path)  # 原子替換，讀的人不會看到寫一半的檔案
        cat.log = cat.log[-60:]

    @contextmanager
    def edit(self, now: float | None = None, *, read_only: bool = False) -> Iterator[Cat]:
        """讀出貓並算到現在。首次領養、轉換舊檔或死亡時，查詢也會存檔。"""
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with exclusive_file_lock(self.path.with_suffix(".lock")):
            n = time.time() if now is None else now
            cat, needs_save = self._load(n)
            was_dead = cat.dead
            cat.tick(n)
            # 碗裡有剩（舊版存檔），牠在你不在的時候吃掉了
            meal = cat.finish_bowl(n)
            if cat.dead and (not was_dead or needs_save):
                # 即使接下來的操作被拒絕，也要先保存死亡。
                self.save(cat)
                needs_save = False
                meal = None
            yield cat
            if not read_only or needs_save or meal is not None:
                self.save(cat)
