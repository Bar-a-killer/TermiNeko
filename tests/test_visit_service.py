import sys
from unittest.mock import patch

from fastapi.testclient import TestClient

from neko_visit.crypto import Invitation
from neko_visit.service import create_app, main


def test_service_uses_railway_port_without_shell_expansion(monkeypatch):
    monkeypatch.setenv("PORT", "4321")
    monkeypatch.setattr(sys, "argv", ["neko-visit-service"])

    with patch("uvicorn.run") as run:
        main()

    assert run.call_args.kwargs["host"] == "0.0.0.0"
    assert run.call_args.kwargs["port"] == 4321


def test_visit_requires_both_approvals_and_relays_opaque_packets():
    invitation = Invitation.create()
    with TestClient(create_app()) as client:
        with client.websocket_connect("/visit") as owner:
            owner.send_json({"type": "create", "room": invitation.room})
            assert owner.receive_json()["type"] == "created"
            with client.websocket_connect("/visit") as host:
                host.send_json({"type": "join", "room": invitation.room})
                assert owner.receive_json()["type"] == "join_request"
                assert host.receive_json()["type"] == "pending"
                owner.send_json({"type": "confirm"})
                assert owner.receive_json()["type"] == "waiting"
                host.send_json({"type": "confirm"})
                assert owner.receive_json()["type"] == "active"
                assert host.receive_json()["type"] == "active"
                owner.send_json({"type": "packet", "data": "opaque-ciphertext"})
                assert host.receive_json() == {"type": "packet", "data": "opaque-ciphertext"}
            assert owner.receive_json()["type"] == "ended"


def test_invitation_cannot_start_after_ten_minutes():
    time_now = [100.0]
    invitation = Invitation.create()
    with TestClient(create_app(now=lambda: time_now[0])) as client:
        with client.websocket_connect("/visit") as owner:
            owner.send_json({"type": "create", "room": invitation.room})
            assert owner.receive_json()["type"] == "created"
            with client.websocket_connect("/visit") as host:
                host.send_json({"type": "join", "room": invitation.room})
                assert owner.receive_json()["type"] == "join_request"
                assert host.receive_json()["type"] == "pending"
                time_now[0] += 601
                owner.send_json({"type": "confirm"})
                response = owner.receive_json()
                if response["type"] == "ended":
                    assert host.receive_json()["type"] == "ended"
    assert response["type"] == "ended"


def test_service_supplies_its_stun_address_to_both_peers():
    invitation = Invitation.create()
    with TestClient(create_app(stun_url="stun:visit.example.org:3478")) as client:
        with client.websocket_connect("/visit") as owner:
            owner.send_json({"type": "create", "room": invitation.room})
            assert owner.receive_json()["stun_url"] == "stun:visit.example.org:3478"
            with client.websocket_connect("/visit") as host:
                host.send_json({"type": "join", "room": invitation.room})
                assert owner.receive_json()["type"] == "join_request"
                assert host.receive_json()["stun_url"] == "stun:visit.example.org:3478"
