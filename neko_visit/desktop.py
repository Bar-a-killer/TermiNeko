"""Windows desktop companion for remote cat visits."""

from __future__ import annotations

import asyncio
import base64
import hashlib
import io
import math
import os
import re
import secrets
import sys
import threading
import time
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path
from typing import TYPE_CHECKING

from PIL import Image
from PySide6.QtCore import QLockFile, QObject, QRect, QSettings, Qt, QTimer, Signal
from PySide6.QtGui import QActionGroup, QColor, QFont, QIcon, QImage, QPainter, QPixmap
from PySide6.QtWidgets import (
    QApplication,
    QFileDialog,
    QFormLayout,
    QHBoxLayout,
    QInputDialog,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMenu,
    QMessageBox,
    QPlainTextEdit,
    QProgressBar,
    QPushButton,
    QSlider,
    QTabWidget,
    QVBoxLayout,
    QWidget,
    QWidgetAction,
)

from neko_api.store import default_path
from neko_terminal.animation import act, read_pane, state
from neko_terminal.care import StatusLine, request

from .desktop_platform import capture_bounds, desktop_error, discover_wallpaper, register_windows_protocol
from .ipc import InviteReceiver, send_to_running
from .preview import CatPositions, PreviewReceipt, VisitPreview

if TYPE_CHECKING:
    from .cat_image import FoodBowl, PlayBall
    from .client import VisitConnection
    from .crypto import Invitation

APP_ICON = Path(__file__).with_name("cat.ico")
WORLD_WIDTH = 160
SPRITE_WIDTH = 96
SPRITE_HEIGHT = 64
MOVEMENT_SPEED = 0.875
DESKTOP_FPS = 30
PREVIEW_FPS = 15
MIN_CAT_PERCENT = 50
MAX_CAT_PERCENT = 500


def _default_service() -> str:
    if address := os.environ.get("NEKO_VISIT_SERVICE"):
        return address
    try:
        return Path(__file__).with_name("visit-service.txt").read_text(encoding="utf-8").strip()
    except FileNotFoundError:
        return "ws://127.0.0.1:8765/visit"


def _pixmap(image: Image.Image) -> QPixmap:
    rgba = image.convert("RGBA")
    data = rgba.tobytes()
    qimage = QImage(data, rgba.width, rgba.height, rgba.width * 4, QImage.Format.Format_RGBA8888).copy()
    return QPixmap.fromImage(qimage)


def _encode_image(image: Image.Image, fmt: str, **options) -> str:
    buffer = io.BytesIO()
    image.save(buffer, format=fmt, **options)
    return base64.b64encode(buffer.getvalue()).decode("ascii")


def _decode_image(encoded: str, max_width: int, max_height: int) -> Image.Image:
    raw = base64.b64decode(encoded, validate=True)
    if len(raw) > 1_500_000:
        raise ValueError("畫面資料過大")
    with Image.open(io.BytesIO(raw)) as image:
        if image.width > max_width or image.height > max_height:
            raise ValueError("畫面尺寸過大")
        image.load()
        return image.convert("RGBA")


class NetworkEvents(QObject):
    received = Signal(object)


class NetworkRunner:
    """Keeps the asyncio visit client off the Qt GUI thread."""

    def __init__(self, events: NetworkEvents):
        self.events = events
        self.loop: asyncio.AbstractEventLoop | None = None
        self.connection: VisitConnection | None = None
        self.thread: threading.Thread | None = None
        self.stop_requested = False

    def start(self, service_url: str, invitation: Invitation, role: str, stun_url: str | None) -> None:
        if self.thread is not None and self.thread.is_alive():
            raise RuntimeError("上一場拜訪尚未結束")

        async def run() -> None:
            self.loop = asyncio.get_running_loop()
            try:
                from .client import VisitConnection

                self.connection = await VisitConnection.open(service_url, invitation, role, stun_url=stun_url)
                if self.stop_requested:
                    await self.connection.close()
                    self.events.received.emit({"type": "ended", "reason": "closed"})
                    return
                while True:
                    event = await self.connection.next_event()
                    self.events.received.emit(event)
                    if event["type"] == "ended":
                        break
            except Exception as exc:
                self.events.received.emit({"type": "error", "message": str(exc)})
                self.events.received.emit({"type": "ended", "reason": "error"})
            finally:
                if self.connection is not None:
                    await self.connection.close()
                self.connection = None
                self.loop = None

        self.thread = threading.Thread(target=lambda: asyncio.run(run()), daemon=True)
        self.thread.start()

    def _schedule(self, coroutine) -> Future | None:
        if self.loop is not None:
            try:
                return asyncio.run_coroutine_threadsafe(coroutine, self.loop)
            except RuntimeError:
                coroutine.close()
        else:
            coroutine.close()
        return None

    def confirm(self) -> None:
        if self.connection is not None:
            self._schedule(self.connection.confirm())

    def send(self, message: dict) -> Future | None:
        if self.connection is not None:
            return self._schedule(self.connection.send(message))
        return None

    def stop(self) -> None:
        self.stop_requested = True
        if self.connection is not None:
            self._schedule(self.connection.close())


class CatOverlay(QWidget):
    """A click-through desktop layer with the local and visiting cats."""

    def __init__(self, geometry):
        super().__init__(
            None, Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint | Qt.WindowType.Tool
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents)
        self.setWindowFlag(Qt.WindowType.WindowTransparentForInput)
        self.setGeometry(geometry)
        self.cat_size_percent = 100
        self.local: QPixmap | None = None
        self.local_x = 0.5
        self.visitor: QPixmap | None = None
        self.visitor_x = 0.5
        self.local_prop: FoodBowl | PlayBall | None = None
        self.visitor_prop: FoodBowl | PlayBall | None = None
        self.local_away = False
        self.sharing = False

    def sprite_rect(self, x: float) -> QRect:
        width = round(SPRITE_WIDTH * self.cat_size_percent / 100)
        height = round(SPRITE_HEIGHT * self.cat_size_percent / 100)
        return QRect(round(x * self.width()) - width // 2, self.height() - height, width, height)

    def prop_rect(self, prop: FoodBowl | PlayBall) -> QRect:
        width, height = prop.image().size
        scale = self.cat_size_percent / 100
        width, height = round(width * scale), round(height * scale)
        return QRect(
            prop.left(self.width(), scale=scale), self.height() - height - round(prop.lift * scale), width, height
        )

    def update_sprite(
        self, pixmap: QPixmap, x: float, prop: FoodBowl | PlayBall | None = None, *, visitor: bool = False
    ) -> None:
        previous, previous_x = (self.visitor, self.visitor_x) if visitor else (self.local, self.local_x)
        old_prop = self.visitor_prop if visitor else self.local_prop
        if visitor:
            self.visitor_prop = prop
            self.visitor, self.visitor_x = pixmap, x
        else:
            self.local_prop = prop
            self.local, self.local_x = pixmap, x
            if self.local_away:
                return
        for changed in (old_prop, prop):
            if changed is not None:
                self.update(self.prop_rect(changed))
        if previous is not None:
            self.update(self.sprite_rect(previous_x))
        self.update(self.sprite_rect(x))

    def paintEvent(self, event) -> None:
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, False)
        if self.local is not None and not self.local_away:
            painter.drawPixmap(self.sprite_rect(self.local_x), self.local)
        if self.visitor is not None:
            painter.drawPixmap(self.sprite_rect(self.visitor_x), self.visitor)
        for prop in (None if self.local_away else self.local_prop, self.visitor_prop):
            if prop is not None:
                painter.drawPixmap(self.prop_rect(prop), _pixmap(prop.image()))
        if self.sharing:
            painter.fillRect(8, 8, 272, 34, QColor(155, 24, 24, 230))
            painter.setPen(QColor("white"))
            painter.setFont(QFont("Sans Serif", 11))
            painter.drawText(16, 30, "正在分享應用程式畫面")
        painter.end()


class LoadingWindow(QWidget):
    """Show startup progress while the desktop controls are being prepared."""

    def __init__(self):
        super().__init__(None, Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint)
        self.setWindowTitle("TermiNeko")
        self.setFixedSize(320, 120)
        self.setStyleSheet(
            "QWidget { background: #1e1b27; color: #ffebcc; }"
            "QProgressBar { background: #35303e; border: 0; border-radius: 4px; }"
            "QProgressBar::chunk { background: #f5a250; border-radius: 4px; }"
        )
        layout = QVBoxLayout(self)
        layout.setContentsMargins(28, 24, 28, 24)
        title = QLabel("TermiNeko 正在載入…")
        title.setAlignment(Qt.AlignmentFlag.AlignCenter)
        layout.addWidget(title)
        progress = QProgressBar()
        progress.setRange(0, 0)
        progress.setTextVisible(False)
        progress.setFixedHeight(8)
        layout.addWidget(progress)


class VisitWindow(QMainWindow):
    def __init__(self):
        super().__init__()
        screen = QApplication.primaryScreen()
        if screen is None:
            raise RuntimeError("找不到桌面螢幕")
        self.screen_geometry = screen.geometry()
        self.screen_scale = screen.devicePixelRatio()
        self.overlay = CatOverlay(self.screen_geometry)
        self.overlay.show()
        self.invite_receiver: InviteReceiver | None = None
        self.settings = QSettings("TemiNeko", "Visit")
        try:
            self.idle_salt = int(self.settings.value("idle_salt"))
        except (TypeError, ValueError):
            self.idle_salt = secrets.randbits(64)
            self.settings.setValue("idle_salt", str(self.idle_salt))
        self.network: NetworkRunner | None = None
        self.invitation: Invitation | None = None
        self.invite_deadline: float | None = None
        self.role: str | None = None
        self.ready = False
        self.preview = VisitPreview()
        self.preview_receipt = PreviewReceipt()
        self.share_revision = 0
        self.cat_pending: Future | None = None
        self.preview_pending: Future | None = None
        self.wallpaper: Image.Image | None = None
        self.wallpaper_override: Path | None = None
        self.local_image: Image.Image | None = None
        self.visitor_image: Image.Image | None = None
        self.positions = CatPositions()
        self.pool = ThreadPoolExecutor(max_workers=1)
        self.nutrition = StatusLine()
        self.dead = False
        self.next_nutrition_check = 0.0
        self.render_future: Future | None = None
        self._build_ui()
        self.render_timer = QTimer(self)
        self.render_timer.timeout.connect(self._update_local)
        self.render_timer.setTimerType(Qt.TimerType.PreciseTimer)
        self.render_timer.start(round(1000 / DESKTOP_FPS))
        self.preview_timer = QTimer(self)
        self.preview_timer.timeout.connect(self._send_preview)
        self.preview_timer.setTimerType(Qt.TimerType.PreciseTimer)
        self.preview_timer.start(round(1000 / PREVIEW_FPS))
        self.expiry_timer = QTimer(self)
        self.expiry_timer.timeout.connect(self._check_invite_expiry)
        self.expiry_timer.start(1000)

    def _build_ui(self) -> None:
        self.setWindowTitle("TermiNeko")
        root = QWidget()
        outer = QVBoxLayout(root)
        self.tabs = QTabWidget()
        outer.addWidget(self.tabs, 1)
        home = QWidget()
        self.tabs.addTab(home, "我的貓")
        home_layout = QVBoxLayout(home)
        self.cat_stage = QWidget()
        self.cat_stage.setObjectName("catStage")
        self.cat_stage.setStyleSheet("#catStage { background: #1e1b27; border-bottom: 3px solid #805d48; }")
        home_layout.addWidget(self.cat_stage, 1)
        self.home_sprite = QLabel(self.cat_stage)
        self.home_sprite.setFixedSize(SPRITE_WIDTH * 2, SPRITE_HEIGHT * 2)
        self.home_sprite.setScaledContents(True)
        self.home_prop = QLabel(self.cat_stage)
        self.home_prop.setScaledContents(True)
        self.home_prop.hide()
        controls = QHBoxLayout()
        self.feed_button = QPushButton("餵我的貓")
        self.feed_button.clicked.connect(lambda: self._care("feed", "eat"))
        controls.addWidget(self.feed_button)
        self.pet_button = QPushButton("摸我的貓")
        self.pet_button.clicked.connect(lambda: self._care("pet", "pet"))
        controls.addWidget(self.pet_button)
        self.play_button = QPushButton("陪貓玩球")
        self.play_button.clicked.connect(lambda: self._care("play", "play"))
        controls.addWidget(self.play_button)
        self.action_button = QPushButton("更多動作")
        menu = QMenu(self.action_button)
        for label, animation in (
            ("叫貓", "call"),
            ("跳躍", "jump"),
            ("哄睡", "nap"),
            ("喚醒", "wake"),
            ("抬頭看你", "look"),
            ("洗臉", "paw"),
            ("打瞌睡", "doze"),
        ):
            action = menu.addAction(label)
            action.triggered.connect(lambda checked=False, key=animation: self._care("status", key))
        self.action_button.setMenu(menu)
        controls.addWidget(self.action_button)
        self.rebirth_button = QPushButton("讓貓咪重生")
        self.rebirth_button.clicked.connect(lambda: self._care("rebirth", "jump"))
        self.rebirth_button.hide()
        controls.addWidget(self.rebirth_button)

        home_layout.addLayout(controls)

        self.visit_page = QWidget()
        self.tabs.addTab(self.visit_page, "拜訪")
        layout = QVBoxLayout(self.visit_page)
        layout.setContentsMargins(24, 24, 24, 24)
        layout.setSpacing(12)
        self.visit_prompt = QLabel("想讓你的貓去朋友家，還是接朋友的貓來玩？")
        self.visit_prompt.setWordWrap(True)
        layout.addWidget(self.visit_prompt)
        self.invite_button = QPushButton("邀請朋友")
        self.invite_button.clicked.connect(self._start_owner)
        layout.addWidget(self.invite_button)
        self.join_button = QPushButton("接受朋友的邀請")
        self.join_button.clicked.connect(self._ask_for_invitation)
        layout.addWidget(self.join_button)
        self.invite_link = ""
        self.copy_button = QPushButton("再複製一次邀請")
        self.copy_button.setEnabled(False)
        self.copy_button.clicked.connect(self._copy_invitation)
        layout.addWidget(self.copy_button)

        self.preview_label = QLabel("拜訪開始後，這裡會顯示貓咪周圍")
        self.preview_label.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.preview_label.setFixedSize(400, 240)
        self.preview_label.setStyleSheet("background: #242424; color: #eeeeee")
        layout.addWidget(self.preview_label, 1, Qt.AlignmentFlag.AlignCenter)

        self.wallpaper_button = QPushButton("選擇桌布")
        self.wallpaper_button.clicked.connect(self._choose_wallpaper)
        layout.addWidget(self.wallpaper_button)

        self.share_button = QPushButton("開放應用程式畫面")
        self.share_button.clicked.connect(self._toggle_sharing)
        layout.addWidget(self.share_button)
        self.end_button = QPushButton("結束拜訪")
        self.end_button.clicked.connect(self._end_visit)
        layout.addWidget(self.end_button)
        layout.addStretch()
        self._update_visit_controls()
        self.status_label = QLabel("我的貓在桌面上。")
        self.status_label.setTextFormat(Qt.TextFormat.PlainText)
        self.status_label.setWordWrap(True)
        outer.addWidget(self.status_label)
        footer = QHBoxLayout()
        self.nutrition_label = QLabel()
        self.activity_label = QLabel()
        for label in (self.nutrition_label, self.activity_label):
            label.setTextFormat(Qt.TextFormat.PlainText)
        footer.addWidget(self.nutrition_label)
        footer.addStretch()
        footer.addWidget(self.activity_label)
        outer.addLayout(footer)
        self._build_developer_page()
        self.setCentralWidget(root)
        self.resize(540, 560)

    def _build_developer_page(self) -> None:
        page = QWidget()
        index = self.tabs.addTab(page, "開發者")
        layout = QVBoxLayout(page)
        form = QFormLayout()
        self.service_input = QLineEdit(str(self.settings.value("service_url", _default_service())))
        self.stun_input = QLineEdit(str(self.settings.value("stun_url", os.environ.get("NEKO_VISIT_STUN", ""))))
        self.service_input.editingFinished.connect(
            lambda: self.settings.setValue("service_url", self.service_input.text().strip())
        )
        self.stun_input.editingFinished.connect(
            lambda: self.settings.setValue("stun_url", self.stun_input.text().strip())
        )
        form.addRow("連線服務", self.service_input)
        form.addRow("STUN（可選）", self.stun_input)
        layout.addLayout(form)

        label = QLabel("診斷紀錄")
        self.diagnostic_log = QPlainTextEdit()
        self.diagnostic_log.setReadOnly(True)
        self.diagnostic_log.setMaximumBlockCount(200)
        self.diagnostic_log.setPlaceholderText("開始拜訪後，連線事件會顯示在這裡。")
        label.setBuddy(self.diagnostic_log)
        layout.addWidget(label)
        layout.addWidget(self.diagnostic_log, 1)

        menu = self.menuBar().addMenu("設定")
        size_menu = menu.addMenu("桌面貓咪大小")
        size_control = QWidget()
        size_layout = QHBoxLayout(size_control)
        slider = QSlider(Qt.Orientation.Horizontal)
        slider.setAccessibleName("桌面貓咪大小")
        slider.setRange(MIN_CAT_PERCENT, MAX_CAT_PERCENT)
        slider.setMinimumWidth(200)
        try:
            saved_size = int(self.settings.value("desktop_cat_size", 100))
        except (TypeError, ValueError):
            saved_size = 100
        slider.setValue(saved_size)
        self.overlay.cat_size_percent = slider.value()
        percent_label = QLabel(f"{slider.value()}%")
        size_layout.addWidget(slider)
        size_layout.addWidget(percent_label)
        size_action = QWidgetAction(size_menu)
        size_action.setDefaultWidget(size_control)
        size_menu.addAction(size_action)

        def change_size(percent: int) -> None:
            self.overlay.cat_size_percent = percent
            percent_label.setText(f"{percent}%")
            self.overlay.update()
            self.settings.setValue("desktop_cat_size", percent)

        slider.valueChanged.connect(change_size)

        resolution_menu = menu.addMenu("貓咪繪製解析度")
        resolutions = QActionGroup(resolution_menu)
        stored_density = self.settings.value("desktop_cat_density")
        if stored_density is None:
            # Preserve the old automatic choice once, before the user changes the size.
            self.cat_density = 2 if slider.value() > 200 else 1
            self.settings.setValue("desktop_cat_density", self.cat_density)
        else:
            self.cat_density = 2 if str(stored_density) == "2" else 1
        for density in (1, 2):
            action = resolution_menu.addAction(f"{SPRITE_WIDTH * density} × {SPRITE_HEIGHT * density}")
            action.setCheckable(True)
            action.setData(density)
            resolutions.addAction(action)
            action.setChecked(density == self.cat_density)

        def change_resolution(action) -> None:
            self.cat_density = action.data()
            self.settings.setValue("desktop_cat_density", self.cat_density)

        resolutions.triggered.connect(change_resolution)
        menu.addAction("讓貓咪重生…", self._confirm_rebirth)
        menu.addSeparator()
        self.developer_mode = menu.addAction("開發者模式")
        self.developer_mode.setCheckable(True)
        enabled = str(self.settings.value("developer_mode", False)).lower() == "true"
        self.developer_mode.setChecked(enabled)
        self.tabs.setTabVisible(index, enabled)

        def change_mode(checked: bool) -> None:
            self.settings.setValue("developer_mode", checked)
            self.tabs.setTabVisible(index, checked)
            if checked:
                self.tabs.setCurrentWidget(page)
            else:
                self.diagnostic_log.clear()

        self.developer_mode.toggled.connect(change_mode)

    def _log(self, message: str) -> None:
        if self.developer_mode.isChecked():
            # 邀請碼包含共用密碼。即使出現在錯誤訊息內，也不要顯示。
            message = re.sub(r"[A-Za-z0-9_-]{64,}", "[已隱藏]", message)
            self.diagnostic_log.appendPlainText(f"{time.strftime('%H:%M:%S')}  {message[:500]}")

    def _show_error(self, message: str, detail: str) -> None:
        self.status_label.setText(message)
        self._log(f"{message}  {detail}".rstrip())

    def _confirm_rebirth(self) -> None:
        answer = QMessageBox.question(
            self,
            "讓貓咪重生",
            "要讓貓咪重新長大嗎？名字和紀錄會保留，體重與年齡會重新開始。",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if answer == QMessageBox.StandardButton.Yes:
            self._care("rebirth", "jump")

    def _update_visit_controls(self) -> None:
        idle = self.role is None
        hosting = self.role == "host" and self.ready
        self.visit_prompt.setVisible(idle)
        self.invite_button.setVisible(idle)
        self.join_button.setVisible(idle)
        self.copy_button.setVisible(bool(self.invite_link) and self.copy_button.isEnabled() and not self.ready)
        self.preview_label.setVisible(self.role == "owner" and self.ready)
        self.wallpaper_button.setVisible(hosting)
        self.share_button.setVisible(hosting)
        self.end_button.setVisible(not idle)
        self.end_button.setText("結束拜訪" if self.ready else "取消")

    def _copy_invitation(self) -> None:
        QApplication.clipboard().setText(self.invite_link)
        self.status_label.setText("邀請已複製，請貼到聊天訊息傳給朋友。邀請在 10 分鐘內有效。")

    def _ask_for_invitation(self) -> None:
        text, accepted = QInputDialog.getText(self, "接受朋友的邀請", "貼上朋友傳給你的邀請連結")
        if accepted and text.strip():
            self._start_host(text)

    def _wallpaper_path(self) -> Path | None:
        if self.wallpaper_override is not None and self.wallpaper_override.is_file():
            return self.wallpaper_override
        return discover_wallpaper()

    def _load_wallpaper(self) -> bool:
        path = self._wallpaper_path()
        if path is None:
            return self._choose_wallpaper()
        try:
            with Image.open(path) as source:
                self.wallpaper = source.convert("RGB").resize(
                    (self.screen_geometry.width(), self.screen_geometry.height()), Image.Resampling.LANCZOS
                )
        except (OSError, ValueError) as exc:
            self._show_error("無法讀取桌布，請選擇其他圖片。", str(exc))
            return self._choose_wallpaper()
        return True

    def _choose_wallpaper(self) -> bool:
        chosen, _ = QFileDialog.getOpenFileName(self, "選擇接待者桌布", "", "圖片 (*.png *.jpg *.jpeg *.webp)")
        if not chosen:
            return False
        self.wallpaper_override = Path(chosen)
        return self._load_wallpaper()

    def _start_connection(self, invitation: Invitation, role: str, service_url: str) -> None:
        self.invitation = invitation
        self.invite_deadline = time.monotonic() + 600 if role == "owner" else None
        self.role = role
        self.ready = False
        events = NetworkEvents()
        runner = NetworkRunner(events)
        events.received.connect(lambda event: self._on_event(event) if self.network is runner else None)
        self.network = runner
        self._log(f"開始連線（{role}）")
        self.network.start(service_url, invitation, role, self.stun_input.text().strip() or None)
        self._update_visit_controls()
        self.status_label.setText("正在連接拜訪服務...")

    def _start_owner(self) -> None:
        from .crypto import Invitation

        invitation = Invitation.create()
        address = self.service_input.text().strip()
        try:
            self.invite_link = invitation.link(address)
        except ValueError as exc:
            self._show_error("目前無法建立邀請。你仍然可以接受朋友的邀請。", str(exc))
            return
        if not self.developer_mode.isChecked() and address.startswith("ws://"):
            self._show_error("目前尚未開放建立邀請。你仍然可以接受朋友的邀請。", "尚未設定公開拜訪服務")
            return
        self._start_connection(invitation, "owner", address)

    def _start_host(self, text: str) -> None:
        from .crypto import parse_invitation

        try:
            service_url, invitation = parse_invitation(text, self.service_input.text().strip())
        except ValueError as exc:
            self._show_error("無法讀取邀請，請重新貼上朋友傳來的完整連結。", str(exc))
            return
        if not self._load_wallpaper():
            self.status_label.setText("接待前請選擇桌布；不會以螢幕截圖取代桌布。")
            return
        self.service_input.setText(service_url)
        self.settings.setValue("service_url", service_url)
        self._start_connection(invitation, "host", service_url)

    def open_invitation(self, invitation_text: str) -> None:
        self.showNormal()
        self.raise_()
        self.activateWindow()
        if not invitation_text:
            return
        self.tabs.setCurrentWidget(self.visit_page)
        if self.role is not None:
            self.status_label.setText("目前正在拜訪，請先結束這一場。")
            return
        self._start_host(invitation_text)

    def _care(self, operation: str, animation: str) -> None:
        try:
            result = request(operation)
            cat = result["cat"]
            name = cat["name"]
            dead = cat.get("dead", False)
            if dead:
                message = "貓咪已死亡。"
            else:
                message = act(
                    animation,
                    WORLD_WIDTH,
                    1,
                    name,
                    default_path().with_name("pane.json"),
                    idle_salt=self.idle_salt,
                    movement_speed=MOVEMENT_SPEED,
                )
        except ValueError as exc:
            self.status_label.setText(str(exc))
            return
        except OSError as exc:
            self._show_error("無法更新貓咪狀態，請確認存檔後再試。", str(exc))
            return
        if dead != self.dead:
            self._set_dead(dead)
            # 忽略操作前已在背景繪製的舊畫格。
            if self.render_future is not None:
                self.render_future.cancel()
            self.render_future = self._submit_render(refresh=True)
        self.status_label.setText(result.get("message") or message)

    def _set_dead(self, dead: bool) -> None:
        self.dead = dead
        self.feed_button.setEnabled(not dead)
        self.pet_button.setEnabled(not dead)
        self.action_button.setEnabled(not dead)
        self.play_button.setEnabled(not dead)
        self.invite_button.setEnabled(not dead)
        self.rebirth_button.setVisible(dead)
        self.home_sprite.setVisible(not dead)
        if dead:
            if self.role == "owner":
                self._end_visit()
            self.local_image = self.overlay.local = self.overlay.local_prop = None
            self.overlay.update()
            self.home_sprite.clear()
            self.home_prop.hide()
            self.activity_label.clear()
            self.status_label.setText("貓咪已死亡。按「讓貓咪重生」可讓牠回來。")
        else:
            self.status_label.setText("貓咪重生了！")

    def _submit_render(self, refresh: bool = False) -> Future:
        return self.pool.submit(self._render_local, self.cat_density, refresh)

    def _render_local(
        self, density: int, refresh: bool = False
    ) -> tuple[Image.Image | None, float, str, str, FoodBowl | PlayBall | None]:
        from .cat_image import FoodBowl, PlayBall, cat_sprite, desktop_frame_x

        if refresh or time.monotonic() >= self.next_nutrition_check:
            if refresh:
                self.nutrition.invalidate()
            self.nutrition.get()
            self.next_nutrition_check = time.monotonic() + 1
        if self.nutrition.dead:
            return None, 0.5, "", self.nutrition.text, None
        pane = read_pane(default_path().with_name("pane.json"), WORLD_WIDTH)
        frame = state(pane, time.time(), WORLD_WIDTH, idle_salt=self.idle_salt, movement_speed=MOVEMENT_SPEED)
        prop: FoodBowl | PlayBall | None = None
        if frame.bowl is not None:
            # Use the eating pose as the anchor on every surface, regardless of screen width.
            meal = state(pane, pane.start + pane.script.marks["eat0"], WORLD_WIDTH)
            anchor = desktop_frame_x(meal.x, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH
            prop = FoodBowl(anchor, (frame.bowl[0] - meal.x) * 2, frame.bowl[1])
        elif frame.ball is not None:
            bx, height = frame.ball
            prop = PlayBall(desktop_frame_x(bx, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH, height * 2)
        x = desktop_frame_x(frame.x, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH
        return (
            cat_sprite(frame, SPRITE_WIDTH * density, SPRITE_HEIGHT * density, scale=2 * density),
            x,
            frame.caption,
            self.nutrition.text,
            prop,
        )

    def _update_local(self) -> None:
        if self.render_future is None:
            self.render_future = self._submit_render()
            return
        if not self.render_future.done():
            return
        try:
            self.local_image, self.positions.local, caption, nutrition, prop = self.render_future.result()
        except Exception as exc:
            self._show_error("貓咪畫面暫時無法更新。", str(exc))
        else:
            dead = self.local_image is None
            if dead != self.dead:
                self._set_dead(dead)
            if self.local_image is not None:
                sprite = _pixmap(self.local_image)
                self.overlay.update_sprite(sprite, self.positions.local, prop)
            if self.local_image is not None and self.tabs.currentIndex() == 0:
                self.home_sprite.setPixmap(sprite)
                self.home_sprite.move(
                    round(self.positions.local * (self.cat_stage.width() - self.home_sprite.width())),
                    self.cat_stage.height() - self.home_sprite.height() - 3,
                )
                self.home_prop.setVisible(prop is not None)
                if prop is not None:
                    image = prop.image(scale=2)
                    self.home_prop.setPixmap(_pixmap(image))
                    self.home_prop.setGeometry(
                        prop.left(self.cat_stage.width(), self.home_sprite.width(), 2),
                        self.cat_stage.height() - image.height - round(prop.lift * 2) - 3,
                        image.width,
                        image.height,
                    )
            if self.nutrition.error:
                if self.nutrition_label.text() != "暫時無法讀取貓咪狀態":
                    self._log(self.nutrition.error)
                nutrition = "暫時無法讀取貓咪狀態"
            if self.nutrition_label.text() != nutrition:
                self.nutrition_label.setText(nutrition)
            if self.activity_label.text() != caption:
                self.activity_label.setText(caption)
            if (
                self.local_image is not None
                and self.ready
                and self.role == "owner"
                and self.network is not None
                and (self.cat_pending is None or self.cat_pending.done())
            ):
                # Older hosts draw received sprites at their native dimensions.
                wire_image = self.local_image
                if wire_image.size != (SPRITE_WIDTH, SPRITE_HEIGHT):
                    wire_image = wire_image.resize((SPRITE_WIDTH, SPRITE_HEIGHT), Image.Resampling.NEAREST)
                message = {"type": "cat", "image": _encode_image(wire_image, "PNG"), "x": self.positions.local}
                from .cat_image import FoodBowl, PlayBall

                if isinstance(prop, PlayBall):
                    message["ball"] = [prop.x, prop.lift]
                elif isinstance(prop, FoodBowl):
                    message["bowl"] = [prop.x, prop.offset, prop.level]
                self.cat_pending = self.network.send(message)
        self.render_future = self._submit_render()

    def _capture(self, rect: tuple[int, int, int, int]) -> Image.Image:
        import mss

        with mss.mss() as grabber:
            shot = grabber.grab(
                capture_bounds(
                    rect,
                    (self.screen_geometry.x(), self.screen_geometry.y()),
                    self.screen_scale,
                )
            )
            return Image.frombytes("RGB", shot.size, shot.rgb).resize((rect[2], rect[3]), Image.Resampling.LANCZOS)

    def _send_preview(self) -> None:
        if not (self.ready and self.role == "host" and self.network and self.wallpaper and self.visitor_image):
            return
        if self.preview_pending is not None and not self.preview_pending.done():
            return
        visitor_rect = self.overlay.sprite_rect(self.positions.visitor)
        sprites = []

        def add_sprite(image: Image.Image, rect: QRect) -> None:
            size = (rect.width(), rect.height())
            if image.size != size:
                image = image.resize(size, Image.Resampling.NEAREST)
            sprites.append((image, rect.x(), rect.y()))

        if not self.preview.applications_shared:
            if self.local_image is not None:
                add_sprite(self.local_image, self.overlay.sprite_rect(self.positions.local))
            add_sprite(self.visitor_image, visitor_rect)
            for prop in (self.overlay.local_prop, self.overlay.visitor_prop):
                if prop is not None:
                    add_sprite(prop.image(), self.overlay.prop_rect(prop))
        try:
            frame = self.preview.frame(
                self.wallpaper,
                (visitor_rect.x() + visitor_rect.width() // 2, visitor_rect.y() + visitor_rect.height() // 2),
                sprites,
                self._capture,
            )
            self.preview_pending = self.network.send(
                {
                    "type": "preview",
                    "image": _encode_image(frame, "JPEG", quality=75),
                    "sharing": self.preview.applications_shared,
                    "revision": self.share_revision,
                }
            )
        except Exception as exc:
            if self.preview.applications_shared:
                self.preview.stop_sharing()
                self.share_revision += 1
                self.network.send({"type": "share_state", "sharing": False, "revision": self.share_revision})
            self.overlay.sharing = False
            self.overlay.update()
            self.share_button.setText("開放應用程式畫面")
            self._show_error("畫面分享已停止。", str(exc))

    def _toggle_sharing(self) -> None:
        if not (self.ready and self.role == "host"):
            return
        if self.preview.applications_shared:
            self.preview.stop_sharing()
            self.share_button.setText("開放應用程式畫面")
            self.status_label.setText("只分享桌布與貓咪。")
        else:
            answer = QMessageBox.question(
                self, "開放應用程式畫面", "這次拜訪要讓對方看到貓咪附近的實際應用程式內容嗎？"
            )
            if answer != QMessageBox.StandardButton.Yes:
                return
            self.preview.share_applications()
            self.share_button.setText("停止分享應用程式畫面")
            self.status_label.setText("正在分享應用程式畫面；按上方按鈕可立即停止。")
        self.overlay.sharing = self.preview.applications_shared
        self.overlay.update()
        if self.preview_pending is not None:
            self.preview_pending.cancel()
            self.preview_pending = None
        self.share_revision += 1
        if self.network is not None:
            self.network.send(
                {"type": "share_state", "sharing": self.preview.applications_shared, "revision": self.share_revision}
            )
        self._send_preview()

    def _on_event(self, event: dict) -> None:
        kind = event.get("type")
        if kind in ("created", "pending", "waiting", "join_request", "active", "ready"):
            self._log(f"拜訪事件：{kind}")
        if kind == "created":
            self.copy_button.setEnabled(True)
            self._update_visit_controls()
            self._copy_invitation()
        elif kind == "join_request" and self.role == "owner":
            answer = QMessageBox.question(self, "確認拜訪", "有人輸入邀請碼。確認這是你邀請的朋友嗎？")
            if answer == QMessageBox.StandardButton.Yes and self.network:
                self.network.confirm()
            else:
                self._end_visit()
        elif kind == "pending" and self.role == "host":
            answer = QMessageBox.question(
                self,
                "接受拜訪並顯示桌布",
                "接受後，對方的小視窗會看到你的桌布與貓咪。應用程式畫面只會在你另外開啟分享時顯示。確定接受嗎？",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.No,
            )
            if answer == QMessageBox.StandardButton.Yes and self.network:
                self.network.confirm()
            else:
                self._end_visit()
        elif kind == "active":
            self.invite_deadline = None
            self.overlay.local_away = self.role == "owner"
            self.overlay.update()
            self.status_label.setText("雙方已確認，貓咪準備出發了。")
        elif kind == "ready":
            self.ready = True
            self._update_visit_controls()
            self.status_label.setText("貓咪正在拜訪。")
        elif kind == "message":
            self._on_message(event.get("data", {}))
        elif kind == "transport":
            mode = "直接連線" if event.get("mode") == "direct" else "加密中繼"
            self._log(f"傳輸方式：{mode} {event.get('reason', '')}".rstrip())
        elif kind == "error":
            if not self.ready:
                self._end_visit()
            detail = str(event.get("message", ""))
            if detail in ("邀請不存在", "邀請已過期", "邀請已使用", "邀請已存在"):
                self._show_error(detail, "")
            else:
                self._show_error("無法連上拜訪服務，請稍後再試。", detail)
        elif kind == "ended":
            self._log(f"拜訪結束：{event.get('reason', '')}")
            self._reset_visit()

    def _on_message(self, message: dict) -> None:
        try:
            if message.get("type") == "cat" and self.role == "host":
                image = _decode_image(message["image"], 256, 256)
                self.visitor_image = image
                position = float(message["x"])
                if not math.isfinite(position):
                    raise ValueError("貓咪位置不正確")
                self.positions.visitor = max(0.0, min(1.0, position))
                prop: FoodBowl | PlayBall | None = None
                if message.get("bowl") is not None:
                    x, offset, level = map(float, message["bowl"])
                    if not (0 <= x <= 1 and -320 <= offset <= 320 and 0 <= level <= 1):
                        raise ValueError("飯碗位置不正確")
                    from .cat_image import FoodBowl

                    prop = FoodBowl(x, offset, level)
                elif message.get("ball") is not None:
                    from .cat_image import PlayBall

                    x, lift = map(float, message["ball"])
                    if not (0 <= x <= 1 and 0 <= lift <= 16):
                        raise ValueError("球的位置不正確")
                    prop = PlayBall(x, lift)
                self.overlay.update_sprite(_pixmap(image), self.positions.visitor, prop, visitor=True)
            elif message.get("type") == "share_state" and self.role == "owner":
                revision = int(message["revision"])
                sharing = message["sharing"]
                if not isinstance(sharing, bool):
                    raise ValueError("分享狀態不正確")
                self.preview_receipt.change_mode(revision, sharing)
                if not self.preview_receipt.sharing:
                    self.preview_label.clear()
                    self.preview_label.setText("接待者已停止分享應用程式畫面，等待桌布畫面...")
            elif message.get("type") == "preview" and self.role == "owner":
                if not self.preview_receipt.accept_frame(int(message["revision"]), message["sharing"]):
                    return
                image = _decode_image(message["image"], 800, 480)
                self.preview_label.setPixmap(_pixmap(image).scaled(400, 240, Qt.AspectRatioMode.KeepAspectRatio))
        except (KeyError, TypeError, ValueError, OSError) as exc:
            self._show_error("暫時無法顯示對方的畫面。", str(exc))

    def _reset_visit(self) -> None:
        self.network = None
        self.preview.end_visit()
        if self.cat_pending is not None:
            self.cat_pending.cancel()
            self.cat_pending = None
        if self.preview_pending is not None:
            self.preview_pending.cancel()
            self.preview_pending = None
        self.share_revision = 0
        self.preview_receipt = PreviewReceipt()
        self.overlay.sharing = False
        self.overlay.local_away = False
        self.overlay.local_x = self.positions.local
        self.overlay.visitor = None
        self.overlay.visitor_prop = None
        self.overlay.update()
        self.visitor_image = None
        self.invitation = None
        self.invite_deadline = None
        self.role = None
        self.ready = False
        self.share_button.setText("開放應用程式畫面")
        self.invite_link = ""
        self.copy_button.setEnabled(False)
        self._update_visit_controls()
        self.preview_label.clear()
        self.preview_label.setText("拜訪開始後，這裡會顯示貓咪周圍")
        self.status_label.setText("拜訪已結束。" if self.dead else "拜訪已結束，貓咪回家了。")

    def _end_visit(self) -> None:
        self._log("結束這次拜訪")
        if self.network is not None:
            self.network.stop()
        self._reset_visit()

    def _check_invite_expiry(self) -> None:
        if self.invite_deadline is not None and time.monotonic() >= self.invite_deadline:
            self._end_visit()
            self.status_label.setText("邀請已過期，請重新產生。")

    def closeEvent(self, event) -> None:
        self.render_timer.stop()
        self.preview_timer.stop()
        self.expiry_timer.stop()
        if self.network is not None:
            self.network.stop()
        self.pool.shutdown(wait=False, cancel_futures=True)
        self.overlay.close()
        super().closeEvent(event)


def main() -> None:
    if sys.argv[1:] == ["--check-install"]:
        if QImage(str(APP_ICON)).isNull():
            raise RuntimeError("無法載入桌面圖示")

        if sys.platform == "win32":
            import mss.windows  # noqa: F401

        from .cat_image import cat_sprite
        from .client import VisitConnection  # noqa: F401

        if cat_sprite(state(None, 0, WORLD_WIDTH)).getbbox() is None:
            raise RuntimeError("Desktop renderer produced an empty sprite")
        print("TemiNeko Visit desktop dependencies are available.")
        return
    error = desktop_error()
    if error is not None:
        print(error, file=sys.stderr)
        raise SystemExit(2)
    if len(sys.argv) > 2:
        print("用法：neko-visit [邀請連結]", file=sys.stderr)
        raise SystemExit(2)
    incoming = sys.argv[1] if len(sys.argv) == 2 else ""
    app = QApplication(sys.argv)
    app.setWindowIcon(QIcon(str(APP_ICON)))
    server_name = "temineko-visit-" + hashlib.sha256(str(default_path()).encode("utf-8")).hexdigest()[:16]
    if send_to_running(server_name, incoming):
        return
    lock_path = default_path().with_name("visit-app.lock")
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    lock = QLockFile(str(lock_path))
    lock.setStaleLockTime(0)
    if not lock.tryLock(0):
        print("TemiNeko 桌面程式已經開啟，或無法取得程式鎖。", file=sys.stderr)
        raise SystemExit(2)
    try:
        screen = app.primaryScreen()
        if screen is None:
            raise RuntimeError("找不到桌面螢幕")
        loading = LoadingWindow()
        loading.move(screen.availableGeometry().center() - loading.rect().center())
        loading.show()
        app.processEvents()
        try:
            import pyi_splash  # type: ignore[import-untyped]

            pyi_splash.close()
        except (ImportError, RuntimeError):
            pass
        window = VisitWindow()
        window.invite_receiver = InviteReceiver(server_name, window.open_invitation)
        try:
            register_windows_protocol(Path(sys.argv[0]))
        except OSError as exc:
            window._show_error("請在拜訪分頁貼上邀請連結。", str(exc))
        window.show()
        loading.close()
        if incoming:
            QTimer.singleShot(0, lambda: window.open_invitation(incoming))
        raise SystemExit(app.exec())
    finally:
        lock.unlock()


if __name__ == "__main__":
    main()
