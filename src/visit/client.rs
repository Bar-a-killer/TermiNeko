//! Visit client: signalling, encrypted relay, and an opportunistic direct data channel.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::data_channel_state::RTCDataChannelState;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use super::crypto::{Invitation, SecureSession, SessionError, validate_service_url};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Skip animation frames when the direct channel is this far behind.
pub const CONGESTED_BYTES: usize = 64 * 1024;

struct Inner {
    sink: Mutex<SplitSink<Socket, Message>>,
    secure: std::sync::Mutex<SecureSession>,
    role: &'static str,
    stun_url: std::sync::Mutex<Option<String>>,
    direct: bool,
    events: mpsc::UnboundedSender<Value>,
    peer: Mutex<Option<Arc<RTCPeerConnection>>>,
    channel: std::sync::Mutex<Option<Arc<RTCDataChannel>>>,
    rtc_task: std::sync::Mutex<Option<JoinHandle<()>>>,
    closed: AtomicBool,
    ended: AtomicBool,
}

pub struct VisitConnection {
    inner: Arc<Inner>,
    events: Mutex<mpsc::UnboundedReceiver<Value>>,
    reader: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl VisitConnection {
    pub async fn open(service_url: &str, invitation: Invitation, role: &str, stun_url: Option<String>, direct: bool) -> Result<VisitConnection, String> {
        let room = invitation.room.clone();
        let secure = SecureSession::new(invitation, role)?;
        validate_service_url(service_url)?;
        let config = WebSocketConfig {
            max_message_size: Some(3_000_000),
            max_frame_size: Some(3_000_000),
            ..Default::default()
        };
        let (socket, _) = tokio_tungstenite::connect_async_with_config(service_url, Some(config), false)
            .await
            .map_err(|e| format!("無法連上拜訪服務：{e}"))?;
        let (sink, stream) = socket.split();
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            sink: Mutex::new(sink),
            role: secure.role,
            secure: std::sync::Mutex::new(secure),
            stun_url: std::sync::Mutex::new(stun_url.filter(|s| !s.is_empty())),
            direct,
            events: tx,
            peer: Mutex::new(None),
            channel: std::sync::Mutex::new(None),
            rtc_task: std::sync::Mutex::new(None),
            closed: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let reader = tokio::spawn(read_loop(inner.clone(), stream));
        tokio::spawn(keepalive(Arc::downgrade(&inner)));
        let connection = VisitConnection {
            inner,
            events: Mutex::new(rx),
            reader: std::sync::Mutex::new(Some(reader)),
        };
        let kind = if role == "owner" { "create" } else { "join" };
        connection.inner.send_raw(&json!({"type": kind, "room": room})).await?;
        Ok(connection)
    }

    pub fn stun_url(&self) -> Option<String> {
        self.inner.stun_url.lock().unwrap().clone()
    }

    pub fn role(&self) -> &'static str {
        self.inner.role
    }

    pub async fn confirm(&self) -> Result<(), String> {
        self.inner.send_raw(&json!({"type": "confirm"})).await
    }

    pub async fn send(&self, message: &Value) -> Result<(), String> {
        let channel = self.inner.open_channel();
        if let Some(channel) = &channel
            && matches!(message.get("type").and_then(Value::as_str), Some("cat" | "preview"))
            && channel.buffered_amount().await > CONGESTED_BYTES
        {
            return Ok(());
        }
        let packet = self.inner.secure.lock().unwrap().seal(message).map_err(|e| e.to_string())?;
        if let Some(channel) = channel {
            if channel.send_text(packet.clone()).await.is_ok() {
                return Ok(());
            }
            *self.inner.channel.lock().unwrap() = None;
        }
        self.inner.send_raw(&json!({"type": "packet", "data": packet})).await
    }

    /// The next event; `None` once the connection is dropped.
    pub async fn next_event(&self) -> Option<Value> {
        self.events.lock().await.recv().await
    }

    pub fn try_next_event(&self) -> Option<Value> {
        self.events.try_lock().ok()?.try_recv().ok()
    }

    pub async fn close(&self) {
        if self.inner.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.inner.send_raw(&json!({"type": "end"})).await;
        let _ = self.inner.sink.lock().await.close().await;
        if let Some(task) = self.inner.rtc_task.lock().unwrap().take() {
            task.abort();
        }
        if let Some(peer) = self.inner.peer.lock().await.clone() {
            let _ = peer.close().await;
        }
        let reader = self.reader.lock().unwrap().take();
        if let Some(reader) = reader {
            // The service closes its side after `end`; don't wait forever on a silent network.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), reader).await;
        }
        if !self.inner.ended.swap(true, Ordering::SeqCst) {
            self.inner.emit(json!({"type": "ended", "reason": "closed"}));
        }
    }
}

async fn keepalive(inner: std::sync::Weak<Inner>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        let Some(inner) = inner.upgrade() else { return };
        if inner.closed.load(Ordering::SeqCst) || inner.ended.load(Ordering::SeqCst) {
            return;
        }
        if inner.sink.lock().await.send(Message::Ping(Vec::new())).await.is_err() {
            return;
        }
    }
}

impl Inner {
    fn emit(&self, event: Value) {
        let _ = self.events.send(event);
    }

    async fn send_raw(&self, message: &Value) -> Result<(), String> {
        self.sink
            .lock()
            .await
            .send(Message::Text(message.to_string()))
            .await
            .map_err(|e| format!("連線中斷：{e}"))
    }

    fn open_channel(&self) -> Option<Arc<RTCDataChannel>> {
        self.channel.lock().unwrap().clone().filter(|c| c.ready_state() == RTCDataChannelState::Open)
    }

    fn receive_packet(&self, packet: &Value) {
        let opened = self.secure.lock().unwrap().open(packet);
        match opened {
            Ok(content) => self.emit(json!({"type": "message", "data": content})),
            Err(e @ (SessionError::NotReady | SessionError::Invalid(_))) => self.emit(json!({"type": "error", "message": e.to_string()})),
        }
    }

    async fn make_peer(self: &Arc<Self>) -> Result<Arc<RTCPeerConnection>, String> {
        let mut slot = self.peer.lock().await;
        if let Some(peer) = slot.as_ref() {
            return Ok(peer.clone());
        }
        let stun = self.stun_url.lock().unwrap().clone();
        let ice_servers = stun
            .map(|url| {
                vec![RTCIceServer {
                    urls: vec![url],
                    ..Default::default()
                }]
            })
            .unwrap_or_default();
        let api = APIBuilder::new().build();
        let peer = Arc::new(
            api.new_peer_connection(RTCConfiguration {
                ice_servers,
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?,
        );
        let weak = Arc::downgrade(self);
        peer.on_data_channel(Box::new(move |channel| {
            let weak = weak.clone();
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    inner.bind_channel(channel);
                }
            })
        }));
        let weak = Arc::downgrade(self);
        peer.on_peer_connection_state_change(Box::new(move |state| {
            let weak = weak.clone();
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    if matches!(state, RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
                        *inner.channel.lock().unwrap() = None;
                    }
                    let mode = if inner.channel.lock().unwrap().is_some() { "direct" } else { "relay" };
                    inner.emit(json!({"type": "transport", "mode": mode}));
                }
            })
        }));
        *slot = Some(peer.clone());
        Ok(peer)
    }

    fn bind_channel(self: &Arc<Self>, channel: Arc<RTCDataChannel>) {
        *self.channel.lock().unwrap() = Some(channel.clone());
        let weak = Arc::downgrade(self);
        channel.on_open(Box::new(move || {
            let weak = weak.clone();
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    inner.emit(json!({"type": "transport", "mode": "direct"}));
                }
            })
        }));
        let weak = Arc::downgrade(self);
        let bound = Arc::downgrade(&channel);
        channel.on_close(Box::new(move || {
            let (weak, bound) = (weak.clone(), bound.clone());
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    let mut slot = inner.channel.lock().unwrap();
                    if slot.as_ref().map(Arc::downgrade).is_some_and(|w| w.ptr_eq(&bound)) {
                        *slot = None;
                    }
                    drop(slot);
                    inner.emit(json!({"type": "transport", "mode": "relay"}));
                }
            })
        }));
        let weak = Arc::downgrade(self);
        channel.on_message(Box::new(move |message: DataChannelMessage| {
            let weak = weak.clone();
            Box::pin(async move {
                if let Some(inner) = weak.upgrade() {
                    let text = String::from_utf8_lossy(&message.data).into_owned();
                    inner.receive_packet(&Value::String(text));
                }
            })
        }));
        if channel.ready_state() == RTCDataChannelState::Open {
            self.emit(json!({"type": "transport", "mode": "direct"}));
        }
    }

    /// Wait for ICE gathering like aiortc, so a single offer or answer carries every candidate.
    async fn describe(&self, peer: &RTCPeerConnection, description: RTCSessionDescription) -> Result<(), String> {
        let mut gathered = peer.gathering_complete_promise().await;
        peer.set_local_description(description).await.map_err(|e| e.to_string())?;
        let _ = gathered.recv().await;
        let local = peer.local_description().await.ok_or("沒有本機描述")?;
        self.send_raw(&json!({"type": "signal", "data": {"type": local.sdp_type.to_string(), "sdp": local.sdp}}))
            .await
    }

    async fn offer_direct(self: Arc<Self>) {
        let attempt = async {
            let peer = self.make_peer().await?;
            let channel = peer.create_data_channel("visit", None).await.map_err(|e| e.to_string())?;
            self.bind_channel(channel);
            let offer = peer.create_offer(None).await.map_err(|e| e.to_string())?;
            self.describe(&peer, offer).await
        };
        if let Err(e) = attempt.await {
            self.emit(json!({"type": "transport", "mode": "relay", "reason": e}));
        }
    }

    async fn receive_signal(self: &Arc<Self>, signal: &Value) {
        let kind = signal.get("type").and_then(Value::as_str);
        if !signal.is_object() || !matches!(kind, Some("offer" | "answer")) {
            return;
        }
        let attempt = async {
            let sdp = signal.get("sdp").and_then(Value::as_str).ok_or("缺少 sdp")?.to_string();
            let peer = self.make_peer().await?;
            let remote = if kind == Some("offer") {
                RTCSessionDescription::offer(sdp)
            } else {
                RTCSessionDescription::answer(sdp)
            };
            peer.set_remote_description(remote.map_err(|e| e.to_string())?)
                .await
                .map_err(|e| e.to_string())?;
            if kind == Some("offer") {
                let answer = peer.create_answer(None).await.map_err(|e| e.to_string())?;
                self.describe(&peer, answer).await?;
            }
            Ok::<_, String>(())
        };
        if let Err(e) = attempt.await {
            self.emit(json!({"type": "transport", "mode": "relay", "reason": e}));
        }
    }
}

async fn read_loop(inner: Arc<Inner>, mut stream: SplitStream<Socket>) {
    let result: Result<(), String> = async {
        while let Some(frame) = stream.next().await {
            let raw = match frame.map_err(|e| e.to_string())? {
                Message::Text(t) => t,
                Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                Message::Close(_) => break,
                _ => continue,
            };
            let message: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            let Some(object) = message.as_object() else {
                return Err("訊息格式不正確".to_string());
            };
            let kind = object.get("type").and_then(Value::as_str).unwrap_or("").to_string();
            if matches!(kind.as_str(), "created" | "pending") {
                let mut stun = inner.stun_url.lock().unwrap();
                if stun.is_none() {
                    *stun = object.get("stun_url").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
                }
            }
            match kind.as_str() {
                "active" => {
                    inner.emit(message.clone());
                    let hello = inner.secure.lock().unwrap().hello();
                    inner.send_raw(&json!({"type": "key", "data": hello})).await?;
                    if inner.direct && inner.role == "owner" {
                        let task = tokio::spawn(inner.clone().offer_direct());
                        *inner.rtc_task.lock().unwrap() = Some(task);
                    }
                }
                "key" => {
                    let accepted = inner.secure.lock().unwrap().accept_hello(object.get("data").unwrap_or(&Value::Null));
                    match accepted {
                        Err(e) => {
                            inner.emit(json!({"type": "error", "message": e}));
                            inner.send_raw(&json!({"type": "end"})).await?;
                        }
                        Ok(()) => inner.emit(json!({"type": "ready"})),
                    }
                }
                "packet" => inner.receive_packet(object.get("data").unwrap_or(&Value::Null)),
                "signal" => {
                    if inner.direct {
                        inner.receive_signal(object.get("data").unwrap_or(&Value::Null)).await;
                    }
                }
                _ => inner.emit(message.clone()),
            }
            if kind == "ended" {
                inner.ended.store(true, Ordering::SeqCst);
                break;
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = result
        && !inner.closed.load(Ordering::SeqCst)
    {
        inner.emit(json!({"type": "error", "message": format!("連線中斷：{e}")}));
    }
    if !inner.closed.load(Ordering::SeqCst) && !inner.ended.swap(true, Ordering::SeqCst) {
        inner.emit(json!({"type": "ended", "reason": "disconnected"}));
    }
    if let Some(peer) = inner.peer.lock().await.clone() {
        let _ = peer.close().await;
    }
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn running_service(stun: Option<&str>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = crate::visit::service::create_app(crate::visit::service::monotonic(), stun.map(str::to_string));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("ws://{addr}/visit")
    }

    async fn next(c: &VisitConnection) -> Value {
        tokio::time::timeout(Duration::from_secs(8), c.next_event())
            .await
            .expect("event timeout")
            .unwrap()
    }

    async fn await_type(c: &VisitConnection, wanted: &str) -> Value {
        loop {
            let e = next(c).await;
            if e["type"] == wanted {
                return e;
            }
        }
    }

    #[tokio::test]
    async fn clients_exchange_encrypted_message_and_end_once() {
        let url = running_service(Some("stun:visit.example.org:3478")).await;
        let invitation = Invitation::create();
        let owner = VisitConnection::open(&url, invitation.clone(), "owner", None, false).await.unwrap();
        assert_eq!(next(&owner).await["type"], "created");
        assert_eq!(owner.stun_url().as_deref(), Some("stun:visit.example.org:3478"));
        let code = invitation.code().unwrap();
        let host = VisitConnection::open(&url, Invitation::from_code(&code).unwrap(), "host", None, false)
            .await
            .unwrap();
        assert_eq!(next(&owner).await["type"], "join_request");
        assert_eq!(next(&host).await["type"], "pending");
        assert_eq!(host.stun_url().as_deref(), Some("stun:visit.example.org:3478"));
        owner.confirm().await.unwrap();
        assert_eq!(next(&owner).await["type"], "waiting");
        host.confirm().await.unwrap();
        assert_eq!(next(&owner).await["type"], "active");
        assert_eq!(next(&host).await["type"], "active");
        assert_eq!(next(&owner).await["type"], "ready");
        assert_eq!(next(&host).await["type"], "ready");
        owner.send(&json!({"type": "cat", "name": "小黑"})).await.unwrap();
        assert_eq!(next(&host).await["data"], json!({"type": "cat", "name": "小黑"}));
        host.close().await;
        assert_eq!(next(&owner).await["type"], "ended");
        assert!(tokio::time::timeout(Duration::from_millis(100), owner.next_event()).await.is_err());
        owner.close().await;
    }

    #[tokio::test]
    async fn clients_use_direct_channel_on_local_network() {
        let url = running_service(None).await;
        let invitation = Invitation::create();
        let owner = VisitConnection::open(&url, invitation.clone(), "owner", None, true).await.unwrap();
        await_type(&owner, "created").await;
        let host = VisitConnection::open(&url, Invitation::from_code(&invitation.code().unwrap()).unwrap(), "host", None, true)
            .await
            .unwrap();
        await_type(&owner, "join_request").await;
        await_type(&host, "pending").await;
        owner.confirm().await.unwrap();
        host.confirm().await.unwrap();
        for c in [&owner, &host] {
            let (mut ready, mut direct) = (false, false);
            while !(ready && direct) {
                let e = next(c).await;
                ready |= e["type"] == "ready";
                direct |= e["type"] == "transport" && e["mode"] == "direct";
            }
        }
        owner.send(&json!({"type": "cat", "name": "小黑"})).await.unwrap();
        assert_eq!(await_type(&host, "message").await["data"]["name"], "小黑");
        host.close().await;
        owner.close().await;
    }
}
