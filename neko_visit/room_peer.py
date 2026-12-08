"""Graceful handoff between local prototype clients with pre-negotiated WebRTC channels."""

from __future__ import annotations

import asyncio
import hashlib
import json
from collections.abc import Iterable

import httpx
from aiortc import RTCDataChannel


def _position(value: object) -> bool:
    return isinstance(value, (float, int)) and not isinstance(value, bool) and 0 <= value <= 1


class RoomPeer:
    def __init__(self, directory: httpx.AsyncClient, room: str, secret: bytes, host: str, members: Iterable[str]):
        self.directory = directory
        self.room = room
        self.secret = secret
        self.identity = hashlib.sha256(secret).hexdigest()
        self.host = host
        self.members = set(members)
        self.term = 1
        self.leaving = False
        self.positions: dict[str, float] = {}
        self.channels: dict[str, RTCDataChannel] = {}
        self._signals: dict[tuple[str, str, int], asyncio.Event] = {}

    def attach(self, member: str, channel: RTCDataChannel) -> None:
        """The caller binds a negotiated channel to its peer's known room identity."""
        if member == self.identity or member not in self.members or member in self.channels:
            raise ValueError("無法綁定房間成員")
        self.channels[member] = channel
        channel.on("message", lambda payload: self._receive(member, payload))

    def _send(self, member: str, kind: str, **fields) -> None:
        self.channels[member].send(json.dumps({"room": self.room, "term": self.term, "kind": kind, **fields}))

    def _snapshot(self) -> None:
        for member in self.members - {self.identity}:
            self._send(member, "snapshot", positions=self.positions)

    def move(self, x: float) -> None:
        if self.leaving or not _position(x):
            raise ValueError("現在無法更新位置")
        if self.identity == self.host:
            self.positions[self.identity] = x
            self._snapshot()
        else:
            self._send(self.host, "move", x=x)

    def _receive(self, sender: str, payload: object) -> None:
        if sender not in self.members or not isinstance(payload, str) or len(payload) > 8192:
            return
        try:
            message = json.loads(payload)
        except ValueError:
            return
        if not isinstance(message, dict) or message.get("room") != self.room:
            return
        kind, term = message.get("kind"), message.get("term")
        if type(term) is not int:
            return
        if kind == "claimed" and term == self.term + 1:
            self._signal(sender, kind, term).set()
        if term != self.term:
            return
        if kind in ("ready", "released", "following"):
            self._signal(sender, kind, term).set()
        elif kind == "move" and self.host == self.identity and not self.leaving and _position(message.get("x")):
            self.positions[sender] = message["x"]
            self._snapshot()
        elif kind == "snapshot" and sender == self.host:
            positions = message.get("positions")
            if (
                isinstance(positions, dict)
                and positions.keys() <= self.members
                and all(map(_position, positions.values()))
            ):
                self.positions = positions

    def _signal(self, member: str, kind: str, term: int) -> asyncio.Event:
        return self._signals.setdefault((member, kind, term), asyncio.Event())

    async def _wait(self, member: str, kind: str, term: int) -> None:
        event = self._signal(member, kind, term)
        await asyncio.wait_for(event.wait(), timeout=10)
        event.clear()

    async def _post(self, action: str, **fields) -> dict:
        response = await self.directory.post(
            f"/v2/rooms/{self.room}/{action}", json={"secret": self.secret.hex(), "term": self.term, **fields}
        )
        return response.raise_for_status().json()

    def _check_channels(self) -> None:
        for member in self.members - {self.identity}:
            channel = self.channels.get(member)
            if channel is None or channel.readyState != "open":
                raise RuntimeError("成員的 WebRTC 通道尚未就緒")

    def _adopt(self, successor: str) -> None:
        self.members.remove(self.host)
        self.positions.pop(self.host, None)
        self.host = successor
        self.term += 1
        self._signals = {key: event for key, event in self._signals.items() if key[2] >= self.term}

    async def hand_off(self, successor: str) -> None:
        """Current host may disconnect after the successor acknowledges the directory claim."""
        if self.identity != self.host or successor == self.identity or successor not in self.members:
            raise ValueError("無法移交房主")
        await self._wait(successor, "ready", self.term)
        self._check_channels()
        await self._post("nominate", successor=successor)
        await self._post("release")
        self.leaving = True
        self._send(successor, "snapshot", positions=self.positions)
        self._send(successor, "released")
        await self._wait(successor, "claimed", self.term + 1)
        await self._verify_host(successor)

    async def take_over(self) -> None:
        if self.identity == self.host:
            raise ValueError("已是房主")
        self._check_channels()
        previous = self.host
        self._send(previous, "ready")
        await self._wait(previous, "released", self.term)
        self._check_channels()
        result = await self._post("claim")
        if result != {"room": self.room, "term": self.term + 1}:
            raise ValueError("接任資料不符")
        self._adopt(self.identity)
        for member in self.members - {self.identity}:
            self._send(member, "claimed")
        self._send(previous, "claimed")
        for member in self.members - {self.identity}:
            await self._wait(member, "following", self.term)
        self._snapshot()

    async def _verify_host(self, successor: str) -> None:
        response = await self.directory.get(f"/v2/rooms/{self.room}")
        if response.raise_for_status().json() != {"room": self.room, "term": self.term + 1, "host": successor}:
            raise ValueError("目錄尚未確認新房主")

    async def follow_handoff(self, successor: str) -> None:
        await self._wait(successor, "claimed", self.term + 1)
        await self._verify_host(successor)
        self._adopt(successor)
        self._send(successor, "following")
