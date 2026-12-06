"""Send opened invitation links to an already running desktop companion."""

from __future__ import annotations

from collections.abc import Callable

from PySide6.QtCore import QObject
from PySide6.QtNetwork import QLocalServer, QLocalSocket


def send_to_running(server_name: str, invitation: str) -> bool:
    socket = QLocalSocket()
    socket.connectToServer(server_name)
    if not socket.waitForConnected(300):
        return False
    if invitation:
        socket.write(invitation.encode("utf-8"))
        socket.waitForBytesWritten(1000)
    socket.disconnectFromServer()
    return True


class InviteReceiver(QObject):
    def __init__(self, server_name: str, on_invitation: Callable[[str], None]):
        super().__init__()
        self.on_invitation = on_invitation
        self.server = QLocalServer(self)
        self.server.setSocketOptions(QLocalServer.SocketOption.UserAccessOption)
        QLocalServer.removeServer(server_name)
        if not self.server.listen(server_name):
            raise RuntimeError(f"無法建立桌面程式的邀請入口：{self.server.errorString()}")
        self.server.newConnection.connect(self._accept)

    def _accept(self) -> None:
        while self.server.hasPendingConnections():
            socket = self.server.nextPendingConnection()
            data = bytearray()

            def read(socket=socket, data=data):
                data.extend(bytes(socket.readAll()))

            def done(socket=socket, data=data, read=read):
                read(socket, data)
                self.on_invitation(data.decode("utf-8", errors="replace"))
                socket.deleteLater()

            socket.readyRead.connect(read)
            socket.disconnected.connect(done)
