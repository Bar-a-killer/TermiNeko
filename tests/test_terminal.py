"""Compatibility with recorded Rust output, existing pane files and the Claude Code wire format."""

import base64
import hashlib
import json
import shlex
import sys
from concurrent.futures import Future
from contextlib import nullcontext
from os import terminal_size

import numpy as np
import pyte
import pytest
from pyte import modes
from wcwidth import wcswidth

from neko_terminal import shell, terminal
from neko_terminal.animation import act, read_pane, state
from neko_terminal.care import StatusLine
from neko_terminal.cli import main
from neko_terminal.shell import SYNC_OFF, SYNC_ON, Display, Overlay, bar_text


@pytest.mark.parametrize(
    ("args", "digest"),
    [
        (["walk", "-1", "1", "2.3"], "02f64a1f71e5579ade1fca609a17a30541c0f57e87c651a4d1a12faf6b7fa56c"),
        (["happy", "0", "2"], "a82ee90ee9d0ee9eba26623de0bff12e4a89c058d6c7be2114d015c40e426c75"),
        (["sit", "0.4", "1.5", "0", "0.6"], "4a16151d80d73e21f2ed9791f7fa4c8c4de312aa911f64d61f793687b647b9f9"),
    ],
)
def test_reference_poses(args, digest, capsys):
    assert main(["pose", *args]) == 0
    assert hashlib.sha256(capsys.readouterr().out.encode()).hexdigest() == digest


def test_claude_raster(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    monkeypatch.setenv("NEKO_NOW", "1763370004")
    assert main(["raster", "60", "1"]) == 0
    size, caption, encoded = capsys.readouterr().out.splitlines()
    cells = base64.b64decode(encoded, validate=True)
    assert size == "60 11"
    assert "\t" in caption
    assert len(cells) == 60 * 11 * 12
    assert hashlib.sha256(cells).hexdigest() == "c0ed20e4acef9da7ef089b2af88bb39c84368d59b669b9e36ef0c57d8f2be005"


@pytest.mark.parametrize("custom_coat", [False, True])
def test_terminal_color_updates_rendering_and_resets(custom_coat, tmp_path, monkeypatch, capsys):
    from neko_terminal.appearance import Coat, save_coat

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    monkeypatch.setenv("NEKO_NOW", "1763370004")
    appearance = Coat(main=0xDAB188, stripe=0x835544)
    if custom_coat:
        save_coat(appearance)

    def frame_colors():
        assert main(["raster", "60", "1"]) == 0
        encoded = capsys.readouterr().out.splitlines()[2]
        return np.frombuffer(base64.b64decode(encoded), dtype="<u4").reshape(-1, 3)[:, 1:]

    original = frame_colors()
    coat = original == (appearance.main if custom_coat else 0xF2A250)
    assert coat.any()
    assert main(["color", "#6699cc"]) == 0
    capsys.readouterr()
    assert main(["color"]) == 0
    assert "#6699CC" in capsys.readouterr().out
    recolored = frame_colors()
    assert np.all(recolored[coat] == 0x6699CC)
    if custom_coat:
        stripes = original == appearance.stripe
        assert stripes.any()
        assert np.all(recolored[stripes] == appearance.stripe)
    assert main(["color", "invalid"]) == 1
    assert "六位" in capsys.readouterr().err
    assert np.all(frame_colors()[coat] == 0x6699CC)
    assert main(["color", "000000"]) == 0
    capsys.readouterr()
    assert np.all(frame_colors()[coat] == 0)
    assert main(["color", "reset"]) == 0
    assert ("#DAB188" if custom_coat else "預設橘色") in capsys.readouterr().out
    assert np.array_equal(frame_colors(), original)


def test_fullscreen_edit_cancel_and_reset_fur_color(tmp_path, monkeypatch):
    from neko_terminal.colors import fur_color

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    monkeypatch.setenv("NEKO_NOW", "1700000000")
    pane = tmp_path / "pane-term.json"
    output = []

    def inputs():
        assert "f毛色" in output[-1]
        yield b"f"
        assert "設定毛色" in output[-1]
        yield b"#6699cq\r"
        assert "色碼無效" in output[-1]
        assert fur_color() is None
        yield b"\x7fc\r"
        assert fur_color() == 0x6699CC
        assert "8;2;102;153;204" in output[-1]
        yield b"s"
        yield b"freset"
        assert "reset_" in output[-1]
        yield b"\x1b"
        assert "貓咪狀態" in output[-1]
        assert fur_color() == 0x6699CC
        yield b"s"
        yield b"freset\r"
        assert fur_color() is None
        assert "8;2;242;162;80" in output[-1]
        yield b"q"

    keys = inputs()
    monkeypatch.setattr(terminal.os, "get_terminal_size", lambda fd: terminal_size((40, 16)))
    monkeypatch.setattr(terminal.os, "read", lambda fd, size: next(keys))
    monkeypatch.setattr(terminal.select, "select", lambda *args: ([0], [], []))
    monkeypatch.setattr(terminal, "raw_terminal", nullcontext)
    monkeypatch.setattr(terminal, "emit", output.append)

    terminal.fullscreen("小黑", pane)
    assert not pane.exists()  # Typing action shortcuts in the prompt never starts an action.


def test_interrupt_legacy_sleep_after_resize(tmp_path, monkeypatch):
    path = tmp_path / "pane.json"
    path.write_text(json.dumps({"act": "doze", "t": 100.0, "w": 100}))
    monkeypatch.setenv("NEKO_NOW", "130")
    before = state(read_pane(path, 40), 130, 40)
    assert before.node == "Sleep"
    act("wake", 40, 1, "小黑", path)
    saved = json.loads(path.read_text())
    assert saved["from"]["p"] == before.core.array()
    assert saved["from"]["x"] == before.x
    after = state(read_pane(path, 40), 130, 40)
    assert after.pose == before.pose


def test_dead_cat_has_no_raster_or_portrait_until_rebirth(tmp_path, monkeypatch, capsys):
    from neko_api import core

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    assert core.run({"op": "feed", "grams": 500})["cat"]["dead"]
    assert main(["raster", "60"]) == 0
    assert capsys.readouterr().out == ""
    assert main(["portrait"]) == 0
    assert capsys.readouterr().out.startswith("已死亡")
    assert not core.run({"op": "rebirth"})["cat"]["dead"]
    assert main(["raster", "60"]) == 0
    assert capsys.readouterr().out.startswith("60 11\n")


def test_shell_buffers_split_sequences_and_restores_primary_screen():
    display = Display(80, 23)
    assert display.process(b"hello\x1b[") == b"hello"
    assert display.process(b"r") == b"\x1b[1;23r"
    display.process(b"\x1b[?1049h")
    assert display.alternate
    display.process("編輯".encode())
    display.process(b"\x1b[?1049l")
    assert not display.alternate
    assert display.screen.display[0].startswith("hello")
    assert not display.blank(0, 0, 5, 1)
    assert display.blank(5, 0, 40, 1)


def test_prompt_edits_leave_cat_and_bar_intact():
    display = Display(80, 23)
    cat = Overlay()
    cat.drawn = {(10, 50): (ord("▀"), 0x123456, 0)}
    # ZLE sends these in separate PTY reads, including split UTF-8 and CSI.
    parts = [
        b"neko% ",
        b"\xe8",
        b"\xb2\x93",
        b"\x08",
        b"\x1b[",
        b"K",
        b"\x1b[31m",
        b"a\x1b[0m",
        b"\x1b[11;60H\x1b[K",
        b"\x1b[1;1H\n",
    ]
    sent = bytearray()
    for part in parts:
        erase, shown = cat.forward(display, part)
        assert erase == b""
        assert cat.drawn
        assert not display.bar_erased
        sent.extend(shown)
    assert sent == b"".join(parts)


@pytest.mark.parametrize("cols", [1, 12, 24, 40, 80])
def test_feeding_message_fits_on_one_terminal_row(cols):
    text = bar_text("吃了 40 克\r\n（50 kcal）\t吃飽了", cols)
    assert all(char.isprintable() for char in text)
    assert 0 <= wcswidth(text) < cols


@pytest.mark.parametrize("key", [b"e", b"1"])
def test_fullscreen_feeding_updates_saved_belly(key, tmp_path, monkeypatch):
    from neko_api.core import run

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    before = run({"op": "status"})["cat"]
    pane = tmp_path / "pane-term.json"
    start = 1700000000
    monkeypatch.setenv("NEKO_NOW", str(start))
    output = []

    def inputs():
        yield key
        script = read_pane(pane, 80).script
        end = start + next(seg.start for seg in script.segments if seg.caption == "吃飽了")
        monkeypatch.setenv("NEKO_NOW", str(end - 0.01))
        yield key
        assert run({"op": "status"})["cat"]["fed_today_kcal"] == 0
        monkeypatch.setenv("NEKO_NOW", str(end))
        yield b"x"
        fed = run({"op": "status"})["cat"]
        assert fed["fed_today_kcal"] == 38
        assert f"肚子{round(fed['belly_pct'])}%" in output[-1]
        yield key + key
        second = read_pane(pane, 80)
        assert second.start == end < start + script.t
        monkeypatch.setenv("NEKO_NOW", str(end + second.script.marks["eat1"]))
        yield b"x"
        yield b"q"

    keys = inputs()
    monkeypatch.setattr(terminal.os, "get_terminal_size", lambda fd: terminal_size((80, 24)))
    monkeypatch.setattr(terminal.os, "read", lambda fd, size: next(keys))
    monkeypatch.setattr(terminal.select, "select", lambda *args: ([0], [], []))
    monkeypatch.setattr(terminal, "raw_terminal", nullcontext)
    monkeypatch.setattr(terminal, "emit", output.append)
    monkeypatch.setattr(terminal, "scene", lambda *args: [])

    terminal.fullscreen(before["name"], pane)

    after = run({"op": "status"})["cat"]
    assert after["belly_pct"] > before["belly_pct"]
    assert after["fed_today_kcal"] == 76
    assert json.loads(pane.read_text())["act"] == "eat"


@pytest.mark.parametrize("external_core", [False, True])
def test_fullscreen_status_toggle_during_meal(external_core, tmp_path, monkeypatch):
    from neko_api.core import run

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    if external_core:
        monkeypatch.setenv("NEKO_CORE", shlex.join([sys.executable, "-m", "neko_api.cli"]))
    else:
        monkeypatch.delenv("NEKO_CORE", raising=False)
    monkeypatch.setenv("NEKO_NOW", "1700000000")
    cat = run({"op": "status"})["cat"]
    pane = tmp_path / "pane-term.json"
    screen = pyte.Screen(40, 8)

    def inputs():
        assert "s狀態" in screen.display[-1]
        yield b"e"
        meal = read_pane(pane, 40)
        yield b"s"
        assert cat["name"] in screen.display[0]
        assert any("飢餓度    不餓" in row for row in screen.display)
        assert any(f"飢餓消耗度  {cat['hunger_rate']} / 100" in row for row in screen.display)
        assert any(f"食慾      {cat['appetite']} / 100" in row for row in screen.display)
        assert any(f"飽食度    {cat['belly_pct']:g}%" in row for row in screen.display)
        assert "s 返回動畫" in screen.display[-1]
        monkeypatch.setenv("NEKO_NOW", str(meal.start + meal.script.marks["eat1"]))
        yield b"p"
        fed = run({"op": "status"})["cat"]
        assert fed["fed_today_kcal"] == 38
        assert any(f"飽食度    {fed['belly_pct']:g}%" in row for row in screen.display)
        yield b"s"
        assert "s狀態" in screen.display[-1]
        assert not any(row.strip() for row in screen.display[:-1])
        run({"op": "feed", "grams": 500})
        yield b"s"
        assert any("已死亡，等待重生" in row for row in screen.display)
        assert not any("飢餓度" in row for row in screen.display)
        yield b"q"

    keys = inputs()
    read = terminal.os.read
    monkeypatch.setattr(terminal.os, "get_terminal_size", lambda fd: terminal_size((40, 8)))
    monkeypatch.setattr(terminal.os, "read", lambda fd, size: next(keys) if fd == 0 else read(fd, size))
    monkeypatch.setattr(terminal.select, "select", lambda *args: ([0], [], []))
    monkeypatch.setattr(terminal, "raw_terminal", nullcontext)
    monkeypatch.setattr(terminal, "emit", pyte.Stream(screen).feed)
    monkeypatch.setattr(terminal, "scene", lambda *args: [])
    terminal.fullscreen(cat["name"], pane)


@pytest.mark.parametrize(("key", "alias", "action", "gain"), [(b"p", b"2", "pet", 3), (b"b", b"3", "play", 18)])
def test_fullscreen_repeated_action_waits_for_animation(tmp_path, monkeypatch, key, alias, action, gain):
    from neko_api.core import run

    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    initial_joy = run({"op": "status"})["cat"]["joy"]
    pane = tmp_path / "pane.json"
    start = 1700000000
    monkeypatch.setenv("NEKO_NOW", str(start))

    def inputs():
        yield key
        duration = read_pane(pane, 80).script.t
        monkeypatch.setenv("NEKO_NOW", str(start + duration / 2))
        yield alias
        assert run({"op": "status"})["cat"]["joy"] == initial_joy + gain
        assert read_pane(pane, 80).start == start
        yield b"j" + alias
        assert json.loads(pane.read_text())["act"] == "jump"
        monkeypatch.setenv("NEKO_NOW", str(start + duration))
        yield alias
        assert json.loads(pane.read_text())["act"] == action
        assert run({"op": "status"})["cat"]["joy"] == min(100, initial_joy + 2 * gain)
        yield b"q"

    keys = inputs()
    monkeypatch.setattr(terminal.os, "get_terminal_size", lambda fd: terminal_size((80, 24)))
    monkeypatch.setattr(terminal.os, "read", lambda fd, size: next(keys))
    monkeypatch.setattr(terminal.select, "select", lambda *args: ([0], [], []))
    monkeypatch.setattr(terminal, "raw_terminal", nullcontext)
    monkeypatch.setattr(terminal, "emit", lambda text: None)
    monkeypatch.setattr(terminal, "scene", lambda *args: [])
    monkeypatch.setattr(terminal.StatusLine, "get", lambda self, **kwargs: "")
    terminal.fullscreen("小黑", pane)


def test_fullscreen_narrow_pane_redraw_stays_on_first_row(monkeypatch):
    screen = pyte.Screen(12, 2)
    stream = pyte.Stream(screen)
    polls = iter([([], [], []), ([0], [], [])])

    def select(*args):
        assert screen.display[0].startswith("視窗太小")
        assert not screen.display[1].strip()
        return next(polls)

    monkeypatch.setattr(terminal.os, "get_terminal_size", lambda fd: terminal_size((12, 2)))
    monkeypatch.setattr(terminal.os, "read", lambda fd, size: b"q")
    monkeypatch.setattr(terminal.select, "select", select)
    monkeypatch.setattr(terminal, "emit", stream.feed)
    monkeypatch.setattr(terminal, "raw_terminal", nullcontext)

    terminal.fullscreen("小黑", None)

    assert modes.DECAWM in screen.mode


@pytest.mark.parametrize("wrap", [False, True])
def test_status_bar_stays_on_bottom_row_and_restores_shell_mode(wrap):
    display = Display(40, 4)
    terminal = pyte.Screen(40, 5)
    stream = pyte.Stream(terminal)
    toggle = b"\x1b[?7h" if wrap else b"\x1b[?7l"
    stream.feed(display.process(toggle + b"prompt> ").decode())

    for text in ("餵食中…", "肚子49%"):
        update = display.status_bar(text, 40, 5)
        stream.feed(display.packet(b"", b"", update).decode())
        assert terminal.display[4].strip().startswith(text)
        assert terminal.display[0].strip() == "prompt>"
        assert (terminal.cursor.y, terminal.cursor.x) == (0, 8)
        assert (modes.DECAWM in terminal.mode) == wrap


def test_feeding_status_is_removed_when_terminal_grows(monkeypatch, capsys):
    terminal = pyte.Screen(40, 5)
    stream = pyte.Stream(terminal)
    pending = Future()
    sizes = iter([terminal_size((40, 5)), terminal_size((40, 7)), terminal_size((40, 7))])
    reads = iter([b"\x1d1", b""])

    def ready(*args):
        stream.feed(capsys.readouterr().out)
        if not pending.running() and not pending.done():
            pending.set_running_or_notify_cancel()
            return [0], [], []
        if not pending.done():
            assert "餵食中…" in terminal.display[4]
            terminal.resize(lines=7)
            pending.set_result(None)
            return [], [], []
        assert terminal.display[4].strip() == ""
        assert "肚子49%" in terminal.display[6]
        return [0], [], []

    monkeypatch.setattr(shell.select, "select", ready)
    monkeypatch.setattr(shell.os, "get_terminal_size", lambda fd: next(sizes))
    monkeypatch.setattr(shell.os, "read", lambda fd, size: next(reads))
    monkeypatch.setattr(shell.os, "tcgetpgrp", lambda fd: 1)
    monkeypatch.setattr(shell, "raw_terminal", nullcontext)
    monkeypatch.setattr(shell, "winsize", lambda *args: None)
    monkeypatch.setattr(shell.ThreadPoolExecutor, "submit", lambda *args: pending)
    monkeypatch.setattr(shell.StatusLine, "get", lambda self: "肚子49%")
    monkeypatch.setattr(shell.Overlay, "frame", lambda *args: "")

    shell.session(1, 10, 40, 5, "小黑", None)


def test_successful_feed_clears_old_output_after_three_seconds(monkeypatch, capsys):
    terminal = pyte.Screen(40, 5)
    stream = pyte.Stream(terminal)
    pending = Future()
    pending.set_result(None)
    ticks = iter([0.0, 1.0, 3.0, 4.0, 5.0])
    reads = iter([b"old output\r\nprompt> ", b"\x1d1", b""])
    polls = enumerate([[10], [0], [], [], [0]])

    def ready(*args):
        stream.feed(capsys.readouterr().out)
        step, ready_fds = next(polls)
        if step in (2, 3):
            assert terminal.display[0].strip() == "old output"
        elif step == 4:
            assert terminal.display[0].strip() == ""
            assert terminal.display[1].strip() == "prompt>"
            assert terminal.display[4].strip().startswith("肚子49%")
            assert (terminal.cursor.y, terminal.cursor.x) == (1, 8)
        return ready_fds, [], []

    monkeypatch.setattr(shell.time, "monotonic", lambda: next(ticks))
    monkeypatch.setattr(shell.select, "select", ready)
    monkeypatch.setattr(shell.os, "get_terminal_size", lambda fd: terminal_size((40, 5)))
    monkeypatch.setattr(shell.os, "read", lambda fd, size: next(reads))
    monkeypatch.setattr(shell.os, "tcgetpgrp", lambda fd: 1)
    monkeypatch.setattr(shell, "raw_terminal", nullcontext)
    monkeypatch.setattr(shell.ThreadPoolExecutor, "submit", lambda *args: pending)
    monkeypatch.setattr(shell.StatusLine, "get", lambda self: "肚子49%")
    monkeypatch.setattr(shell.Overlay, "frame", lambda *args: "")
    shell.session(1, 10, 40, 5, "小黑", None)


def test_shell_food_keys_have_independent_cooldowns(monkeypatch):
    keys = iter([b"\x1d1", b"\x1d1", b"\x1d2", b"\x1d1", b""])
    ticks = iter([0.0, 1.0, 2.0, 5.0, 6.0])
    foods = []

    def submit(worker, fn, food, path):
        foods.append(food)
        done = Future()
        done.set_result("完成")
        return done

    monkeypatch.setattr(shell.time, "monotonic", lambda: next(ticks))
    monkeypatch.setattr(shell.select, "select", lambda *args: ([0], [], []))
    monkeypatch.setattr(shell.os, "get_terminal_size", lambda fd: terminal_size((40, 5)))
    monkeypatch.setattr(shell.os, "read", lambda fd, size: next(keys))
    monkeypatch.setattr(shell.os, "tcgetpgrp", lambda fd: 1)
    monkeypatch.setattr(shell, "raw_terminal", nullcontext)
    monkeypatch.setattr(shell, "emit", lambda text: None)
    monkeypatch.setattr(shell.ThreadPoolExecutor, "submit", submit)
    monkeypatch.setattr(shell.StatusLine, "get", lambda self: "")
    monkeypatch.setattr(shell.Overlay, "frame", lambda *args: "")
    shell.session(1, 10, 40, 5, "小黑", None)
    assert foods == ["dry", "wet", "dry"]


def test_status_refresh_after_feeding_with_external_core(tmp_path, monkeypatch):
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    status_file = tmp_path / "status"
    status_file.write_text("肚子33%")
    core = tmp_path / "neko-core"
    core.write_text('#!/bin/sh\ncat "$NEKO_TEST_STATUS"\n')
    core.chmod(0o700)
    monkeypatch.setenv("NEKO_CORE", str(core))
    monkeypatch.setenv("NEKO_TEST_STATUS", str(status_file))
    status = StatusLine()

    assert status.get() == "肚子33%"
    status_file.write_text("肚子49%")
    status.invalidate()
    assert status.get() == "肚子49%"


@pytest.mark.parametrize(
    "output",
    [
        b"\x1b[11;51H ",  # A space overwrites a pixel on a virtually blank cell.
        b"\x1b[11;51H\x1b[K",  # Erase through the cat.
        b"\x1b[23;1H\n",  # Scroll a screen with entirely blank underlying rows.
        b"\x1b[S",  # Explicit scroll.
        b"\x1b[?1049h",  # Restore the primary surface before entering the alternate one.
    ],
)
def test_output_displacing_the_cat_restores_old_surface(output):
    display = Display(80, 23)
    cat = Overlay()
    cat.drawn = {(10, 50): (ord("▀"), 0x123456, 0)}
    erase, shown = cat.forward(display, output)
    assert b"\x1b[11;51H" in erase
    assert shown == output
    assert not cat.drawn


def test_cursor_restoration_preserves_wide_glyph_at_wrap_boundary():
    display = Display(8, 4)
    display.process("123456貓".encode())
    assert display.screen.cursor.x == 8
    display.process(display.decorate("\x1b[3;2H!").encode())
    display.process(b"a")
    assert display.screen.display[:2] == ["123456貓", "a       "]


def test_shell_and_cat_finish_one_synchronized_update():
    display = Display(80, 23)
    cat = Overlay()
    cat.drawn = {(10, 50): (ord("▀"), 0x123456, 0)}
    assert display.packet(*cat.forward(display, SYNC_ON), "") == SYNC_ON
    data = b"\x1b[2J"
    packet = display.packet(*cat.forward(display, data + SYNC_OFF), "▀")
    assert display.bar_erased
    assert packet.index(b"\x1b[11;51H") < packet.index(data) < packet.index("▀".encode())
    assert packet.count(SYNC_OFF) == 1 and packet.endswith(SYNC_OFF)
    assert display.packet(*cat.forward(display, b"a"), "") == b"a"
