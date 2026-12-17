"""ANSI output and keyboard handling for the full-screen and tmux views."""

import os
import select
import sys
import termios
import tty
from contextlib import contextmanager
from functools import lru_cache

from wcwidth import wcswidth, wcwidth

from .animation import act, fit_scale, now, read_pane, start_action, state, world_width
from .care import StatusLine, rebirth, request
from .scene import NONE, scene


@contextmanager
def raw_terminal():
    saved = termios.tcgetattr(0)
    try:
        tty.setraw(0)
        yield
    finally:
        termios.tcsetattr(0, termios.TCSADRAIN, saved)


def emit(text):
    sys.stdout.buffer.write(text.encode())
    sys.stdout.buffer.flush()


@lru_cache(maxsize=1024)
def sgr(fg, bg):
    def component(color, base):
        if color == NONE:
            return f"{base}9"
        return f"{base}8;2;{color >> 16 & 255};{color >> 8 & 255};{color & 255}"

    return f"\x1b[0;{component(fg, 3)};{component(bg, 4)}m"


def fit_text(text, cols):
    used = 0
    for i, char in enumerate(text):
        used += max(0, wcwidth(char))
        if used > cols:
            return text[:i]
    return text


def cursor(row, col):
    return f"\x1b[{row + 1};{col + 1}H"


def fullscreen(name, path):
    status = StatusLine()
    meal_started = None
    zoom = 1.0
    message, until = "", 0.0
    last_size = None
    was_dead = False
    actions = {
        c: what
        for keys, what in [("e1", "eat"), ("p2", "pet"), ("b3", "play"), ("c4", "call"), ("j5 ", "jump"), ("n6", "nap")]
        for c in keys
    }
    with raw_terminal():
        try:
            emit("\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[2J")
            while True:
                w, rows = os.get_terminal_size(0)
                out = []
                nutrition = status.get() if w >= 40 and rows >= 8 else ""
                if (w, rows) != last_size or status.dead != was_dead:
                    out.append("\x1b[0m\x1b[2J\x1b[H")
                    last_size = w, rows
                    was_dead = status.dead
                k = fit_scale(w, (rows - 1) * 2 / 30 * zoom)
                if w < 40 or rows < 8:
                    hint = fit_text("視窗太小了（至少 40×8），q 離開", max(0, w - 1))
                    out.append("\x1b[H\x1b[2K" + hint)
                elif status.dead:
                    meal_started = None
                    hint = fit_text(f"R 重生  q 離開  {nutrition}", w - 1)
                    out.append(cursor(rows - 1, 0) + "\x1b[2K" + hint)
                else:
                    width = world_width(w, k)
                    t = now()
                    pane = read_pane(path, width)
                    if meal_started is not None:
                        if pane is None or pane.start != meal_started or pane.script.bowl is None:
                            meal_started = None
                        elif t >= pane.start + pane.script.marks["eat1"]:
                            meal_started = None
                            try:
                                request("feed", "dry")
                                status.invalidate()
                                until = t
                                continue  # Refresh satiety and death state before drawing the completed meal.
                            except (OSError, ValueError) as exc:
                                message = str(exc)
                                until = t + 3
                    frame = state(pane, t, width)
                    last = None
                    for r, row in enumerate(scene(frame, w, 2 * (rows - 1), k, t)):
                        out.append(cursor(r, 0))
                        for ch, fg, bg in row.tolist():
                            if (fg, bg) != last:
                                out.append(sgr(fg, bg))
                                last = fg, bg
                            out.append(chr(ch))
                    nutrition = nutrition.replace(f" {name} ", " ", 1)
                    left = "  " + (message if t < until else f"{name} {frame.caption}  {nutrition}")
                    keys = f"e 吃飯  p 摸摸  b 丟球  c 叫牠  j 跳  n 哄睡  +/- 大小（×{k:.1f}）  q 離開 "
                    if wcswidth(left + keys) + 2 > w:
                        keys = "e吃 p摸 b球 c叫 j跳 n睡 ±大小 q離開 "
                    width = w - 1
                    keys = fit_text(keys, width)
                    left = "".join(char if char.isprintable() else " " for char in left)
                    left = fit_text(left, width - wcswidth(keys))
                    out.extend(
                        (
                            cursor(rows - 1, 0),
                            "\x1b[0;2m\x1b[2K",
                            left,
                            " " * max(0, width - wcswidth(left + keys)),
                            keys,
                            "\x1b[0m",
                        )
                    )
                emit("".join(out))
                if select.select([0], [], [], 0.033)[0]:
                    data = os.read(0, 1024)
                    if not data or data == b"\x1b" or b"\x03" in data:
                        return
                    if data.startswith(b"\x1b"):
                        continue  # Navigation keys carry an ESC prefix.
                    for ch in data.decode(errors="ignore"):
                        if ch == "q":
                            return
                        if status.dead and ch in "rR":
                            message = rebirth(path)
                            until = now() + 3
                            status.invalidate()
                        elif ch in actions and not status.dead and w >= 40 and rows >= 8:
                            if actions[ch] == "eat":
                                if meal_started is not None:
                                    continue
                                try:
                                    meal_started = start_action("eat", w, k, path)
                                    message = f"{name} 準備吃飯。"
                                except (OSError, ValueError) as exc:
                                    message = str(exc)
                            else:
                                meal_started = None
                                message = act(actions[ch], w, k, name, path)
                            until = now() + 3
                        elif ch in "+=":
                            zoom = min(4, zoom * 1.25)
                        elif ch in "-_":
                            zoom = max(0.2, zoom / 1.25)
                        elif ch == "0":
                            zoom = 1.0
        finally:
            emit("\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l")
