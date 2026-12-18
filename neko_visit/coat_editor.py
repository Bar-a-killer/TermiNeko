"""Sample a local photo and preview the coat on the articulated desktop cat."""

from dataclasses import replace

from PySide6.QtCore import Qt, Signal
from PySide6.QtGui import QColor, QImageReader, QPixmap
from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDialog,
    QFileDialog,
    QFormLayout,
    QHBoxLayout,
    QLabel,
    QMessageBox,
    QPushButton,
    QSlider,
    QVBoxLayout,
)

from neko_terminal.animation import Frame
from neko_terminal.appearance import Coat, save_coat
from neko_terminal.poses import STAND

from .cat_image import cat_sprite


class PhotoSample(QLabel):
    sampled = Signal(int)

    def __init__(self):
        super().__init__("先匯入照片，再點選貓咪的毛色")
        self.setFixedSize(300, 220)
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.setStyleSheet("background: #242424; color: white")
        self.photo = None

    def set_photo(self, image):
        self.photo = image.scaled(
            self.size(), Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
        )
        self.setPixmap(QPixmap.fromImage(self.photo))
        self.setCursor(Qt.CursorShape.CrossCursor)

    def mousePressEvent(self, event):
        if self.photo is None or event.button() != Qt.MouseButton.LeftButton:
            return
        area = self.style().itemPixmapRect(self.contentsRect(), self.alignment(), self.pixmap())
        point = event.position().toPoint()
        if area.contains(point):
            color = self.photo.pixelColor(point - area.topLeft())
            if color.alpha() > 0:
                self.sampled.emit(color.rgb() & 0xFFFFFF)


class CoatEditor(QDialog):
    def __init__(self, parent, coat):
        super().__init__(parent)
        self.coat = coat or Coat()
        self.setWindowTitle("從照片設定貓咪外觀")
        layout = QVBoxLayout(self)
        columns = QHBoxLayout()
        layout.addLayout(columns)
        photo_layout = QVBoxLayout()
        columns.addLayout(photo_layout)
        choose = QPushButton("匯入貓咪照片…")
        choose.clicked.connect(self.open_photo)
        photo_layout.addWidget(choose)
        self.photo = PhotoSample()
        self.photo.sampled.connect(self.sample)
        photo_layout.addWidget(self.photo)
        self.target = QComboBox()
        self.target.addItems(["主要毛色", "斑紋色"])
        photo_layout.addWidget(QLabel("點選照片以設定"))
        photo_layout.addWidget(self.target)

        model = QFormLayout()
        columns.addLayout(model)
        self.preview = QLabel()
        self.preview.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.preview.setStyleSheet("background: #292833")
        model.addRow(self.preview)
        self.stripes = QCheckBox("顯示虎斑")
        self.stripes.setChecked(self.coat.stripes)
        self.stripes.toggled.connect(lambda on: self.change(stripes=on))
        model.addRow(self.stripes)
        for field, label in (
            ("chest", "白胸範圍"),
            ("front", "前腳白襪高度"),
            ("rear", "後腳白襪高度"),
            ("tip", "白尾尖長度"),
        ):
            slider = QSlider(Qt.Orientation.Horizontal)
            slider.setRange(0, 100)
            slider.setValue(getattr(self.coat, field))
            slider.setAccessibleName(label)
            slider.valueChanged.connect(lambda value, key=field: self.change(**{key: value}))
            model.addRow(label, slider)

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

    def open_photo(self):
        path, _ = QFileDialog.getOpenFileName(self, "匯入貓咪照片", "", "照片 (*.jpg *.jpeg *.png *.bmp);;所有檔案 (*)")
        if not path:
            return
        reader = QImageReader(path)
        reader.setAutoTransform(True)
        image = reader.read()
        if image.isNull():
            QMessageBox.warning(self, "無法讀取照片", reader.errorString())
            return
        image.setDevicePixelRatio(1)
        self.photo.set_photo(image)

    def sample(self, rgb):
        if self.target.currentIndex() == 0:
            self.change(main=rgb)
            self.target.setCurrentIndex(1)
        else:
            self.change(stripe=rgb, stripes=True)
            self.stripes.setChecked(True)

    def change(self, **values):
        self.coat = replace(self.coat, **values)
        self.refresh()

    def refresh(self):
        for index, (label, color) in enumerate((("主要毛色", self.coat.main), ("斑紋色", self.coat.stripe))):
            swatch = QPixmap(18, 18)
            swatch.fill(QColor.fromRgb(color))
            self.target.setItemIcon(index, swatch)
            self.target.setItemText(index, f"{label}  #{color:06X}")
        frame = Frame(STAND, STAND, "Stand", 0, 1, "Still", "")
        image = cat_sprite(frame, coat=self.coat)
        pixmap = QPixmap.fromImage(image.toqimage())
        self.preview.setPixmap(pixmap.scaled(192, 128))

    def apply_coat(self):
        try:
            save_coat(self.coat)
        except OSError as exc:
            QMessageBox.warning(self, "無法儲存外觀", str(exc))
            return
        self.accept()
