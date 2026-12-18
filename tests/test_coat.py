from dataclasses import replace

import numpy as np

from neko_terminal.animation import Frame
from neko_terminal.appearance import Coat, coat_path, load_coat, save_coat
from neko_terminal.poses import STAND
from neko_visit.cat_image import cat_sprite


def test_coat_is_local_to_cat_save(tmp_path, monkeypatch):
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))
    assert load_coat() is None
    coat = Coat(main=0x171717, stripes=False, front=50)
    save_coat(coat)
    assert load_coat() == coat
    coat_path().write_text('{"front":101}')
    assert load_coat() is None


def test_white_markings_follow_separate_body_parts_and_keep_silhouette():
    frame = Frame(STAND, STAND, "Stand", 0, 1, "Still", "")
    coat = Coat(main=0x101010, stripe=0xCA9245, stripes=False, chest=0, front=0)
    plain = np.array(cat_sprite(frame, coat=coat))
    masks = []
    for field in ("front", "rear", "chest", "tip"):
        marked = np.array(cat_sprite(frame, coat=replace(coat, **{field: 60})))
        assert np.array_equal(marked[:, :, 3], plain[:, :, 3])
        changed = (marked != plain).any(axis=2)
        assert changed.any()
        assert all(not (changed & other).any() for other in masks)
        masks.append(changed)
    striped = np.array(cat_sprite(frame, coat=replace(coat, stripes=True)))
    assert (striped != plain).any()


def test_editor_samples_visible_photo_and_commits_only_on_apply(tmp_path, monkeypatch):
    import pytest

    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.setenv("NEKO_STATE", str(tmp_path / "cat.json"))
    pytest.importorskip("PySide6.QtWidgets", exc_type=ImportError)
    from PySide6.QtCore import QPoint, Qt
    from PySide6.QtGui import QColor, QImage
    from PySide6.QtTest import QTest
    from PySide6.QtWidgets import QApplication, QFileDialog

    from neko_visit.coat_editor import CoatEditor

    app = QApplication.instance() or QApplication([])
    image = QImage(80, 160, QImage.Format.Format_RGB32)
    image.fill(QColor("#151515"))
    for y in range(80, 160):
        for x in range(80):
            image.setPixelColor(x, y, QColor("#95571c"))
    path = str(tmp_path / "cat.png")
    assert image.save(path)
    monkeypatch.setattr(QFileDialog, "getOpenFileName", lambda *_: (path, ""))
    editor = CoatEditor(None, None)
    editor.show()
    app.processEvents()
    editor.open_photo()
    QTest.mouseClick(editor.photo, Qt.MouseButton.LeftButton, pos=QPoint(12, 110))
    assert editor.coat == Coat()
    QTest.mouseClick(editor.photo, Qt.MouseButton.LeftButton, pos=QPoint(150, 50))
    QTest.mouseClick(editor.photo, Qt.MouseButton.LeftButton, pos=QPoint(150, 170))
    assert (editor.coat.main, editor.coat.stripe) == (0x151515, 0x95571C)
    editor.apply_coat()
    saved = load_coat()
    assert saved == editor.coat
    reopened = CoatEditor(None, saved)
    reopened.change(main=0xFFFFFF)
    reopened.reject()
    assert load_coat() == saved
