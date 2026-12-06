import pytest

from neko_visit.crypto import Invitation, SecureSession, parse_invitation


def test_invited_peers_exchange_private_messages():
    invitation = Invitation.create()
    owner = SecureSession(invitation, "owner")
    host = SecureSession(Invitation.from_code(invitation.code()), "host")
    owner.accept_hello(host.hello())
    host.accept_hello(owner.hello())

    packet = owner.seal({"type": "cat", "name": "小黑"})
    assert "小黑" not in packet
    assert host.open(packet) == {"type": "cat", "name": "小黑"}


def test_tampered_or_replayed_packets_are_rejected():
    invitation = Invitation.create()
    owner = SecureSession(invitation, "owner")
    host = SecureSession(Invitation.from_code(invitation.code()), "host")
    owner.accept_hello(host.hello())
    host.accept_hello(owner.hello())
    packet = owner.seal({"type": "cat", "name": "小黑"})
    corrupt = packet[:-2] + ("AA" if packet[-2:] != "AA" else "BB")

    with pytest.raises(ValueError):
        host.open(corrupt)
    assert host.open(packet)["name"] == "小黑"
    with pytest.raises(ValueError):
        host.open(packet)


def test_invite_link_carries_service_address_without_exposing_secret_to_service():
    invitation = Invitation.create()
    link = invitation.link("wss://visit.example.org/visit")
    assert link.startswith("temineko://visit?")
    address, joined = parse_invitation(link, "ws://127.0.0.1:8765/visit")
    assert address == "wss://visit.example.org/visit"
    assert joined == invitation
    assert invitation.code() not in address
    with pytest.raises(ValueError):
        parse_invitation(f"ws://localhost.evil/visit#{invitation.code()}", address)
    with pytest.raises(ValueError):
        parse_invitation(link.replace("?", "?service=wss%3A%2F%2Fevil.example%2Fvisit&", 1), address)
