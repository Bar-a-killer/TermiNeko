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
from fastapi.responses import Response

from neko_visit import room_peer
from neko_visit.handoff import LEASE_SECONDS, create_directory
from neko_visit.room_peer import RoomPeer


async def until(predicate):
    async def wait():
        while not predicate():
            await asyncio.sleep(0.01)

    await asyncio.wait_for(wait(), 5)


@asynccontextmanager
async def directory(app=None):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        server = uvicorn.Server(uvicorn.Config(app or create_directory(), log_level="error", lifespan="off"))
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


async def players(url, stack):
    clients = [await stack.enter_async_context(httpx.AsyncClient(base_url=url, trust_env=False)) for _ in range(3)]
    keys = [secrets.token_bytes(32) for _ in clients]
    ids = [hashlib.sha256(key).hexdigest() for key in keys]
    response = await clients[0].post("/v2/rooms", json={"fingerprint": ids[0]})
    room = response.raise_for_status().json()["room"]
    host, backup, guest = [RoomPeer(client, room, key, ids[0], ids) for client, key in zip(clients, keys, strict=True)]
    for peer in (host, backup, guest):
        stack.push_async_callback(peer.close)
    return host, backup, guest


def test_three_peers_keep_exchanging_positions_after_host_leaves():
    async def scenario():
        async with directory() as url, AsyncExitStack() as stack:
            host, backup, guest = await players(url, stack)
            room = host.room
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


@pytest.mark.parametrize("silent", [False, True], ids=["channel-loss", "no-heartbeats"])
def test_abrupt_host_loss_waits_for_directory_and_keeps_room(monkeypatch, silent):
    monkeypatch.setattr(room_peer, "RENEW_SECONDS", 0.12)
    monkeypatch.setattr(room_peer, "RETRY_SECONDS", 0.04)
    monkeypatch.setattr(room_peer, "HOST_SILENCE_SECONDS", 0.4)

    async def scenario():
        clock = [1000.0]
        app = create_directory(lambda: clock[0])
        outage = set()
        responses = []

        @app.middleware("http")
        async def observe(request, call_next):
            action = request.url.path.split("/")[-1] if request.method == "POST" else "lookup"
            response = Response(status_code=503) if action in outage else await call_next(request)
            responses.append((action, response.status_code, clock[0]))
            return response

        async with directory(app) as url, AsyncExitStack() as stack:
            host, backup, guest = await players(url, stack)
            first = await connect(host, backup, stack)
            second = await connect(host, guest, stack)
            await connect(backup, guest, stack)
            guest.move(0.25)
            await until(lambda: backup.positions.get(guest.identity) == 0.25)
            election = asyncio.create_task(backup.take_over())
            follower = asyncio.create_task(guest.follow_handoff(backup.identity))
            try:
                await host.arm_backup(backup.identity)
                if not silent:
                    # Only the host/backup link has failed. The host still serves the guest.
                    await first.close()
                    await until(lambda: any(action == "claim" and status == 409 for action, status, _ in responses))
                    clock[0] += LEASE_SECONDS - 1
                    await until(lambda: ("renew", 200, clock[0]) in responses)
                    clock[0] += 2  # Past the initial lease, within the renewed one.
                    await until(lambda: ("claim", 409, clock[0]) in responses)
                    guest.move(0.5)
                    await until(lambda: host.positions.get(guest.identity) == 0.5)
                    assert guest.host == backup.host == host.identity
                    await second.close()

                # No release request. In the silent case SCTP stays open but the host stops all activity.
                await host.close()
                outage.update(("claim", "lookup"))
                clock[0] += LEASE_SECONDS
                await until(lambda: ("claim", 503, clock[0]) in responses)
                assert backup.term == guest.term == 1
                assert not election.done() and not follower.done()

                outage.remove("claim")
                await until(lambda: ("lookup", 503, clock[0]) in responses)
                assert backup.term == 2 and guest.term == 1
                outage.clear()
                await asyncio.wait_for(asyncio.gather(election, follower), 5)
                assert guest.room == backup.room == host.room
                assert guest.host == backup.host == backup.identity
                assert guest.term == backup.term == 2
                last_x = 0.25 if silent else 0.5
                await until(
                    lambda: guest.positions.get(guest.identity) == backup.positions.get(guest.identity) == last_x
                )
                assert all(action != "release" for action, _, _ in responses)
                if silent:
                    # Simulate delayed old-term traffic over the still-open connection.
                    host.channels[guest.identity].send(
                        json.dumps(
                            {"room": host.room, "term": 1, "kind": "snapshot", "positions": {host.identity: 0.9}}
                        )
                    )
                guest.move(0.73)
                backup.move(0.81)
                expected = {guest.identity: 0.73, backup.identity: 0.81}
                await until(lambda: guest.positions == backup.positions == expected)
            finally:
                for task in (election, follower):
                    task.cancel()
                await asyncio.gather(election, follower, return_exceptions=True)

    asyncio.run(scenario())


def test_partitioned_host_stops_sending_after_lease_expires(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(room_peer, "monotonic", lambda: clock[0])
    monkeypatch.setattr(room_peer, "RENEW_SECONDS", 0.05)
    monkeypatch.setattr(room_peer, "RETRY_SECONDS", 0.05)

    async def scenario():
        app = create_directory(lambda: clock[0])
        renewed = asyncio.Event()
        unavailable = asyncio.Event()

        @app.middleware("http")
        async def partition(request, call_next):
            if request.url.path.endswith("/renew"):
                if renewed.is_set():
                    unavailable.set()
                    return Response(status_code=503)
                response = await call_next(request)
                renewed.set()
                return response
            return await call_next(request)

        async with directory(app) as url, AsyncExitStack() as stack:
            host, backup, guest = await players(url, stack)
            await connect(host, backup, stack)
            await connect(host, guest, stack)
            await connect(backup, guest, stack)
            election = asyncio.create_task(backup.take_over())
            try:
                await host.arm_backup(backup.identity)
                await asyncio.wait_for(unavailable.wait(), 5)
                clock[0] += LEASE_SECONDS - 1
                host.move(0.4)
                await until(lambda: guest.positions.get(host.identity) == 0.4)
                clock[0] += 1
                with pytest.raises(ValueError, match="無法更新"):
                    host.move(0.6)
                assert guest.positions[host.identity] == 0.4
            finally:
                election.cancel()
                await asyncio.gather(election, return_exceptions=True)

    asyncio.run(scenario())
