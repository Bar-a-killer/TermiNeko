"""Preview and customize fur templates for the desktop cat."""

from dataclasses import replace

from PySide6.QtCore import QSignalBlocker, QSize, Qt
from PySide6.QtGui import QColor, QIcon, QPixmap
from PySide6.QtWidgets import (
    QColorDialog,
    QComboBox,
    QDialog,
    QFormLayout,
    QHBoxLayout,
    QLabel,
    QMessageBox,
    QPushButton,
    QSlider,
    QVBoxLayout,
)

from neko_terminal.animation import Frame
from neko_terminal.appearance import PRESETS, Coat, Pattern, save_coat
from neko_terminal.poses import STAND

from .cat_image import cat_sprite


def preview_pixmap(coat):
    frame = Frame(STAND, STAND, "Stand", 0, 1, "Still", "")
    image = cat_sprite(frame, coat=coat)
    return QPixmap.fromImage(image.crop(image.getbbox()).toqimage())


class CoatEditor(QDialog):
    def __init__(self, parent, coat):
        super().__init__(parent)
        self.coat = coat or Coat()
        self.setWindowTitle("自訂貓咪外觀")
        layout = QVBoxLayout(self)
        columns = QHBoxLayout()
        layout.addLayout(columns)
        self.preview = QLabel()
        self.preview.setFixedSize(248, 180)
        self.preview.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.preview.setStyleSheet("background: #34313b; border-radius: 8px")
        columns.addWidget(self.preview)
        form = QFormLayout()
        columns.addLayout(form)
        self.presets = QComboBox()
        self.presets.setIconSize(QSize(54, 30))
        self.presets.addItem("自訂")
        for name, preset in PRESETS.items():
            self.presets.addItem(QIcon(preview_pixmap(preset)), name)
        self.presets.currentTextChanged.connect(self.use_preset)
        form.addRow("花色模板", self.presets)

        self.pattern = QComboBox()
        for pattern, name in (
            (Pattern.SOLID, "純色"),
            (Pattern.TABBY, "虎斑條紋"),
            (Pattern.SPOTS, "斑點"),
            (Pattern.PATCHES, "大片拼色"),
            (Pattern.POINTS, "重點色"),
        ):
            self.pattern.addItem(name, int(pattern))
        self.pattern.currentIndexChanged.connect(lambda: self.change(pattern=Pattern(self.pattern.currentData())))
        form.addRow("花紋樣式", self.pattern)
        self.colors = {}
        for field, label in (("main", "主要毛色"), ("stripe", "花紋色")):
            button = QPushButton()
            button.clicked.connect(lambda checked=False, key=field, title=label: self.pick_color(key, title))
            self.colors[field] = button
            form.addRow(label, button)

        self.markings = {}
        for field, label in (
            ("chest", "白胸範圍"),
            ("front", "前腳白襪高度"),
            ("rear", "後腳白襪高度"),
            ("tip", "白尾尖長度"),
        ):
            slider = QSlider(Qt.Orientation.Horizontal)
            slider.setRange(0, 100)
            slider.setAccessibleName(label)
            slider.valueChanged.connect(lambda value, key=field: self.change(**{key: value}))
            self.markings[field] = slider
            form.addRow(label, slider)

        buttons = QHBoxLayout()
        layout.addLayout(buttons)
        buttons.addStretch()
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        buttons.addWidget(cancel)
        apply = QPushButton("套用外觀")
        apply.clicked.connect(self.apply_coat)
        buttons.addWidget(apply)
        self.refresh()

    def use_preset(self, name):
        if name in PRESETS:
            self.coat = PRESETS[name]
        self.refresh()

    def pick_color(self, field, title):
        color = QColorDialog.getColor(QColor.fromRgb(getattr(self.coat, field)), self, title)
        if color.isValid():
            self.change(**{field: color.rgb() & 0xFFFFFF})

    def change(self, **values):
        self.coat = replace(self.coat, **values)
        self.refresh()

    def refresh(self):
        name = next((name for name, preset in PRESETS.items() if preset == self.coat), "自訂")
        with QSignalBlocker(self.presets):
            self.presets.setCurrentText(name)
        with QSignalBlocker(self.pattern):
            self.pattern.setCurrentIndex(self.pattern.findData(int(self.coat.pattern)))
        for field, slider in self.markings.items():
            with QSignalBlocker(slider):
                slider.setValue(getattr(self.coat, field))
        for field, button in self.colors.items():
            color = getattr(self.coat, field)
            swatch = QPixmap(20, 20)
            swatch.fill(QColor.fromRgb(color))
            button.setIcon(QIcon(swatch))
            button.setText(f"#{color:06X}")
        self.colors["stripe"].setEnabled(self.coat.pattern != Pattern.SOLID)
        self.preview.setPixmap(preview_pixmap(self.coat).scaled(224, 156, Qt.AspectRatioMode.KeepAspectRatio))

    def apply_coat(self):
        try:
            save_coat(self.coat)
        except OSError as exc:
            QMessageBox.warning(self, "無法儲存外觀", str(exc))
            return
        self.accept()
