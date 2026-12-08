"""Single-process room directory prototype. Run on loopback with uvicorn neko_visit.handoff:app."""

from __future__ import annotations

import hashlib
import secrets
import time
from collections.abc import Callable
from dataclasses import dataclass
from typing import Annotated

from fastapi import FastAPI, HTTPException
from pydantic import BaseModel, Field

LEASE_SECONDS = 90
RECOVERY_SECONDS = 90
MAX_ROOMS = 128

HexKey = Annotated[str, Field(min_length=64, max_length=64, pattern="^[0-9a-f]{64}$")]


class HostKey(BaseModel):
    # A player generates a fresh 32-byte secret locally and registers only its SHA-256 digest.
    fingerprint: HexKey


class Authority(BaseModel):
    term: int = Field(ge=1, strict=True)
    secret: HexKey

    def fingerprint(self) -> str:
        return hashlib.sha256(bytes.fromhex(self.secret)).hexdigest()


class Nomination(Authority):
    successor: HexKey


@dataclass
class Room:
    host: str
    expires: float
    term: int = 1
    successor: str | None = None

    def check_host(self, auth: Authority, now: float) -> None:
        if self.term != auth.term or now >= self.expires:
            raise HTTPException(409, "房主任期已失效")
        if not secrets.compare_digest(self.host, auth.fingerprint()):
            raise HTTPException(403, "沒有房主權限")


def create_directory(now: Callable[[], float] = time.monotonic) -> FastAPI:
    app = FastAPI(title="TermiNeko 本機房主交接原型")
    rooms: dict[str, Room] = {}

    def find(room_id: str) -> Room:
        room = rooms.get(room_id)
        if room is None or now() >= room.expires + RECOVERY_SECONDS:
            raise HTTPException(404, "房間已結束")
        return room

    # The prototype has a single event loop. Each check and state change completes before the next await.
    @app.post("/v2/rooms", status_code=201)
    async def create(key: HostKey):
        timestamp = now()
        for expired in [rid for rid, room in rooms.items() if timestamp >= room.expires + RECOVERY_SECONDS]:
            del rooms[expired]
        if len(rooms) >= MAX_ROOMS:
            raise HTTPException(503, "房間目錄已滿")
        room_id = secrets.token_hex(16)
        rooms[room_id] = Room(host=key.fingerprint, expires=timestamp + LEASE_SECONDS)
        return {"room": room_id, "term": 1}

    @app.get("/v2/rooms/{room_id}")
    async def current_host(room_id: str):
        room = find(room_id)
        if now() >= room.expires:
            raise HTTPException(409, "正在等待備援接任")
        return {"room": room_id, "term": room.term, "host": room.host}

    @app.post("/v2/rooms/{room_id}/renew")
    async def renew(room_id: str, auth: Authority):
        room = find(room_id)
        room.check_host(auth, now())
        room.expires = now() + LEASE_SECONDS
        return {"term": room.term}

    @app.post("/v2/rooms/{room_id}/nominate")
    async def nominate(room_id: str, nomination: Nomination):
        room = find(room_id)
        room.check_host(nomination, now())
        if nomination.successor == room.host:
            raise HTTPException(409, "請指定另一位玩家接任")
        room.successor = nomination.successor
        return {"term": room.term}

    @app.post("/v2/rooms/{room_id}/release")
    async def release(room_id: str, auth: Authority):
        room = find(room_id)
        room.check_host(auth, now())
        if room.successor is None:
            raise HTTPException(409, "尚未指定備援房主")
        room.expires = now()
        return {"term": room.term}

    @app.post("/v2/rooms/{room_id}/claim")
    async def claim(room_id: str, auth: Authority):
        room = find(room_id)
        candidate = auth.fingerprint()
        if room.term == auth.term + 1 and room.host == candidate and now() < room.expires:
            return {"room": room_id, "term": room.term}  # The previous reply may have been lost.
        if room.term != auth.term:
            raise HTTPException(409, "任期已更新")
        if room.successor != candidate:
            raise HTTPException(403, "只有指定的備援房主能接任")
        if now() < room.expires:
            raise HTTPException(409, "房主仍在任內", headers={"Retry-After": "3"})
        room.host = candidate
        room.term += 1
        room.successor = None
        room.expires = now() + LEASE_SECONDS
        return {"room": room_id, "term": room.term}

    return app


app = create_directory()
