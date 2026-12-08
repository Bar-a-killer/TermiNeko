"""Windows desktop boundaries that can be checked without a Windows display."""

from __future__ import annotations

import runpy
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

from neko_api import file_lock
from neko_visit import desktop_platform


def test_packaged_startup_writes_diagnostic_log(tmp_path, monkeypatch):
    def fail():
        raise RuntimeError("packaged import failed")

    monkeypatch.setitem(sys.modules, "neko_visit.desktop", SimpleNamespace(main=fail))
    monkeypatch.setenv("TEMINEKO_STARTUP_ERROR_LOG", str(tmp_path / "startup-error.log"))
    entry = Path(__file__).resolve().parents[1] / "packaging" / "windows_entry.py"

    with pytest.raises(RuntimeError, match="packaged import failed"):
        runpy.run_path(str(entry), run_name="__main__")

    assert "RuntimeError: packaged import failed" in (tmp_path / "startup-error.log").read_text(encoding="utf-8")


def test_windows_cat_state_uses_byte_lock(tmp_path, monkeypatch):
    operations = []
    fake_msvcrt = SimpleNamespace(
        LK_LOCK=1,
        LK_UNLCK=2,
        locking=lambda fd, mode, size: operations.append((mode, size)),
    )
    monkeypatch.setitem(sys.modules, "msvcrt", fake_msvcrt)
    monkeypatch.setattr(file_lock.sys, "platform", "win32")

    path = tmp_path / "state.lock"
    with file_lock.exclusive_file_lock(path):
        assert path.exists()
    assert operations == [(1, 1), (2, 1)]


def test_windows_screen_coordinates_respect_display_scaling():
    assert desktop_platform.capture_bounds((100, 40, 400, 240), (-1920, 0), 1.5) == {
        "left": -1770,
        "top": 60,
        "width": 600,
        "height": 360,
    }


def test_desktop_is_available_on_windows_only(monkeypatch):
    monkeypatch.setattr(desktop_platform.sys, "platform", "win32")
    monkeypatch.delenv("DISPLAY", raising=False)
    assert desktop_platform.desktop_error() is None
    monkeypatch.setattr(desktop_platform.sys, "platform", "linux")
    monkeypatch.setenv("DISPLAY", ":0")
    assert desktop_platform.desktop_error() is not None


def test_windows_invite_handler_registers_for_current_user(tmp_path, monkeypatch):
    values = {}

    class Key:
        def __init__(self, path):
            self.path = path

        def __enter__(self):
            return self

        def __exit__(self, *_):
            return False

    fake_winreg = SimpleNamespace(
        HKEY_CURRENT_USER=1,
        KEY_SET_VALUE=2,
        REG_SZ=3,
        CreateKeyEx=lambda root, path, reserved, access: Key(path),
        SetValueEx=lambda key, name, reserved, kind, value: values.__setitem__((key.path, name), value),
    )
    monkeypatch.setitem(sys.modules, "winreg", fake_winreg)
    monkeypatch.setattr(desktop_platform.sys, "platform", "win32")

    executable = tmp_path / "TemiNeko Visit.exe"
    desktop_platform.register_windows_protocol(executable)

    assert values[(r"Software\Classes\temineko", "URL Protocol")] == ""
    assert values[(r"Software\Classes\temineko\shell\open\command", "")] == f'"{executable}" "%1"'


@pytest.mark.skipif(sys.platform != "win32", reason="Qt desktop imports require Windows CI")
def test_host_sees_wallpaper_warning_before_confirming(monkeypatch):
    from neko_visit import desktop

    prompts = []
    answers = iter((2, 1))
    fake_box = SimpleNamespace(
        StandardButton=SimpleNamespace(Yes=1, No=2),
        question=lambda *args: (prompts.append(args), next(answers))[1],
    )
    monkeypatch.setattr(desktop, "QMessageBox", fake_box)
    approvals = []
    declines = []
    window = SimpleNamespace(
        role="host",
        network=SimpleNamespace(confirm=lambda: approvals.append(True)),
        _end_visit=lambda: declines.append(True),
    )

    desktop.VisitWindow._on_event(window, {"type": "pending"})
    assert "桌布" in prompts[0][2]
    assert prompts[0][4] == fake_box.StandardButton.No
    assert approvals == []
    assert declines == [True]

    desktop.VisitWindow._on_event(window, {"type": "pending"})
    assert approvals == [True]


def test_rejected_invitation_can_be_retried(monkeypatch):
    from neko_visit import desktop
    from neko_visit.crypto import Invitation

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setattr(desktop.VisitWindow, "_render_local", lambda self: None)
    monkeypatch.setattr(desktop, "QSettings", lambda *_: SimpleNamespace(value={"idle_salt": "42"}.get))
    monkeypatch.setattr(desktop.NetworkRunner, "start", lambda *_: None)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        invitation = Invitation.create()
        window._start_connection(invitation, "host")
        first = window.network
        first.events.received.emit({"type": "error", "message": "邀請不存在"})
        assert first.stop_requested
        assert window.join_button.isEnabled() and window.invite_button.isEnabled()
        assert window.role is None and window.status_label.text() == "邀請不存在"

        window._start_connection(invitation, "host")
        first.events.received.emit({"type": "ended"})
        assert window.role == "host" and window.network is not first
    finally:
        window.close()
        app.processEvents()
    assert not window.render_timer.isActive()


@pytest.mark.skipif(sys.platform != "win32", reason="Qt desktop imports require Windows CI")
def test_desktop_and_preview_frame_intervals(monkeypatch):
    from neko_visit import desktop

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setattr(desktop, "QSettings", lambda *_: SimpleNamespace(value={"idle_salt": "42"}.get))
    monkeypatch.setattr(desktop.VisitWindow, "_render_local", lambda self: None)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        assert 0 < window.render_timer.interval() <= 34
        assert 0 < window.preview_timer.interval() <= 67
    finally:
        window.close()
        app.processEvents()


@pytest.mark.skipif(sys.platform != "win32", reason="Qt desktop imports require Windows CI")
def test_home_shows_terminal_status_and_keeps_it_visible_during_visits(tmp_path, monkeypatch):
    from neko_api.model import need
    from neko_api.store import Store
    from neko_visit import desktop

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    with Store().edit() as cat:
        cat.name = "橘子"
        cat.belly = 1.5 * need(cat.w)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        window.show()
        window.render_future.result(timeout=120)
        window._update_local()
        assert window.windowTitle() == "TermiNeko"
        assert window.feed_button.isVisible() and not window.service_input.isVisible()
        assert "橘子" in window.nutrition_label.text() and "150%" in window.nutrition_label.text()
        assert window.activity_label.text()
        assert not window.home_sprite.pixmap().isNull()
        window.tabs.setCurrentWidget(window.visit_page)
        assert window.service_input.isVisible() and window.nutrition_label.isVisible()
    finally:
        window.close()
        app.processEvents()
