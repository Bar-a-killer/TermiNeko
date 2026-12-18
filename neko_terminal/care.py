"""Use the shared nutrition model, or the explicitly configured neko-core."""

import json
import os
import shlex
import subprocess
import time

from neko_api.core import DEAD_LINE_PREFIX, run
from neko_api.store import default_path

from .animation import act


def request(op, *args):
    override = os.environ.get("NEKO_CORE")
    if override:
        command = [override] if os.path.isfile(override) else shlex.split(override)
        timeout = 5 if op in ("feed", "line", "status") else None
        try:
            result = subprocess.run([*command, op, *args], capture_output=True, text=True, check=False, timeout=timeout)
        except subprocess.TimeoutExpired as exc:
            message = "餵食逾時，請查看目前狀態" if op == "feed" else "讀取狀態逾時"
            raise ValueError(message) from exc
        if op == "line" and result.returncode == 0:
            return {"message": result.stdout.strip()}
        try:
            data = json.loads(result.stdout)
        except ValueError as exc:
            raise ValueError(result.stderr.strip() or "neko-core 回傳無效的資料") from exc
        if result.returncode:
            raise ValueError(data.get("error", result.stdout.strip()))
    else:
        data = run({"op": op, **({"food": args[0]} if args else {})})
    if not data.get("ok", True):
        raise ValueError(data["error"])
    return data


def name():
    try:
        return request("status")["cat"]["name"]
    except (ValueError, OSError, KeyError):
        return "TCSG12"


def feed(food, path):
    result = request("feed", food)
    if not result["cat"].get("dead"):
        act("eat", 60, 1, result["cat"]["name"], path)
    return result["message"]


def rebirth(path):
    result = request("rebirth")
    act("jump", 60, 1, result["cat"]["name"], path)
    return result["message"]


class StatusLine:
    def __init__(self):
        self.text = ""
        self.error = ""
        self.cat = {}
        self.op = None
        self.dead = False
        self.checked = -float("inf")
        self.saved = None

    def invalidate(self):
        self.checked = -float("inf")

    def get(self, *, details=False):
        op = "status" if details else "line"
        path = default_path()
        try:
            stamp = path.stat().st_mtime_ns
        except FileNotFoundError:
            stamp = None
        if op != self.op or stamp != self.saved or time.monotonic() - self.checked >= 30:
            try:
                result = request(op)
                self.cat = result.get("cat", {})
                self.text = result.get("message") or ""
                # 外部 neko-core 的 line 指令回傳純文字。
                self.dead = self.cat.get("dead", self.text.startswith(DEAD_LINE_PREFIX))
                self.error = ""
            except (ValueError, OSError) as exc:
                self.cat = {}
                self.error = self.text = str(exc)
            self.op = op
            self.saved = stamp
            self.checked = time.monotonic()
        return self.text
