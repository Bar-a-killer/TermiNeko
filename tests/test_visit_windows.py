"""Windows desktop boundaries that can be checked without a Windows display."""

from __future__ import annotations

import json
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
        _log=lambda message: None,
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
    monkeypatch.setattr(desktop.VisitWindow, "_render_local", lambda self, density, refresh: None)
    monkeypatch.setattr(
        desktop, "QSettings", lambda *_: SimpleNamespace(value={"idle_salt": "42", "desktop_cat_density": 1}.get)
    )
    monkeypatch.setattr(desktop.NetworkRunner, "start", lambda *_: None)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        invitation = Invitation.create()
        window._start_connection(invitation, "host", "wss://visit.example.org/visit")
        first = window.network
        first.events.received.emit({"type": "error", "message": "邀請不存在"})
        assert first.stop_requested
        assert window.join_button.isEnabled() and window.invite_button.isEnabled()
        assert window.role is None and window.status_label.text() == "邀請不存在"

        window._start_connection(invitation, "host", "wss://visit.example.org/visit")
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
    monkeypatch.setattr(
        desktop, "QSettings", lambda *_: SimpleNamespace(value={"idle_salt": "42", "desktop_cat_density": 1}.get)
    )
    monkeypatch.setattr(desktop.VisitWindow, "_render_local", lambda self, density, refresh: None)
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
        cat.belly = 1.4 * need(cat.w)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        window.show()
        window._update_local()
        window.render_future.result(timeout=120)
        window._update_local()
        assert window.windowTitle() == "TermiNeko"
        assert window.feed_button.isVisible() and not window.service_input.isVisible()
        assert "橘子" in window.nutrition_label.text() and "140%" in window.nutrition_label.text()
        assert window.activity_label.text()
        assert not window.home_sprite.pixmap().isNull()
        window.tabs.setCurrentWidget(window.visit_page)
        assert window.join_button.isVisible() and window.nutrition_label.isVisible()
        assert not window.service_input.isVisible()
    finally:
        window.close()
        app.processEvents()


def test_desktop_play_button_uses_shared_save_and_draws_ball(tmp_path, monkeypatch):
    from neko_api.store import Store
    from neko_visit import desktop
    from neko_visit.cat_image import PlayBall

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    pane_path = tmp_path / "pane.json"
    try:
        window.play_button.click()
        assert "抓到球" in window.status_label.text()
        with Store().edit() as cat:
            assert sum(message == "玩了球" for _, message in cat.log) == 1
            cat.belly = 0
        pane = desktop.read_pane(pane_path, desktop.WORLD_WIDTH)
        monkeypatch.setattr(desktop, "time", SimpleNamespace(time=lambda: pane.start + 0.1, monotonic=lambda: 100))
        window._update_local()
        window.render_future.result(timeout=120)
        window._update_local()
        assert isinstance(window.overlay.local_prop, PlayBall)
        assert window.overlay.local_prop.lift > 0
        assert not window.home_prop.isHidden() and not window.home_prop.pixmap().isNull()

        previous = pane_path.read_bytes()
        window.play_button.click()
        assert "先餵牠" in window.status_label.text()
        assert pane_path.read_bytes() == previous
    finally:
        window.close()
        app.processEvents()


def test_desktop_action_menu_starts_cli_animations(tmp_path, monkeypatch):
    from neko_terminal.animation import MESSAGES
    from neko_visit import desktop

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        actions = {item.text(): item for item in window.action_button.menu().actions()}
        name = desktop.request("status")["cat"]["name"]
        for label, key in (
            ("叫貓", "call"), ("跳躍", "jump"), ("哄睡", "nap"), ("喚醒", "wake"),
            ("抬頭看你", "look"), ("洗臉", "paw"), ("打瞌睡", "doze"),
        ):
            actions[label].trigger()
            assert json.loads((tmp_path / "pane.json").read_text())["act"] == key
            assert window.status_label.text() == MESSAGES[key].format(name)
    finally:
        window.close()
        app.processEvents()


def test_dead_cat_disappears_until_rebirth_button_clicked(tmp_path, monkeypatch):
    from neko_api.model import need
    from neko_api.store import Store
    from neko_visit import desktop
    from neko_visit.crypto import Invitation

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    monkeypatch.delenv("NEKO_CORE", raising=False)
    monkeypatch.setattr(
        desktop, "QSettings", lambda *_: SimpleNamespace(value={"idle_salt": "42", "desktop_cat_density": 1}.get)
    )
    monkeypatch.setattr(desktop.NetworkRunner, "start", lambda *_: None)
    with Store().edit() as cat:
        cat.belly = 1.4 * need(cat.w)

    def show_frame(window):
        if window.render_future is None:
            window._update_local()
        window.render_future.result(timeout=120)
        window._update_local()

    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        window.show()
        show_frame(window)
        assert window.home_sprite.isVisible() and window.overlay.local is not None
        window._start_connection(Invitation.create(), "owner", "wss://visit.example.org/visit")
        window._on_event({"type": "active"})
        window._on_event({"type": "ready"})
        network = window.network
        window.feed_button.click()
        assert window.home_sprite.isHidden() and window.overlay.local is None
        assert network.stop_requested and window.role is None
        show_frame(window)
        assert window.local_image is None and window.overlay.local_prop is None
        assert window.home_prop.isHidden() and "死亡" in window.nutrition_label.text()
        assert window.rebirth_button.isVisible() and not window.feed_button.isEnabled()
        assert not window.play_button.isEnabled() and not window.action_button.isEnabled()
    finally:
        window.close()
        app.processEvents()

    window = desktop.VisitWindow()
    try:
        window.show()
        show_frame(window)
        assert window.home_sprite.isHidden() and window.rebirth_button.isVisible()
        window.rebirth_button.click()
        show_frame(window)
        assert window.home_sprite.isVisible() and window.overlay.local is not None
        assert window.rebirth_button.isHidden() and window.feed_button.isEnabled()
        assert window.action_button.isEnabled()
        assert not Store().load().dead
    finally:
        window.close()
        app.processEvents()


def test_developer_mode_settings_and_private_log(tmp_path, monkeypatch):
    from neko_visit import desktop
    from neko_visit.crypto import Invitation

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    settings = desktop.QSettings(str(tmp_path / "visit.ini"), desktop.QSettings.Format.IniFormat)
    settings.setValue("service_url", "wss://visit.example.org/visit")
    monkeypatch.setattr(desktop, "QSettings", lambda *_: settings)
    monkeypatch.setattr(desktop.VisitWindow, "_render_local", lambda self, density, refresh: None)
    starts = []
    monkeypatch.setattr(desktop.NetworkRunner, "start", lambda self, *args: starts.append(args))
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        window.show()
        window.tabs.setCurrentWidget(window.visit_page)
        assert window.invite_button.isVisible() and not window.service_input.isVisible()
        assert not any(w.isVisible() for w in (window.copy_button, window.preview_label, window.share_button))
        window.invite_button.click()
        assert starts[-1][0] == "wss://visit.example.org/visit"
        assert window.end_button.isVisible() and not window.invite_button.isVisible()
        window._on_event({"type": "created"})
        assert window.copy_button.isVisible() and window.diagnostic_log.toPlainText() == ""
        assert app.clipboard().text() == starts[-1][1].link(starts[-1][0])
        window._on_event({"type": "ready"})
        assert window.preview_label.isVisible() and not window.share_button.isVisible()
        window._end_visit()
        link = Invitation.create().link("wss://friend.example.org/visit")
        monkeypatch.setattr(desktop.QInputDialog, "getText", lambda *_: (link, True))
        monkeypatch.setattr(window, "_load_wallpaper", lambda: True)
        window.join_button.click()
        assert starts[-1][0] == "wss://friend.example.org/visit" and starts[-1][2] == "host"
        window._on_event({"type": "ready"})
        assert window.share_button.isVisible() and not window.preview_label.isVisible()
        assert not window.preview.applications_shared
        window._end_visit()
        window.developer_mode.trigger()
        assert window.stun_input.isVisible() and window.diagnostic_log.isVisible()
        window.stun_input.setText("stun:test.example.org:3478")
        window.stun_input.editingFinished.emit()
        window._on_event({"type": "transport", "mode": "relay"})
        assert "中繼" in window.diagnostic_log.toPlainText()
        assert "中繼" not in window.status_label.text()
        secret = Invitation.create().code()
        window._on_event({"type": "error", "message": f"handshake failed {secret}"})
        assert "handshake failed" in window.diagnostic_log.toPlainText()
        assert secret not in window.diagnostic_log.toPlainText()
        assert "handshake" not in window.status_label.text()
    finally:
        window.close()
        app.processEvents()

    window = desktop.VisitWindow()
    try:
        assert window.developer_mode.isChecked() and window.diagnostic_log.toPlainText() == ""
        assert window.stun_input.text() == "stun:test.example.org:3478"
        window.developer_mode.trigger()
        window.tabs.setCurrentWidget(window.visit_page)
        assert not window.stun_input.isVisible()
        window.invite_button.click()
        assert starts[-1][-1] == "stun:test.example.org:3478"
    finally:
        window.close()
        app.processEvents()


def test_main_window_starts_without_render_or_visit_dependencies(tmp_path):
    import os
    import subprocess
    import textwrap

    if sys.platform != "win32":
        try:
            import PySide6.QtWidgets  # noqa: F401
        except ImportError as exc:
            pytest.skip(f"Qt offscreen runtime unavailable: {exc}")
    script = textwrap.dedent("""
        import os
        import sys
        from neko_visit import desktop

        settings = desktop.QSettings(os.path.join(os.environ["XDG_CONFIG_HOME"], "visit.ini"),
                                     desktop.QSettings.Format.IniFormat)
        desktop.QSettings = lambda *_: settings
        app = desktop.QApplication([])
        window = desktop.VisitWindow()
        window.show()
        assert window.isVisible()
        heavy = {"numba", "llvmlite", "aiortc", "av", "cryptography", "websockets", "mss"}
        assert not (loaded := heavy.intersection(sys.modules)), sorted(loaded)
        window.close()
    """)
    subprocess.run(
        [sys.executable, "-c", script],
        env={
            **os.environ,
            "QT_QPA_PLATFORM": "offscreen",
            "XDG_CONFIG_HOME": str(tmp_path),
            "NEKO_STATE": str(tmp_path / "state.json"),
        },
        check=True,
        timeout=30,
    )


def test_desktop_size_and_resolution_are_independent(tmp_path, monkeypatch):
    from neko_visit import desktop

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "state.json"))
    settings = desktop.QSettings(str(tmp_path / "visit.ini"), desktop.QSettings.Format.IniFormat)
    settings.setValue("desktop_cat_size", 300)
    monkeypatch.setattr(desktop, "QSettings", lambda *_: settings)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        slider = window.findChild(desktop.QWidgetAction).defaultWidget().findChild(desktop.QSlider)
        assert slider.value() == 300
        resolutions = window.findChild(desktop.QActionGroup)
        assert resolutions.checkedAction().data() == 2
        assert window._submit_render().result(timeout=120)[0].size == (192, 128)
        resolutions.actions()[0].trigger()
        assert slider.value() == 300
        assert window._submit_render().result(timeout=120)[0].size == (96, 64)
        for value, percent in [(1, 50), (200, 200), (201, 201), (999, 500), (200, 200)]:
            slider.setValue(value)
            assert window._submit_render().result(timeout=120)[0].size == (96, 64)
            rect = window.overlay.sprite_rect(0.5)
            assert (rect.width(), rect.height()) == (round(96 * percent / 100), round(64 * percent / 100))
            assert rect.bottom() == window.overlay.height() - 1
            assert settings.value("desktop_cat_size") == percent
        slider.setValue(50)
        resolutions.actions()[1].trigger()
        assert slider.value() == 50
        assert settings.value("desktop_cat_density") == 2
        assert window._submit_render().result(timeout=120)[0].size == (192, 128)
    finally:
        window.close()
        app.processEvents()
