"""Visit client: signaling, encrypted relay, and opportunistic direct data channel."""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncIterator
from typing import Any

from aiortc import RTCConfiguration, RTCDataChannel, RTCIceServer, RTCPeerConnection, RTCSessionDescription
from websockets.asyncio.client import ClientConnection, connect

from .crypto import Invitation, SecureSession, validate_service_url


class VisitConnection:
    def __init__(
        self,
        websocket: ClientConnection,
        invitation: Invitation,
        role: str,
        stun_url: str | None,
        direct: bool,
    ):
        self.websocket = websocket
        self.invitation = invitation
        self.role = role
        self.secure = SecureSession(invitation, role)
        self.stun_url = stun_url
        self.direct = direct
        self.events: asyncio.Queue[dict[str, Any]] = asyncio.Queue()
        self._reader: asyncio.Task | None = None
        self._rtc_task: asyncio.Task | None = None
        self._peer: RTCPeerConnection | None = None
        self._channel: RTCDataChannel | None = None
        self._closed = False
        self._ended = False
        self._send_lock = asyncio.Lock()

    @classmethod
    async def open(
        cls,
        service_url: str,
        invitation: Invitation,
        role: str,
        *,
        stun_url: str | None = None,
        direct: bool = True,
    ) -> VisitConnection:
        if role not in ("owner", "host"):
            raise ValueError("不認得的拜訪角色")
        validate_service_url(service_url)
        websocket = await connect(service_url, max_size=3_000_000, ping_interval=20, ping_timeout=20)
        connection = cls(websocket, invitation, role, stun_url, direct)
        connection._reader = asyncio.create_task(connection._read_loop())
        await connection._send_raw({"type": "create" if role == "owner" else "join", "room": invitation.room})
        return connection

    async def _send_raw(self, message: dict) -> None:
        async with self._send_lock:
            await self.websocket.send(json.dumps(message, separators=(",", ":")))

    async def confirm(self) -> None:
        await self._send_raw({"type": "confirm"})

    async def send(self, message: dict) -> None:
        if (
            self._channel is not None
            and self._channel.readyState == "open"
            and message.get("type") in ("cat", "preview")
            and self._channel.bufferedAmount > 64 * 1024
        ):
            return
        packet = self.secure.seal(message)
        if self._channel is not None and self._channel.readyState == "open":
            try:
                self._channel.send(packet)
                return
            except Exception:
                self._channel = None
        await self._send_raw({"type": "packet", "data": packet})

    async def next_event(self) -> dict[str, Any]:
        return await self.events.get()

    async def iter_events(self) -> AsyncIterator[dict[str, Any]]:
        while True:
            event = await self.next_event()
            yield event
            if event["type"] == "ended":
                break

    async def _read_loop(self) -> None:
        try:
            async for raw in self.websocket:
                message = json.loads(raw)
                kind = message.get("type")
                if kind in ("created", "pending") and not self.stun_url:
                    self.stun_url = message.get("stun_url")
                if kind == "active":
                    await self.events.put(message)
                    await self._send_raw({"type": "key", "data": self.secure.hello()})
                    if self.direct and self.role == "owner":
                        self._rtc_task = asyncio.create_task(self._offer_direct())
                elif kind == "key":
                    try:
                        self.secure.accept_hello(message["data"])
                    except (KeyError, ValueError) as exc:
                        await self.events.put({"type": "error", "message": str(exc)})
                        await self._send_raw({"type": "end"})
                    else:
                        await self.events.put({"type": "ready"})
                elif kind == "packet":
                    await self._receive_packet(message.get("data"))
                elif kind == "signal":
                    if self.direct:
                        await self._receive_signal(message.get("data"))
                else:
                    await self.events.put(message)
                if kind == "ended":
                    self._ended = True
                    break
        except Exception as exc:
            if not self._closed:
                await self.events.put({"type": "error", "message": f"連線中斷：{exc}"})
        finally:
            if not self._closed and not self._ended:
                await self.events.put({"type": "ended", "reason": "disconnected"})
            if self._peer is not None:
                await self._peer.close()

    async def _receive_packet(self, packet: str) -> None:
        try:
            content = self.secure.open(packet)
        except (RuntimeError, ValueError) as exc:
            await self.events.put({"type": "error", "message": str(exc)})
        else:
            await self.events.put({"type": "message", "data": content})

    def _make_peer(self) -> RTCPeerConnection:
        if self._peer is not None:
            return self._peer
        ice_servers = [RTCIceServer(urls=self.stun_url)] if self.stun_url else []
        peer = RTCPeerConnection(RTCConfiguration(iceServers=ice_servers))

        @peer.on("datachannel")
        def on_channel(channel: RTCDataChannel) -> None:
            self._bind_channel(channel)

        @peer.on("connectionstatechange")
        async def on_state() -> None:
            if peer.connectionState in ("failed", "closed"):
                self._channel = None
            await self.events.put({"type": "transport", "mode": "direct" if self._channel else "relay"})

        self._peer = peer
        return peer

    def _bind_channel(self, channel: RTCDataChannel) -> None:
        self._channel = channel

        @channel.on("open")
        def on_open() -> None:
            asyncio.create_task(self.events.put({"type": "transport", "mode": "direct"}))

        @channel.on("close")
        def on_close() -> None:
            if self._channel is channel:
                self._channel = None
            asyncio.create_task(self.events.put({"type": "transport", "mode": "relay"}))

        @channel.on("message")
        def on_message(packet: str | bytes) -> None:
            if isinstance(packet, bytes):
                packet = packet.decode("ascii")
            asyncio.create_task(self._receive_packet(packet))

        if channel.readyState == "open":
            asyncio.create_task(self.events.put({"type": "transport", "mode": "direct"}))

    async def _offer_direct(self) -> None:
        try:
            peer = self._make_peer()
            self._bind_channel(peer.createDataChannel("visit"))
            await peer.setLocalDescription(await peer.createOffer())
            await self._send_raw(
                {"type": "signal", "data": {"type": peer.localDescription.type, "sdp": peer.localDescription.sdp}}
            )
        except Exception as exc:
            await self.events.put({"type": "transport", "mode": "relay", "reason": str(exc)})

    async def _receive_signal(self, signal: dict) -> None:
        if not isinstance(signal, dict) or signal.get("type") not in ("offer", "answer"):
            return
        try:
            peer = self._make_peer()
            await peer.setRemoteDescription(RTCSessionDescription(sdp=signal["sdp"], type=signal["type"]))
            if signal["type"] == "offer":
                await peer.setLocalDescription(await peer.createAnswer())
                await self._send_raw(
                    {"type": "signal", "data": {"type": peer.localDescription.type, "sdp": peer.localDescription.sdp}}
                )
        except Exception as exc:
            await self.events.put({"type": "transport", "mode": "relay", "reason": str(exc)})

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            await self._send_raw({"type": "end"})
        except Exception:
            pass
        await self.websocket.close()
        if self._rtc_task is not None:
            self._rtc_task.cancel()
        if self._peer is not None:
            await self._peer.close()
        if self._reader is not None:
            await self._reader
        if not self._ended:
            self._ended = True
            await self.events.put({"type": "ended", "reason": "closed"})
