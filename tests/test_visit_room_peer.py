import asyncio
import hashlib
import json
import secrets
import socket
from contextlib import AsyncExitStack, asynccontextmanager

import httpx
import pytest
import uvicorn
from aiortc import RTCConfiguration, RTCPeerConnection

from neko_visit.handoff import create_directory
from neko_visit.room_peer import RoomPeer


async def until(predicate):
    async def wait():
        while not predicate():
            await asyncio.sleep(0.01)

    await asyncio.wait_for(wait(), 5)


@asynccontextmanager
async def directory():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        server = uvicorn.Server(uvicorn.Config(create_directory(), log_level="error", lifespan="off"))
        task = asyncio.create_task(server.serve(sockets=[sock]))
        try:
            await until(lambda: server.started)
            yield f"http://127.0.0.1:{sock.getsockname()[1]}"
        finally:
            server.should_exit = True
            await task


async def connect(first, second, stack):
    # The three local clients are introduced by the test. Media and room messages use real DTLS/SCTP.
    outgoing, incoming = (RTCPeerConnection(RTCConfiguration(iceServers=[])) for _ in range(2))
    for connection in (outgoing, incoming):
        stack.push_async_callback(connection.close)
    channel = outgoing.createDataChannel("room")
    first.attach(second.identity, channel)
    incoming.on("datachannel", lambda remote: second.attach(first.identity, remote))
    await outgoing.setLocalDescription(await outgoing.createOffer())
    await incoming.setRemoteDescription(outgoing.localDescription)
    await incoming.setLocalDescription(await incoming.createAnswer())
    await outgoing.setRemoteDescription(incoming.localDescription)
    await until(
        lambda: (
            channel.readyState == "open"
            and first.identity in second.channels
            and second.channels[first.identity].readyState == "open"
        )
    )
    return outgoing


def test_three_peers_keep_exchanging_positions_after_host_leaves():
    async def scenario():
        async with directory() as url, AsyncExitStack() as stack:
            clients = [
                await stack.enter_async_context(httpx.AsyncClient(base_url=url, trust_env=False)) for _ in range(3)
            ]
            keys = [secrets.token_bytes(32) for _ in clients]
            ids = [hashlib.sha256(key).hexdigest() for key in keys]
            response = await clients[0].post("/v2/rooms", json={"fingerprint": ids[0]})
            room = response.raise_for_status().json()["room"]
            host, backup, guest = [
                RoomPeer(client, room, key, ids[0], ids) for client, key in zip(clients, keys, strict=True)
            ]
            first_link = await connect(host, backup, stack)
            second_link = await connect(host, guest, stack)
            backup.move(0.2)
            guest.move(0.3)
            expected = {backup.identity: 0.2, guest.identity: 0.3}
            await until(lambda: all(peer.positions == expected for peer in (host, backup, guest)))

            with pytest.raises(RuntimeError, match="尚未就緒"):
                await backup.take_over()
            await connect(backup, guest, stack)
            standby = guest.channels[backup.identity]
            # An announcement arriving over a real channel alone cannot authorize promotion.
            backup.channels[guest.identity].send(json.dumps({"room": room, "kind": "claimed", "term": 2}))
            with pytest.raises(ValueError, match="目錄"):
                await guest.follow_handoff(backup.identity)
            assert guest.host == host.identity

            await asyncio.gather(
                host.hand_off(backup.identity), backup.take_over(), guest.follow_handoff(backup.identity)
            )
            await asyncio.gather(first_link.close(), second_link.close())
            await until(lambda: all(peer.channels[host.identity].readyState == "closed" for peer in (backup, guest)))
            assert guest.channels[backup.identity] is standby and standby.readyState == "open"
            assert guest.room == backup.room == room
            assert guest.term == backup.term == 2
            assert guest.host == backup.host == backup.identity
            assert guest.members == backup.members == {guest.identity, backup.identity}

            assert guest.positions == backup.positions == expected
            guest.move(0.76)
            backup.move(0.84)
            expected = {guest.identity: 0.76, backup.identity: 0.84}
            await until(lambda: guest.positions == backup.positions == expected)

    asyncio.run(scenario())
