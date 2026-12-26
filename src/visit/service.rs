//! Small, content-blind invitation and relay service for remote visits.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

use super::broker::{Broker, Outgoing, Peer};

pub const MAX_MESSAGE_BYTES: usize = 3_000_000;

struct Shared {
    broker: Mutex<Broker>,
    peers: std::sync::Mutex<HashMap<Peer, mpsc::UnboundedSender<String>>>,
    next: AtomicU64,
}

impl Shared {
    fn deliver(&self, outgoing: Outgoing) {
        let peers = self.peers.lock().unwrap();
        for (peer, message) in outgoing {
            if let Some(tx) = peers.get(&peer) {
                let _ = tx.send(message.to_string());
            }
        }
    }
}

pub fn create_app(now: impl Fn() -> f64 + Send + Sync + 'static, stun_url: Option<String>) -> Router {
    let shared = Arc::new(Shared {
        broker: Mutex::new(Broker::new(now, stun_url)),
        peers: std::sync::Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
    });
    Router::new()
        .route("/health", get(|| async { axum::Json(json!({"status": "ok"})) }))
        .route("/visit", get(upgrade))
        .with_state(shared)
}

/// Seconds since the service started (Python used `time.monotonic`).
pub fn monotonic() -> impl Fn() -> f64 + Send + Sync + 'static {
    let start = Instant::now();
    move || start.elapsed().as_secs_f64()
}

async fn upgrade(State(shared): State<Arc<Shared>>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| visit(shared, socket))
}

async fn visit(shared: Arc<Shared>, mut socket: WebSocket) {
    let id = shared.next.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    shared.peers.lock().unwrap().insert(id, tx);
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    // Binary frames, invalid JSON, close frames and errors end the connection.
                    _ => break,
                };
                let Ok(message) = serde_json::from_str::<Value>(&text) else { break };
                let outgoing = shared.broker.lock().await.handle(id, &message);
                shared.deliver(outgoing);
            }
            Some(out) = rx.recv() => {
                if socket.send(Message::Text(out)).await.is_err() {
                    break;
                }
            }
        }
    }
    let outgoing = shared.broker.lock().await.disconnect(id);
    shared.peers.lock().unwrap().remove(&id);
    shared.deliver(outgoing);
    let _ = socket.close().await;
}

const USAGE: &str = "usage: neko-visit-service [-h] [--host HOST] [--port PORT] [--stun STUN]";

#[derive(Debug, PartialEq)]
pub struct Options {
    pub host: String,
    pub port: u16,
    pub stun: Option<String>,
}

/// Railway-style deployments provide `PORT` and expect the service on every interface.
pub fn parse_args(args: &[String], port_env: Option<String>, stun_env: Option<String>) -> Result<Options, (i32, String)> {
    let railway = port_env.filter(|p| !p.is_empty());
    let mut options = Options {
        host: if railway.is_some() { "0.0.0.0".into() } else { "127.0.0.1".into() },
        port: 8765,
        stun: stun_env,
    };
    if let Some(p) = &railway {
        options.port = p.trim().parse().map_err(|_| (1, format!("PORT 不是有效的連接埠：{p}")))?;
    }
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        if matches!(flag, "-h" | "--help") {
            return Err((
                0,
                format!(
                    "{USAGE}\n\nTemiNeko 遠端拜訪連線服務\n\noptions:\n  -h, --help   show this help message and exit\n  --host HOST\n  --port PORT\n  --stun STUN"
                ),
            ));
        }
        if !matches!(flag, "--host" | "--port" | "--stun") {
            return Err((2, format!("{USAGE}\nneko-visit-service: error: unrecognized arguments: {a}")));
        }
        let Some(value) = inline.or_else(|| it.next().cloned()) else {
            return Err((2, format!("{USAGE}\nneko-visit-service: error: argument {flag}: expected one argument")));
        };
        match flag {
            "--host" => options.host = value,
            "--stun" => options.stun = Some(value),
            _ => {
                options.port = value
                    .trim()
                    .parse()
                    .map_err(|_| (2, format!("{USAGE}\nneko-visit-service: error: argument --port: invalid int value: '{value}'")))?
            }
        }
    }
    Ok(options)
}

pub fn main(args: &[String]) -> i32 {
    let options = match parse_args(args, std::env::var("PORT").ok(), std::env::var("NEKO_VISIT_STUN").ok()) {
        Ok(o) => o,
        Err((code, text)) => {
            if code == 0 {
                println!("{text}");
            } else {
                eprintln!("{text}");
            }
            return code;
        }
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("neko-visit-service: {e}");
            return 1;
        }
    };
    runtime.block_on(async move {
        let Options { host, port, stun } = options;
        let listener = match tokio::net::TcpListener::bind((host.as_str(), port)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("neko-visit-service: 無法監聽 {host}:{port}：{e}");
                return 1;
            }
        };
        eprintln!("neko-visit-service 在 {host}:{port} 上執行");
        match axum::serve(listener, create_app(monotonic(), stun)).await {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("neko-visit-service: {e}");
                1
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_uses_railway_port() {
        let o = parse_args(&[], Some("4321".into()), None).unwrap();
        assert_eq!(
            o,
            Options {
                host: "0.0.0.0".into(),
                port: 4321,
                stun: None
            }
        );
        let o = parse_args(&["--port".into(), "9000".into(), "--stun=stun:x:3478".into()], None, None).unwrap();
        assert_eq!(
            o,
            Options {
                host: "127.0.0.1".into(),
                port: 9000,
                stun: Some("stun:x:3478".into())
            }
        );
        assert_eq!(parse_args(&["--bogus".into()], None, None).unwrap_err().0, 2);
    }

    #[tokio::test]
    async fn relays_over_real_websockets() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as M;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, create_app(|| 0.0, None)).await.unwrap() });
        let url = format!("ws://{addr}/visit");
        let (mut owner, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let (mut host, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        async fn next(ws: &mut (impl StreamExt<Item = Result<M, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> Value {
            loop {
                if let M::Text(t) = ws.next().await.unwrap().unwrap() {
                    return serde_json::from_str(&t).unwrap();
                }
            }
        }
        let room = "0123456789abcdef0123456789abcdef";
        owner.send(M::Text(json!({"type": "create", "room": room}).to_string())).await.unwrap();
        assert_eq!(next(&mut owner).await["type"], "created");
        host.send(M::Text(json!({"type": "join", "room": room}).to_string())).await.unwrap();
        assert_eq!(next(&mut owner).await["type"], "join_request");
        assert_eq!(next(&mut host).await["type"], "pending");
        for ws in [&mut owner, &mut host] {
            ws.send(M::Text(json!({"type": "confirm"}).to_string())).await.unwrap();
        }
        assert_eq!(next(&mut owner).await["type"], "waiting");
        assert_eq!(next(&mut owner).await["type"], "active");
        assert_eq!(next(&mut host).await["type"], "active");
        owner
            .send(M::Text(json!({"type": "packet", "data": "opaque-ciphertext"}).to_string()))
            .await
            .unwrap();
        assert_eq!(next(&mut host).await, json!({"type": "packet", "data": "opaque-ciphertext"}));
        host.close(None).await.unwrap();
        assert_eq!(next(&mut owner).await["type"], "ended");
    }
}
