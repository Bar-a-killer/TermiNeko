"""ANSI output and keyboard handling for the full-screen and tmux views."""

import os
import select
import sys
import termios
import tty
from contextlib import contextmanager
from functools import lru_cache

from wcwidth import wcswidth, wcwidth

from .animation import MESSAGES, fit_scale, now, read_pane, start_action, state, world_width
from .care import StatusLine, rebirth, request
from .colors import apply_fur_color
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


class FurColorPrompt:
    def __init__(self):
        self.value = ""
        self.error = ""

    def panel(self, cols, rows):
        lines = [
            "設定毛色",
            "輸入六位色碼，例如 #6699CC",
            "輸入 reset 還原原本毛色",
            f"毛色 > {self.value}_",
            self.error,
        ]
        top = (rows - len(lines) - 1) // 2
        left = max(1, (cols - 38) // 2)
        out = ["\x1b[0m\x1b[2J"]
        for i, line in enumerate(lines):
            out.extend((cursor(top + i, left), fit_text(line, cols - left - 1)))
        out.extend((cursor(rows - 1, 0), "Enter 套用  Esc 取消"))
        return "".join(out)

    def handle_key(self, ch):
        """Return True when the prompt should close."""
        if ch == "\x1b":
            return True
        if ch in "\r\n":
            try:
                apply_fur_color(self.value)
            except ValueError:
                self.error = "色碼無效，請用 0–9、A–F 共六位"
            except OSError as exc:
                self.error = f"無法儲存毛色：{exc.strerror}"
            else:
                return True
        elif ch in "\x08\x7f":
            self.value = self.value[:-1]
            self.error = ""
        elif ch.isprintable() and len(self.value) < 32:
            self.value += ch
            self.error = ""
        return False


def status_panel(status, cols, rows):
    cat = status.cat
    title = "貓咪狀態"
    if not cat:
        lines = [status.error or "無法讀取貓咪狀態"]
    else:
        title += f" · {cat['name']}"
        if cat["dead"]:
            lines = ["已死亡，等待重生"]
        else:
            hunger = {"starving": "餓壞了", "hungry": "有點餓", "full": "很飽"}.get(cat["mood"], "不餓")
            lines = [f"飢餓度    {hunger}"]
            if "hunger_rate" in cat:
                lines.append(f"飢餓消耗度  {cat['hunger_rate']} / 100")
            if "appetite" in cat:
                lines.append(f"食慾      {cat['appetite']} / 100")
        lines += [f"飽食度    {cat['belly_pct']:g}%", f"體重      {cat['weight_kg']:.2f} kg"]
        if not cat["dead"]:
            lines.append(f"心情      {cat['joy']:g} / 100")

    body = [title, "", *lines] if len(lines) + 3 <= rows else [title, *lines]
    top = (rows - 1 - len(body)) // 2
    left = max(1, (cols - 36) // 2)
    out = ["\x1b[0m\x1b[2J"]
    for row, line in enumerate(body, top):
        line = "".join(ch if ch.isprintable() else " " for ch in line)
        out.extend((cursor(row, left), fit_text(line, cols - left - 1)))
    out.extend((cursor(rows - 1, 0), "s 返回動畫  f 毛色  q 離開"))
    return "".join(out)


def fullscreen(name, path):
    status = StatusLine()
    meal_started = None
    ready_at = {}
    zoom = 1.0
    message, until = "", 0.0
    show_status = False
    color_prompt = None
    last_view = last_panel = None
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
                fits = w >= 40 and rows >= 8
                nutrition = status.get(details=show_status) if fits else ""
                k = fit_scale(w, (rows - 1) * 2 / 30 * zoom)
                width = world_width(w, k)
                t = now()
                pane = None
                if fits and not status.dead and (not show_status or meal_started is not None):
                    pane = read_pane(path, width)
                if fits and meal_started is not None:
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

                view = (w, rows, show_status, status.dead, color_prompt is not None)
                if view != last_view:
                    out.append("\x1b[0m\x1b[2J\x1b[H")
                    last_view, last_panel = view, None
                if not fits:
                    keys = "Esc 取消" if color_prompt else "q 離開"
                    hint = fit_text(f"視窗太小了（至少 40×8），{keys}", max(0, w - 1))
                    out.append("\x1b[H\x1b[2K" + hint)
                elif color_prompt or show_status:
                    panel = color_prompt.panel(w, rows) if color_prompt else status_panel(status, w, rows)
                    if panel != last_panel:
                        out.append(panel)
                        last_panel = panel
                elif status.dead:
                    hint = fit_text(f"R 重生  s 狀態  f 毛色  q 離開  {nutrition}", w - 1)
                    out.append(cursor(rows - 1, 0) + "\x1b[2K" + hint)
                else:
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
                    keys = f"s 狀態  f 毛色  e 吃飯  p 摸摸  b 丟球  c 叫牠  j 跳  n 哄睡  +/- 大小（×{k:.1f}）  q 離開"
                    if wcswidth(left + keys) + 2 > w:
                        keys = "s狀態 f毛色 q離開 e吃p摸b球c叫j跳n睡 ±大小"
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
                if out:
                    emit("".join(out))
                if select.select([0], [], [], 0.033)[0]:
                    data = os.read(0, 1024)
                    if not data or b"\x03" in data:
                        return
                    if data.startswith(b"\x1b") and data != b"\x1b":
                        continue  # Navigation keys carry an ESC prefix.
                    for ch in data.decode(errors="ignore"):
                        if color_prompt:
                            if (fits or ch == "\x1b") and color_prompt.handle_key(ch):
                                color_prompt = None
                                break
                            continue
                        if ch in "q\x1b":
                            return
                        if ch in "fF" and fits:
                            color_prompt = FurColorPrompt()
                        elif ch in "sS" and fits:
                            show_status = not show_status
                        elif show_status:
                            continue
                        elif status.dead and ch in "rR":
                            if now() < ready_at.get("rebirth", 0):
                                continue
                            message = rebirth(path)
                            until = now() + 3
                            status.invalidate()
                            ready_at["rebirth"] = now() + 5
                        elif ch in actions and not status.dead and fits:
                            what = actions[ch]
                            if now() < ready_at.get(what, 0) or (what == "eat" and meal_started is not None):
                                continue
                            try:
                                if what in ("pet", "play"):
                                    message = request(what)["message"]
                                    status.invalidate()
                                else:
                                    message = f"{name} 準備吃飯。" if what == "eat" else MESSAGES[what].format(name)
                                started = start_action(what, w, k, path)
                                pane = read_pane(path, world_width(w, k))
                                if pane is not None and pane.start == started:
                                    duration = pane.script.marks["eat1"] if what == "eat" else pane.script.t
                                    ready_at[what] = started + duration
                                meal_started = started if what == "eat" else None
                            except (OSError, ValueError) as exc:
                                message = str(exc)
                            until = now() + 3
                        elif ch in "+=":
                            zoom = min(4, zoom * 1.25)
                        elif ch in "-_":
                            zoom = max(0.2, zoom / 1.25)
                        elif ch == "0":
                            zoom = 1.0
        finally:
            emit("\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l")
