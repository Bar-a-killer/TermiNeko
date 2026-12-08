import hashlib
import secrets
from concurrent.futures import ThreadPoolExecutor

import pytest
from fastapi.testclient import TestClient

from neko_visit.handoff import LEASE_SECONDS, RECOVERY_SECONDS, create_directory


def credential():
    secret = secrets.token_hex(32)
    return {"term": 1, "secret": secret}, hashlib.sha256(bytes.fromhex(secret)).hexdigest()


@pytest.fixture
def clock_and_client():
    clock = [1000.0]
    with TestClient(create_directory(lambda: clock[0])) as client:
        yield clock, client


@pytest.mark.parametrize("graceful", [True, False], ids=["leave", "lease-timeout"])
def test_only_nominated_player_can_take_over_same_room(clock_and_client, graceful):
    clock, client = clock_and_client
    host, host_key = credential()
    backup, backup_key = credential()
    stranger, stranger_key = credential()
    created = client.post("/v2/rooms", json={"fingerprint": host_key})
    assert created.status_code == 201
    room_id = created.json()["room"]
    url = f"/v2/rooms/{room_id}"
    assert client.post(url + "/release", json=host).status_code == 409
    assert client.post(url + "/nominate", json={**stranger, "successor": stranger_key}).status_code == 403
    for key in (stranger_key, backup_key):
        assert client.post(url + "/nominate", json={**host, "successor": key}).status_code == 200
    assert client.post(url + "/claim", json=backup).status_code == 409

    if graceful:
        assert client.post(url + "/release", json=host).status_code == 200
    else:
        clock[0] += LEASE_SECONDS - 1
        assert client.post(url + "/renew", json=host).status_code == 200
        clock[0] += LEASE_SECONDS - 1
        assert client.post(url + "/claim", json=backup).status_code == 409
        clock[0] += 1
    assert client.post(url + "/renew", json=host).status_code == 409
    assert client.post(url + "/claim", json=stranger).status_code == 403

    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(lambda _: client.post(url + "/claim", json=backup).json(), range(2)))
    assert replies == [{"room": room_id, "term": 2}] * 2
    assert client.post(url + "/renew", json=host).status_code == 409
    assert client.post(url + "/renew", json={**host, "term": 2}).status_code == 403
    assert client.post(url + "/renew", json={**backup, "term": 2}).status_code == 200
    assert client.post(url + "/release", json={**backup, "term": 2}).status_code == 409


def test_expired_room_cannot_be_revived(clock_and_client):
    clock, client = clock_and_client
    host, host_key = credential()
    backup, backup_key = credential()
    room_id = client.post("/v2/rooms", json={"fingerprint": host_key}).json()["room"]
    url = f"/v2/rooms/{room_id}"
    assert client.post(url + "/nominate", json={**host, "successor": backup_key}).is_success
    clock[0] += LEASE_SECONDS + RECOVERY_SECONDS
    assert client.post(url + "/claim", json=backup).status_code == 404
    assert client.post(url + "/renew", json=host).status_code == 404
