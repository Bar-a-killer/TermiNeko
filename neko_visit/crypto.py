"""Invitation-bound end-to-end encryption for visit messages."""

from __future__ import annotations

import base64
import binascii
import json
import os
import re
import secrets
from dataclasses import dataclass
from urllib.parse import parse_qs, urlencode, urlsplit

from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives import hashes, hmac, serialization
from cryptography.hazmat.primitives.asymmetric import x25519
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

CODE_PATTERN = re.compile(r"[A-Za-z0-9_-]{64}\Z")
ROOM_PATTERN = re.compile(r"[0-9a-f]{32}\Z")
MAX_PLAINTEXT = 2_000_000


def _encode(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).decode("ascii").rstrip("=")


def _decode(value: str) -> bytes:
    return base64.urlsafe_b64decode(value + "=" * (-len(value) % 4))


@dataclass(frozen=True, slots=True)
class Invitation:
    room: str
    secret: bytes

    @classmethod
    def create(cls) -> Invitation:
        return cls(os.urandom(16).hex(), os.urandom(32))

    @classmethod
    def from_code(cls, code: str) -> Invitation:
        if not CODE_PATTERN.fullmatch(code):
            raise ValueError("邀請碼格式不正確")
        raw = _decode(code)
        if len(raw) != 48:
            raise ValueError("邀請碼長度不正確")
        return cls(raw[:16].hex(), raw[16:])

    def code(self) -> str:
        if not ROOM_PATTERN.fullmatch(self.room) or len(self.secret) != 32:
            raise ValueError("邀請資料不正確")
        return _encode(bytes.fromhex(self.room) + self.secret)

    def link(self, service_url: str) -> str:
        query = urlencode({"service": validate_service_url(service_url)})
        return f"temineko://visit?{query}#{self.code()}"


def validate_service_url(address: str) -> str:
    try:
        parsed = urlsplit(address)
        _ = parsed.port
    except ValueError as exc:
        raise ValueError("連線服務網址不正確") from exc
    if parsed.username or parsed.password or parsed.query or parsed.fragment or parsed.path != "/visit":
        raise ValueError("連線服務網址不正確")
    if parsed.scheme == "wss" and parsed.hostname:
        return address
    if parsed.scheme == "ws" and parsed.hostname in ("localhost", "127.0.0.1", "::1"):
        return address
    raise ValueError("遠端連線服務必須使用 wss")


def parse_invitation(text: str, default_service_url: str) -> tuple[str, Invitation]:
    text = text.strip()
    if text.startswith("temineko:"):
        parsed = urlsplit(text)
        parameters = parse_qs(parsed.query)
        if (
            parsed.scheme != "temineko"
            or parsed.netloc != "visit"
            or parsed.path
            or set(parameters) != {"service"}
            or len(parameters["service"]) != 1
        ):
            raise ValueError("邀請連結格式不正確")
        return validate_service_url(parameters["service"][0]), Invitation.from_code(parsed.fragment)
    if "#" in text:
        service_url, code = text.split("#", 1)
        return validate_service_url(service_url), Invitation.from_code(code)
    return validate_service_url(default_service_url), Invitation.from_code(text)


class SecureSession:
    """Encrypts application messages; the coordination service never receives the secret."""

    def __init__(self, invitation: Invitation, role: str):
        if role not in ("owner", "host"):
            raise ValueError("不認得的拜訪角色")
        self.invitation = invitation
        self.role = role
        self._private = x25519.X25519PrivateKey.generate()
        self._public = self._private.public_key().public_bytes(
            encoding=serialization.Encoding.Raw, format=serialization.PublicFormat.Raw
        )
        self._send: AESGCM | None = None
        self._receive: AESGCM | None = None
        self._sent = 0
        self._received = 0

    @property
    def ready(self) -> bool:
        return self._send is not None

    def hello(self) -> dict[str, str]:
        return {
            "role": self.role,
            "public": _encode(self._public),
            "proof": _encode(self._proof(self.role, self._public)),
        }

    def _proof(self, role: str, public: bytes) -> bytes:
        mac = hmac.HMAC(self.invitation.secret, hashes.SHA256())
        mac.update(b"TemiNeko visit hello v1\0" + bytes.fromhex(self.invitation.room) + role.encode() + public)
        return mac.finalize()

    def accept_hello(self, hello: dict[str, str]) -> None:
        peer_role = "host" if self.role == "owner" else "owner"
        if hello.get("role") != peer_role:
            raise ValueError("拜訪角色不正確")
        try:
            public = _decode(hello["public"])
            proof = _decode(hello["proof"])
            if len(public) != 32 or len(proof) != 32:
                raise ValueError("金鑰長度不正確")
            if not secrets.compare_digest(self._proof(peer_role, public), proof):
                raise ValueError("邀請驗證失敗")
            shared = self._private.exchange(x25519.X25519PublicKey.from_public_bytes(public))
        except (KeyError, ValueError) as exc:
            raise ValueError("對方無法證明持有邀請碼") from exc
        keys = HKDF(
            algorithm=hashes.SHA256(),
            length=64,
            salt=self.invitation.secret,
            info=b"TemiNeko visit traffic v1\0" + bytes.fromhex(self.invitation.room),
        ).derive(shared)
        outgoing, incoming = (keys[:32], keys[32:]) if self.role == "owner" else (keys[32:], keys[:32])
        self._send, self._receive = AESGCM(outgoing), AESGCM(incoming)

    def seal(self, message: dict) -> str:
        if self._send is None:
            raise RuntimeError("加密連線尚未建立")
        plaintext = json.dumps(message, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        if len(plaintext) > MAX_PLAINTEXT:
            raise ValueError("訊息過大")
        self._sent += 1
        nonce = self._sent.to_bytes(12, "big")
        return _encode(nonce + self._send.encrypt(nonce, plaintext, bytes.fromhex(self.invitation.room)))

    def open(self, packet: str) -> dict:
        if self._receive is None:
            raise RuntimeError("加密連線尚未建立")
        if not isinstance(packet, str) or len(packet) > (MAX_PLAINTEXT + 64) * 2:
            raise ValueError("訊息格式不正確")
        try:
            raw = _decode(packet)
            if len(raw) < 29:
                raise ValueError("訊息太短")
            nonce, encrypted = raw[:12], raw[12:]
            sequence = int.from_bytes(nonce, "big")
            if sequence <= self._received:
                raise ValueError("重複或過期的訊息")
            message = json.loads(self._receive.decrypt(nonce, encrypted, bytes.fromhex(self.invitation.room)))
            if not isinstance(message, dict):
                raise ValueError("訊息內容不正確")
        except (ValueError, UnicodeError, InvalidTag, binascii.Error) as exc:
            raise ValueError("無法解讀加密訊息") from exc
        self._received = sequence
        return message
