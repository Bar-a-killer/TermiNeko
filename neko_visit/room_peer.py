"""Room host handoff between local prototype clients with pre-negotiated WebRTC channels."""

from __future__ import annotations

import asyncio
import hashlib
import json
from collections.abc import Awaitable, Callable, Iterable
from time import monotonic
from typing import TypeVar

import httpx
from aiortc import RTCDataChannel

from .handoff import LEASE_SECONDS

RENEW_SECONDS = LEASE_SECONDS / 3
HOST_SILENCE_SECONDS = 2 * RENEW_SECONDS
RETRY_SECONDS = 3.0
T = TypeVar("T")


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
        self._standby: str | None = None
        self._lease_task: asyncio.Task | None = None
        self._lease_until = monotonic() + LEASE_SECONDS
        self._last_host_message = monotonic()
        self._local_x: float | None = None
        self.positions: dict[str, float] = {}
        self.channels: dict[str, RTCDataChannel] = {}
        self._signals: dict[tuple[str, str, int], asyncio.Event] = {}

    def attach(self, member: str, channel: RTCDataChannel) -> None:
        """The caller binds a negotiated channel to its peer's known room identity."""
        if member == self.identity or member not in self.members or member in self.channels:
            raise ValueError("無法綁定房間成員")
        self.channels[member] = channel
        channel.on("close", lambda: self._signal(member, "host_lost", self.term).set())
        channel.on("message", lambda payload: self._receive(member, payload))

    def _send(self, member: str, kind: str, **fields) -> None:
        self.channels[member].send(json.dumps({"room": self.room, "term": self.term, "kind": kind, **fields}))

    def _snapshot(self) -> None:
        for member in self.members - {self.identity}:
            if self.channels[member].readyState == "open":
                self._send(member, "snapshot", positions=self.positions)

    def move(self, x: float) -> None:
        if self.leaving or (self.host == self.identity and monotonic() >= self._lease_until) or not _position(x):
            raise ValueError("現在無法更新位置")
        self._local_x = x
        if self.identity == self.host:
            self.positions[self.identity] = x
            self._snapshot()
        elif self.channels[self.host].readyState == "open":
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
        if sender == self.host and kind in ("snapshot", "heartbeat"):
            self._last_host_message = monotonic()
        if kind == "released" and sender == self.host:
            self._signal(sender, "host_lost", term).set()
        elif kind == "following" and self.host == self.identity and not self.leaving:
            if monotonic() < self._lease_until:
                self._send(sender, "snapshot", positions=self.positions)
        elif kind == "ready":
            self._signal(sender, kind, term).set()
        elif (
            kind == "move"
            and self.host == self.identity
            and not self.leaving
            and monotonic() < self._lease_until
            and _position(message.get("x"))
        ):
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

    async def _wait(self, member: str, kind: str, term: int, timeout: float | None = 10) -> None:
        event = self._signal(member, kind, term)
        await asyncio.wait_for(event.wait(), timeout)
        event.clear()

    async def _post(self, action: str, **fields) -> dict:
        response = await self.directory.post(
            f"/v2/rooms/{self.room}/{action}", json={"secret": self.secret.hex(), "term": self.term, **fields}
        )
        return response.raise_for_status().json()

    def _check_channels(self, *, include_host: bool = True) -> None:
        for member in self.members - {self.identity}:
            if not include_host and member == self.host:
                continue
            channel = self.channels.get(member)
            if channel is None or channel.readyState != "open":
                raise RuntimeError("成員的 WebRTC 通道尚未就緒")

    def _adopt(self, successor: str) -> None:
        self.members.remove(self.host)
        self.positions.pop(self.host, None)
        self.host = successor
        self.term += 1
        self._signals = {key: event for key, event in self._signals.items() if key[2] >= self.term}

    async def close(self) -> None:
        self.leaving = True
        if self._lease_task is not None:
            self._lease_task.cancel()
            await asyncio.gather(self._lease_task, return_exceptions=True)
            self._lease_task = None

    async def _renew(self) -> None:
        started = monotonic()
        await self._post("renew")
        self._lease_until = started + LEASE_SECONDS

    async def _maintain_lease(self) -> None:
        while not self.leaving:
            try:
                await self._renew()
            except httpx.HTTPStatusError as exc:
                if exc.response.status_code < 500:
                    self.leaving = True
                    return
            except httpx.TransportError:
                pass
            else:
                for member in self.members - {self.identity}:
                    if self.channels[member].readyState == "open":
                        self._send(member, "heartbeat")
                await asyncio.sleep(RENEW_SECONDS)
                continue
            await asyncio.sleep(RETRY_SECONDS)

    async def arm_backup(self, successor: str) -> None:
        """Nominate the standby while the original host is still reachable."""
        if self.identity != self.host or successor == self.identity or successor not in self.members:
            raise ValueError("無法移交房主")
        if self._standby != successor:
            await self._wait(successor, "ready", self.term)
            self._check_channels()
            await self._post("nominate", successor=successor)
            self._standby = successor
            if self._lease_task is None:
                self._lease_task = asyncio.create_task(self._maintain_lease())

    async def hand_off(self, successor: str) -> None:
        """Current host may disconnect after the successor acknowledges the directory claim."""
        await self.arm_backup(successor)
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
        self._last_host_message = monotonic()
        lost = self._signal(previous, "host_lost", self.term)
        while not lost.is_set():
            remaining = self._last_host_message + HOST_SILENCE_SECONDS - monotonic()
            if remaining <= 0:
                break
            try:
                await asyncio.wait_for(lost.wait(), remaining)
            except asyncio.TimeoutError:
                continue

        async def claim():
            self._check_channels(include_host=False)
            return await self._post("claim")

        result = await self._retry_directory(claim, wait_for_lease=True)

        if result != {"room": self.room, "term": self.term + 1}:
            raise ValueError("接任資料不符")
        self._adopt(self.identity)
        if self._local_x is not None:
            self.positions[self.identity] = self._local_x
        self._lease_until = 0
        await self._retry_directory(self._renew)
        self._lease_task = asyncio.create_task(self._maintain_lease())
        for member in self.members - {self.identity}:
            self._send(member, "claimed")
        if self.channels[previous].readyState == "open":
            self._send(previous, "claimed")

    async def _retry_directory(self, operation: Callable[[], Awaitable[T]], *, wait_for_lease: bool = False) -> T:
        while True:
            try:
                return await operation()
            except httpx.HTTPStatusError as exc:
                response = exc.response
                active_lease = wait_for_lease and response.status_code == 409 and "Retry-After" in response.headers
                if response.status_code < 500 and not active_lease:
                    raise
            except httpx.TransportError:
                pass
            await asyncio.sleep(RETRY_SECONDS)

    async def _verify_host(self, successor: str) -> None:
        response = await self.directory.get(f"/v2/rooms/{self.room}")
        if response.raise_for_status().json() != {"room": self.room, "term": self.term + 1, "host": successor}:
            raise ValueError("目錄尚未確認新房主")

    async def follow_handoff(self, successor: str) -> None:
        await self._wait(successor, "claimed", self.term + 1, timeout=None)
        await self._retry_directory(lambda: self._verify_host(successor))
        self._adopt(successor)
        self._send(successor, "following")
        if self._local_x is not None:
            self._send(successor, "move", x=self._local_x)
