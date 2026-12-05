"""Small, content-blind invitation and relay service for remote visits."""

from __future__ import annotations

import argparse
import asyncio
import os
import time
from collections.abc import Callable
from dataclasses import dataclass

from fastapi import FastAPI, WebSocket, WebSocketDisconnect
from starlette import websockets as starlette_websockets

from .crypto import ROOM_PATTERN

INVITE_SECONDS = 600
MAX_PACKET_CHARS = 2_800_000
WEBSOCKET_DISCONNECTED: type[Exception] = getattr(starlette_websockets, "WebSocketDisconnected", WebSocketDisconnect)


@dataclass(slots=True)
class Room:
    owner: WebSocket
    created: float
    host: WebSocket | None = None
    owner_confirmed: bool = False
    host_confirmed: bool = False
    active: bool = False


class VisitError(ValueError):
    pass


class Broker:
    def __init__(self, now: Callable[[], float], stun_url: str | None):
        self.now = now
        self.stun_url = stun_url
        self.rooms: dict[str, Room] = {}
        self.participants: dict[WebSocket, tuple[str, str]] = {}
        self.lock = asyncio.Lock()

    def _end(self, room_id: str, reason: str) -> list[tuple[WebSocket, dict]]:
        room = self.rooms.pop(room_id)
        peers = [room.owner, room.host]
        for peer in peers:
            if peer is not None:
                self.participants.pop(peer, None)
        return [(peer, {"type": "ended", "reason": reason}) for peer in peers if peer is not None]

    def _membership(self, ws: WebSocket) -> tuple[str, Room, str]:
        try:
            room_id, role = self.participants[ws]
            return room_id, self.rooms[room_id], role
        except KeyError as exc:
            raise VisitError("尚未加入拜訪") from exc

    async def handle(self, ws: WebSocket, message: dict) -> None:
        async with self.lock:
            try:
                outgoing = self._handle(ws, message)
            except VisitError as exc:
                outgoing = [(ws, {"type": "error", "message": str(exc)})]
        for peer, response in outgoing:
            try:
                await peer.send_json(response)
            except (RuntimeError, WebSocketDisconnect):
                pass

    def _handle(self, ws: WebSocket, message: dict) -> list[tuple[WebSocket, dict]]:
        if not isinstance(message, dict):
            raise VisitError("訊息格式不正確")
        kind = message.get("type")
        if kind in ("create", "join"):
            if ws in self.participants:
                raise VisitError("一次只能參與一場拜訪")
            room_id = message.get("room")
            if not isinstance(room_id, str) or not ROOM_PATTERN.fullmatch(room_id):
                raise VisitError("房間識別碼不正確")
            if kind == "create":
                if room_id in self.rooms:
                    raise VisitError("邀請已存在")
                self.rooms[room_id] = Room(ws, self.now())
                self.participants[ws] = room_id, "owner"
                return [(ws, {"type": "created", "expires_in": INVITE_SECONDS, "stun_url": self.stun_url})]
            room = self.rooms.get(room_id)
            if room is None:
                raise VisitError("邀請不存在")
            if self.now() - room.created >= INVITE_SECONDS and not room.active:
                return [*self._end(room_id, "expired"), (ws, {"type": "error", "message": "邀請已過期"})]
            if room.host is not None:
                raise VisitError("邀請已使用")
            room.host = ws
            self.participants[ws] = room_id, "host"
            return [(room.owner, {"type": "join_request"}), (ws, {"type": "pending", "stun_url": self.stun_url})]

        room_id, room, role = self._membership(ws)
        if not room.active and self.now() - room.created >= INVITE_SECONDS:
            return self._end(room_id, "expired")
        if kind == "confirm":
            if room.host is None:
                raise VisitError("尚無接待者")
            if room.active:
                raise VisitError("拜訪已開始")
            if role == "owner":
                room.owner_confirmed = True
            else:
                room.host_confirmed = True
            if room.owner_confirmed and room.host_confirmed:
                room.active = True
                return [(room.owner, {"type": "active"}), (room.host, {"type": "active"})]
            return [(ws, {"type": "waiting"})]
        if kind == "end":
            return self._end(room_id, "closed")
        if kind in ("key", "signal", "packet"):
            if not room.active:
                raise VisitError("拜訪尚未經雙方確認")
            peer = room.host if role == "owner" else room.owner
            if peer is None:
                raise VisitError("接待者已離線")
            data = message.get("data")
            if kind == "packet":
                if not isinstance(data, str) or len(data) > MAX_PACKET_CHARS:
                    raise VisitError("封包格式不正確")
            elif not isinstance(data, dict) or len(str(data)) > 100_000:
                raise VisitError("訊息格式不正確")
            return [(peer, {"type": kind, "data": data})]
        raise VisitError("不認得的拜訪訊息")

    async def disconnect(self, ws: WebSocket) -> None:
        async with self.lock:
            membership = self.participants.get(ws)
            outgoing = self._end(membership[0], "disconnected") if membership else []
        for peer, response in outgoing:
            if peer is not ws:
                try:
                    await peer.send_json(response)
                except (RuntimeError, WebSocketDisconnect):
                    pass


def create_app(now: Callable[[], float] = time.monotonic, stun_url: str | None = None) -> FastAPI:
    app = FastAPI(title="TemiNeko visit service")
    broker = Broker(now, stun_url if stun_url is not None else os.environ.get("NEKO_VISIT_STUN"))

    @app.get("/health")
    def health() -> dict[str, str]:
        return {"status": "ok"}

    @app.websocket("/visit")
    async def visit(ws: WebSocket) -> None:
        await ws.accept()
        try:
            while True:
                await broker.handle(ws, await ws.receive_json())
        except (WebSocketDisconnect, WEBSOCKET_DISCONNECTED):
            pass
        finally:
            await broker.disconnect(ws)

    return app


app = create_app()


def main() -> None:
    parser = argparse.ArgumentParser(description="TemiNeko 遠端拜訪連線服務")
    railway_port = os.environ.get("PORT")
    parser.add_argument("--host", default="0.0.0.0" if railway_port else "127.0.0.1")
    parser.add_argument("--port", type=int, default=int(railway_port) if railway_port else 8765)
    parser.add_argument("--stun", default=os.environ.get("NEKO_VISIT_STUN"))
    args = parser.parse_args()
    import uvicorn

    uvicorn.run(create_app(stun_url=args.stun), host=args.host, port=args.port, ws_max_size=3_000_000)


if __name__ == "__main__":
    main()
