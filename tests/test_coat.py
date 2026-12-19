from dataclasses import replace

import numpy as np

from neko_terminal.animation import Frame
from neko_terminal.appearance import PRESETS, Coat, Pattern, coat_path, load_coat, save_coat
from neko_terminal.poses import STAND
from neko_visit.cat_image import cat_sprite


def test_coat_is_local_to_cat_save(tmp_path, monkeypatch):
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))
    assert load_coat() is None
    coat = Coat(main=0x171717, pattern=Pattern.SOLID, front=50)
    save_coat(coat)
    assert load_coat() == coat
    coat_path().write_text('{"front":101}')
    assert load_coat() is None


def test_white_markings_follow_separate_body_parts_and_keep_silhouette():
    frame = Frame(STAND, STAND, "Stand", 0, 1, "Still", "")
    coat = Coat(main=0x101010, stripe=0xCA9245, pattern=Pattern.SOLID, chest=0, front=0)
    plain = np.array(cat_sprite(frame, coat=coat))
    masks = []
    for field in ("front", "rear", "chest", "tip"):
        marked = np.array(cat_sprite(frame, coat=replace(coat, **{field: 60})))
        assert np.array_equal(marked[:, :, 3], plain[:, :, 3])
        changed = (marked != plain).any(axis=2)
        assert changed.any()
        assert all(not (changed & other).any() for other in masks)
        masks.append(changed)
    striped = np.array(cat_sprite(frame, coat=replace(coat, pattern=Pattern.TABBY)))
    assert (striped != plain).any()


def test_legacy_coat_preserves_pattern(tmp_path, monkeypatch):
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))
    for flag, pattern in (("false", Pattern.SOLID), ("true", Pattern.TABBY)):
        coat_path().write_text('{"main":123,"stripes":' + flag + "}")
        assert load_coat() == Coat(main=123, pattern=pattern)


def test_patterns_change_markings_with_the_same_colors():
    frame = Frame(STAND, STAND, "Stand", 0, 1, "Still", "")
    shapes = set()
    for pattern in Pattern:
        coat = Coat(main=0xEEEEEE, stripe=0x141414, pattern=pattern, chest=0, front=0)
        shapes.add(cat_sprite(frame, coat=coat).tobytes())
    assert len(shapes) == len(Pattern)


def test_editor_customizes_template_and_commits_only_on_apply(tmp_path, monkeypatch):
    import pytest

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))
    pytest.importorskip("PySide6.QtWidgets", exc_type=ImportError)
    from PySide6.QtGui import QColor
    from PySide6.QtWidgets import QApplication, QColorDialog

    from neko_visit.coat_editor import CoatEditor

    app = QApplication.instance() or QApplication([])
    editor = CoatEditor(None, None)
    editor.show()
    app.processEvents()
    editor.presets.setCurrentText("黑貓白襪")
    assert editor.coat == PRESETS["黑貓白襪"]
    assert not editor.colors["stripe"].isEnabled()
    editor.pattern.setCurrentIndex(editor.pattern.findData(int(Pattern.SPOTS)))
    assert editor.colors["stripe"].isEnabled()
    monkeypatch.setattr(QColorDialog, "getColor", lambda *_: QColor("#95571c"))
    editor.colors["stripe"].click()
    editor.markings["front"].setValue(87)
    assert editor.coat == replace(PRESETS["黑貓白襪"], pattern=Pattern.SPOTS, stripe=0x95571C, front=87)
    assert editor.presets.currentText() == "自訂"
    assert load_coat() is None
    editor.apply_coat()
    reopened = CoatEditor(None, load_coat())
    assert reopened.coat == editor.coat
    reopened.presets.setCurrentText("暹羅重點色")
    reopened.reject()
    assert load_coat() == editor.coat


def test_home_appearance_button_opens_editor_and_applies_coat(tmp_path, monkeypatch):
    from neko_visit import desktop
    from neko_visit.coat_editor import CoatEditor

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))

    def choose_coat(editor):
        editor.presets.setCurrentText("黑貓白襪")
        editor.apply_coat()
        return editor.result()

    monkeypatch.setattr(CoatEditor, "exec", choose_coat)
    app = desktop.QApplication.instance() or desktop.QApplication([])
    window = desktop.VisitWindow()
    try:
        home = window.tabs.widget(0)
        button = next(button for button in home.findChildren(desktop.QPushButton) if button.text() == "自訂外觀")
        button.click()
        assert window.coat == load_coat() == PRESETS["黑貓白襪"]
        assert home.findChild(desktop.QWidget, "catStage") is None
    finally:
        window.close()
        app.processEvents()
