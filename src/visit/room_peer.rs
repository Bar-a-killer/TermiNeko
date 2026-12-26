//! Room host handoff between prototype clients over pre-negotiated data channels.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::handoff::LEASE_SECONDS;

/// A data channel to one room member. Implementations deliver incoming text to
/// [`RoomPeer::receive`] and report closure through [`RoomPeer::channel_closed`].
pub trait RoomChannel: Send + Sync {
    fn is_open(&self) -> bool;
    fn send(&self, text: String);
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub renew: f64,
    pub retry: f64,
    pub host_silence: f64,
}

impl Default for Timing {
    fn default() -> Self {
        let renew = LEASE_SECONDS / 3.0;
        Timing {
            renew,
            retry: 3.0,
            host_silence: 2.0 * renew,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PeerError {
    /// Python's ValueError.
    Value(String),
    /// Python's RuntimeError.
    Runtime(String),
    Timeout,
    Status {
        code: u16,
        retry_after: bool,
    },
    Transport(String),
}

impl std::fmt::Display for PeerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeerError::Value(m) | PeerError::Runtime(m) | PeerError::Transport(m) => f.write_str(m),
            PeerError::Timeout => f.write_str("等待逾時"),
            PeerError::Status { code, .. } => write!(f, "目錄回應 {code}"),
        }
    }
}

#[derive(Default)]
struct Signal {
    set: Mutex<bool>,
    notify: Notify,
}

impl Signal {
    fn set(&self) {
        *self.set.lock().unwrap() = true;
        self.notify.notify_waiters();
    }

    fn is_set(&self) -> bool {
        *self.set.lock().unwrap()
    }

    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }
}

type SignalKey = (String, &'static str, i64);

struct State {
    host: String,
    members: HashSet<String>,
    term: i64,
    leaving: bool,
    standby: Option<String>,
    lease_until: f64,
    last_host_message: f64,
    local_x: Option<f64>,
    positions: BTreeMap<String, f64>,
    channels: HashMap<String, Arc<dyn RoomChannel>>,
    signals: HashMap<SignalKey, Arc<Signal>>,
}

pub struct RoomPeer {
    directory: reqwest::Client,
    base_url: String,
    pub room: String,
    secret: Vec<u8>,
    pub identity: String,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    timing: Timing,
    state: Mutex<State>,
    lease_task: Mutex<Option<JoinHandle<()>>>,
    this: Weak<RoomPeer>,
}

fn position(value: &Value) -> Option<f64> {
    // JSON numbers only (booleans are not positions), within the screen.
    value.as_f64().filter(|v| value.is_number() && (0.0..=1.0).contains(v))
}

pub fn monotonic() -> Arc<dyn Fn() -> f64 + Send + Sync> {
    let start = Instant::now();
    Arc::new(move || start.elapsed().as_secs_f64())
}

impl RoomPeer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        directory: reqwest::Client,
        base_url: &str,
        room: &str,
        secret: &[u8],
        host: &str,
        members: impl IntoIterator<Item = String>,
        clock: Arc<dyn Fn() -> f64 + Send + Sync>,
        timing: Timing,
    ) -> Arc<RoomPeer> {
        let now = clock();
        Arc::new_cyclic(|this| RoomPeer {
            directory,
            base_url: base_url.trim_end_matches('/').to_string(),
            room: room.to_string(),
            secret: secret.to_vec(),
            identity: hex::encode(Sha256::digest(secret)),
            clock,
            timing,
            state: Mutex::new(State {
                host: host.to_string(),
                members: members.into_iter().collect(),
                term: 1,
                leaving: false,
                standby: None,
                lease_until: now + LEASE_SECONDS,
                last_host_message: now,
                local_x: None,
                positions: BTreeMap::new(),
                channels: HashMap::new(),
                signals: HashMap::new(),
            }),
            lease_task: Mutex::new(None),
            this: this.clone(),
        })
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    pub fn host(&self) -> String {
        self.state.lock().unwrap().host.clone()
    }

    pub fn term(&self) -> i64 {
        self.state.lock().unwrap().term
    }

    pub fn members(&self) -> HashSet<String> {
        self.state.lock().unwrap().members.clone()
    }

    pub fn positions(&self) -> BTreeMap<String, f64> {
        self.state.lock().unwrap().positions.clone()
    }

    pub fn channel(&self, member: &str) -> Option<Arc<dyn RoomChannel>> {
        self.state.lock().unwrap().channels.get(member).cloned()
    }

    /// The caller binds a negotiated channel to its peer's known room identity.
    pub fn attach(&self, member: &str, channel: Arc<dyn RoomChannel>) -> Result<(), PeerError> {
        let mut s = self.state.lock().unwrap();
        if member == self.identity || !s.members.contains(member) || s.channels.contains_key(member) {
            return Err(PeerError::Value("無法綁定房間成員".into()));
        }
        s.channels.insert(member.to_string(), channel);
        Ok(())
    }

    pub fn channel_closed(&self, member: &str) {
        let mut s = self.state.lock().unwrap();
        let term = s.term;
        signal(&mut s, member, "host_lost", term).set();
    }

    fn send_locked(&self, s: &State, member: &str, kind: &str, fields: Value) {
        let mut message = Map::new();
        message.insert("room".into(), json!(self.room));
        message.insert("term".into(), json!(s.term));
        message.insert("kind".into(), json!(kind));
        if let Value::Object(extra) = fields {
            message.extend(extra);
        }
        if let Some(channel) = s.channels.get(member) {
            channel.send(Value::Object(message).to_string());
        }
    }

    fn snapshot_locked(&self, s: &State) {
        for member in s.members.iter().filter(|m| **m != self.identity) {
            if s.channels.get(member).is_some_and(|c| c.is_open()) {
                self.send_locked(s, member, "snapshot", json!({"positions": s.positions}));
            }
        }
    }

    pub fn move_to(&self, x: f64) -> Result<(), PeerError> {
        let mut s = self.state.lock().unwrap();
        let expired = s.host == self.identity && self.now() >= s.lease_until;
        if s.leaving || expired || position(&json!(x)).is_none() {
            return Err(PeerError::Value("現在無法更新位置".into()));
        }
        s.local_x = Some(x);
        if self.identity == s.host {
            s.positions.insert(self.identity.clone(), x);
            self.snapshot_locked(&s);
        } else if s.channels.get(&s.host).is_some_and(|c| c.is_open()) {
            let host = s.host.clone();
            self.send_locked(&s, &host, "move", json!({"x": x}));
        }
        Ok(())
    }

    pub fn receive(&self, sender: &str, payload: &str) {
        let mut s = self.state.lock().unwrap();
        if !s.members.contains(sender) || payload.len() > 8192 {
            return;
        }
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(payload) else {
            return;
        };
        if message.get("room").and_then(Value::as_str) != Some(self.room.as_str()) {
            return;
        }
        let kind = message.get("kind").and_then(Value::as_str).unwrap_or("");
        let Some(term) = message.get("term").filter(|t| t.is_i64() || t.is_u64()).and_then(Value::as_i64) else {
            return;
        };
        if kind == "claimed" && term == s.term + 1 {
            signal(&mut s, sender, "claimed", term).set();
        }
        if term != s.term {
            return;
        }
        let now = self.now();
        if sender == s.host && matches!(kind, "snapshot" | "heartbeat") {
            s.last_host_message = now;
        }
        let is_host = s.host == self.identity;
        match kind {
            "released" if sender == s.host => signal(&mut s, sender, "host_lost", term).set(),
            "following" if is_host && !s.leaving => {
                if now < s.lease_until {
                    self.send_locked(&s, sender, "snapshot", json!({"positions": s.positions}));
                }
            }
            "ready" => signal(&mut s, sender, "ready", term).set(),
            "move" if is_host && !s.leaving && now < s.lease_until => {
                if let Some(x) = message.get("x").and_then(position) {
                    s.positions.insert(sender.to_string(), x);
                    self.snapshot_locked(&s);
                }
            }
            "snapshot" if sender == s.host => {
                if let Some(Value::Object(positions)) = message.get("positions") {
                    let parsed: Option<BTreeMap<String, f64>> = positions
                        .iter()
                        .map(|(k, v)| if s.members.contains(k) { position(v).map(|x| (k.clone(), x)) } else { None })
                        .collect();
                    if let Some(parsed) = parsed {
                        s.positions = parsed;
                    }
                }
            }
            _ => {}
        }
    }

    async fn wait(&self, member: &str, kind: &'static str, term: i64, timeout: Option<f64>) -> Result<(), PeerError> {
        let event = signal(&mut self.state.lock().unwrap(), member, kind, term);
        match timeout {
            Some(t) => tokio::time::timeout(Duration::from_secs_f64(t), event.wait())
                .await
                .map_err(|_| PeerError::Timeout)?,
            None => event.wait().await,
        }
        *event.set.lock().unwrap() = false;
        Ok(())
    }

    async fn post(&self, action: &str, fields: Value) -> Result<Value, PeerError> {
        let mut body = json!({"secret": hex::encode(&self.secret), "term": self.term()});
        if let (Value::Object(b), Value::Object(f)) = (&mut body, fields) {
            b.extend(f);
        }
        let url = format!("{}/v2/rooms/{}/{action}", self.base_url, self.room);
        let response = self
            .directory
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(|e| PeerError::Transport(e.to_string()))?;
        read_json(response).await
    }

    fn check_channels(&self, include_host: bool) -> Result<(), PeerError> {
        let s = self.state.lock().unwrap();
        for member in s.members.iter().filter(|m| **m != self.identity) {
            if !include_host && *member == s.host {
                continue;
            }
            if !s.channels.get(member).is_some_and(|c| c.is_open()) {
                return Err(PeerError::Runtime("成員的 WebRTC 通道尚未就緒".into()));
            }
        }
        Ok(())
    }

    fn adopt(&self, successor: &str) {
        let mut s = self.state.lock().unwrap();
        let old = s.host.clone();
        s.members.remove(&old);
        s.positions.remove(&old);
        s.host = successor.to_string();
        s.term += 1;
        let term = s.term;
        s.signals.retain(|k, _| k.2 >= term);
    }

    pub async fn close(&self) {
        self.state.lock().unwrap().leaving = true;
        if let Some(task) = self.lease_task.lock().unwrap().take() {
            task.abort();
        }
    }

    async fn renew(&self) -> Result<(), PeerError> {
        let started = self.now();
        self.post("renew", json!({})).await?;
        self.state.lock().unwrap().lease_until = started + LEASE_SECONDS;
        Ok(())
    }

    async fn maintain_lease(self: Arc<Self>) {
        while !self.state.lock().unwrap().leaving {
            match self.renew().await {
                Err(PeerError::Status { code, .. }) if code < 500 => {
                    self.state.lock().unwrap().leaving = true;
                    return;
                }
                Ok(()) => {
                    {
                        let s = self.state.lock().unwrap();
                        for member in s.members.iter().filter(|m| **m != self.identity) {
                            if s.channels.get(member).is_some_and(|c| c.is_open()) {
                                self.send_locked(&s, member, "heartbeat", json!({}));
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs_f64(self.timing.renew)).await;
                    continue;
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs_f64(self.timing.retry)).await;
        }
    }

    fn start_lease(&self) {
        let mut task = self.lease_task.lock().unwrap();
        if task.is_none()
            && let Some(this) = self.this.upgrade()
        {
            *task = Some(tokio::spawn(this.maintain_lease()));
        }
    }

    /// Nominate the standby while the original host is still reachable.
    pub async fn arm_backup(&self, successor: &str) -> Result<(), PeerError> {
        let (host, term, standby, member) = {
            let s = self.state.lock().unwrap();
            (s.host.clone(), s.term, s.standby.clone(), s.members.contains(successor))
        };
        if self.identity != host || successor == self.identity || !member {
            return Err(PeerError::Value("無法移交房主".into()));
        }
        if standby.as_deref() != Some(successor) {
            self.wait(successor, "ready", term, Some(10.0)).await?;
            self.check_channels(true)?;
            self.post("nominate", json!({"successor": successor})).await?;
            self.state.lock().unwrap().standby = Some(successor.to_string());
            self.start_lease();
        }
        Ok(())
    }

    /// The current host may disconnect after the successor acknowledges the directory claim.
    pub async fn hand_off(&self, successor: &str) -> Result<(), PeerError> {
        self.arm_backup(successor).await?;
        self.post("release", json!({})).await?;
        let term = {
            let mut s = self.state.lock().unwrap();
            s.leaving = true;
            self.send_locked(&s, successor, "snapshot", json!({"positions": s.positions}));
            self.send_locked(&s, successor, "released", json!({}));
            s.term
        };
        self.wait(successor, "claimed", term + 1, Some(10.0)).await?;
        self.verify_host(successor).await
    }

    pub async fn take_over(&self) -> Result<(), PeerError> {
        if self.identity == self.host() {
            return Err(PeerError::Value("已是房主".into()));
        }
        self.check_channels(true)?;
        let (previous, lost) = {
            let mut s = self.state.lock().unwrap();
            let previous = s.host.clone();
            self.send_locked(&s, &previous, "ready", json!({}));
            s.last_host_message = self.now();
            let term = s.term;
            (previous.clone(), signal(&mut s, &previous, "host_lost", term))
        };
        while !lost.is_set() {
            let remaining = self.state.lock().unwrap().last_host_message + self.timing.host_silence - self.now();
            if remaining <= 0.0 {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_secs_f64(remaining), lost.wait()).await;
        }
        let result = self
            .retry_directory(true, || async {
                self.check_channels(false)?;
                self.post("claim", json!({})).await
            })
            .await?;
        if result != json!({"room": self.room, "term": self.term() + 1}) {
            return Err(PeerError::Value("接任資料不符".into()));
        }
        self.adopt(&self.identity);
        {
            let mut s = self.state.lock().unwrap();
            if let Some(x) = s.local_x {
                s.positions.insert(self.identity.clone(), x);
            }
            s.lease_until = 0.0;
        }
        self.retry_directory(false, || self.renew()).await?;
        self.start_lease();
        let s = self.state.lock().unwrap();
        for member in s.members.iter().filter(|m| **m != self.identity) {
            self.send_locked(&s, member, "claimed", json!({}));
        }
        if s.channels.get(&previous).is_some_and(|c| c.is_open()) {
            self.send_locked(&s, &previous, "claimed", json!({}));
        }
        Ok(())
    }

    async fn retry_directory<T, F, Fut>(&self, wait_for_lease: bool, operation: F) -> Result<T, PeerError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, PeerError>>,
    {
        loop {
            match operation().await {
                Ok(v) => return Ok(v),
                Err(PeerError::Status { code, retry_after }) => {
                    let active_lease = wait_for_lease && code == 409 && retry_after;
                    if code < 500 && !active_lease {
                        return Err(PeerError::Status { code, retry_after });
                    }
                }
                Err(PeerError::Transport(_)) => {}
                Err(other) => return Err(other),
            }
            tokio::time::sleep(Duration::from_secs_f64(self.timing.retry)).await;
        }
    }

    async fn verify_host(&self, successor: &str) -> Result<(), PeerError> {
        let url = format!("{}/v2/rooms/{}", self.base_url, self.room);
        let response = self.directory.get(url).send().await.map_err(|e| PeerError::Transport(e.to_string()))?;
        let body = read_json(response).await?;
        if body != json!({"room": self.room, "term": self.term() + 1, "host": successor}) {
            return Err(PeerError::Value("目錄尚未確認新房主".into()));
        }
        Ok(())
    }

    pub async fn follow_handoff(&self, successor: &str) -> Result<(), PeerError> {
        let term = self.term();
        self.wait(successor, "claimed", term + 1, None).await?;
        self.retry_directory(false, || self.verify_host(successor)).await?;
        self.adopt(successor);
        let s = self.state.lock().unwrap();
        self.send_locked(&s, successor, "following", json!({}));
        if let Some(x) = s.local_x {
            self.send_locked(&s, successor, "move", json!({"x": x}));
        }
        Ok(())
    }
}

async fn read_json(response: reqwest::Response) -> Result<Value, PeerError> {
    let status = response.status();
    if !status.is_success() {
        let retry_after = response.headers().contains_key(reqwest::header::RETRY_AFTER);
        return Err(PeerError::Status {
            code: status.as_u16(),
            retry_after,
        });
    }
    response.json().await.map_err(|e| PeerError::Transport(e.to_string()))
}

fn signal(s: &mut State, member: &str, kind: &'static str, term: i64) -> Arc<Signal> {
    s.signals.entry((member.to_string(), kind, term)).or_default().clone()
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::mpsc;

    struct MemChannel {
        open: Arc<AtomicBool>,
        tx: mpsc::UnboundedSender<String>,
    }

    impl RoomChannel for MemChannel {
        fn is_open(&self) -> bool {
            self.open.load(Ordering::SeqCst)
        }

        fn send(&self, text: String) {
            if self.is_open() {
                let _ = self.tx.send(text);
            }
        }
    }

    struct Link {
        open: Arc<AtomicBool>,
        a: Arc<RoomPeer>,
        b: Arc<RoomPeer>,
    }

    impl Link {
        fn close(&self) {
            self.open.store(false, Ordering::SeqCst);
            self.a.channel_closed(&self.b.identity);
            self.b.channel_closed(&self.a.identity);
        }
    }

    fn channel(open: &Arc<AtomicBool>, from: &Arc<RoomPeer>, to: &Arc<RoomPeer>) -> Arc<MemChannel> {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let (to, sender) = (to.clone(), from.identity.clone());
        tokio::spawn(async move {
            while let Some(text) = rx.recv().await {
                to.receive(&sender, &text);
            }
        });
        Arc::new(MemChannel { open: open.clone(), tx })
    }

    fn connect(a: &Arc<RoomPeer>, b: &Arc<RoomPeer>) -> Link {
        let open = Arc::new(AtomicBool::new(true));
        a.attach(&b.identity, channel(&open, a, b)).unwrap();
        b.attach(&a.identity, channel(&open, b, a)).unwrap();
        Link {
            open,
            a: a.clone(),
            b: b.clone(),
        }
    }

    async fn until(predicate: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !predicate() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("condition not reached");
    }

    type Log = Arc<Mutex<Vec<(String, u16, f64)>>>;

    struct Directory {
        url: String,
        clock: Arc<Mutex<f64>>,
        outage: Arc<Mutex<HashSet<String>>>,
        log: Log,
        /// Fail every renew after the first with 503.
        partition: Arc<AtomicBool>,
    }

    async fn directory() -> Directory {
        use axum::extract::Request;
        use axum::middleware::Next;
        use axum::response::IntoResponse;
        let clock = Arc::new(Mutex::new(1000.0));
        let outage: Arc<Mutex<HashSet<String>>> = Arc::default();
        let log: Log = Arc::default();
        let partition = Arc::new(AtomicBool::new(false));
        let renewed = Arc::new(AtomicBool::new(false));
        let c = clock.clone();
        let app = crate::visit::handoff::create_directory(move || *c.lock().unwrap());
        let (o, l, c, p, r) = (outage.clone(), log.clone(), clock.clone(), partition.clone(), renewed.clone());
        let app = app.layer(axum::middleware::from_fn(move |request: Request, next: Next| {
            let (o, l, c, p, r) = (o.clone(), l.clone(), c.clone(), p.clone(), r.clone());
            async move {
                let action = if request.method() == "POST" {
                    request.uri().path().rsplit('/').next().unwrap_or("").to_string()
                } else {
                    "lookup".into()
                };
                let blocked = o.lock().unwrap().contains(&action) || (p.load(Ordering::SeqCst) && action == "renew" && r.swap(true, Ordering::SeqCst));
                let response = if blocked {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
                } else {
                    next.run(request).await
                };
                l.lock().unwrap().push((action, response.status().as_u16(), *c.lock().unwrap()));
                response
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Directory {
            url,
            clock,
            outage,
            log,
            partition,
        }
    }

    impl Directory {
        fn seen(&self, action: &str, status: u16, at: Option<f64>) -> bool {
            self.log
                .lock()
                .unwrap()
                .iter()
                .any(|(a, s, t)| a == action && *s == status && at.is_none_or(|at| *t == at))
        }

        fn now(&self) -> f64 {
            *self.clock.lock().unwrap()
        }

        fn advance(&self, dt: f64) {
            *self.clock.lock().unwrap() += dt;
        }
    }

    async fn players(d: &Directory, clock: Arc<dyn Fn() -> f64 + Send + Sync>, timing: Timing) -> [Arc<RoomPeer>; 3] {
        use rand::RngCore;
        let keys: Vec<Vec<u8>> = (0..3)
            .map(|_| {
                let mut k = vec![0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut k);
                k
            })
            .collect();
        let ids: Vec<String> = keys.iter().map(|k| hex::encode(Sha256::digest(k))).collect();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let created: Value = client
            .post(format!("{}/v2/rooms", d.url))
            .json(&json!({"fingerprint": ids[0]}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let room = created["room"].as_str().unwrap().to_string();
        let make = |k: &Vec<u8>| RoomPeer::new(client.clone(), &d.url, &room, k, &ids[0], ids.clone(), clock.clone(), timing);
        [make(&keys[0]), make(&keys[1]), make(&keys[2])]
    }

    fn positions(pairs: &[(&Arc<RoomPeer>, f64)]) -> BTreeMap<String, f64> {
        pairs.iter().map(|(p, x)| (p.identity.clone(), *x)).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn three_peers_keep_exchanging_positions_after_host_leaves() {
        let d = directory().await;
        let [host, backup, guest] = players(&d, monotonic(), Timing::default()).await;
        let first = connect(&host, &backup);
        let second = connect(&host, &guest);
        backup.move_to(0.2).unwrap();
        guest.move_to(0.3).unwrap();
        let expected = positions(&[(&backup, 0.2), (&guest, 0.3)]);
        until(|| [&host, &backup, &guest].iter().all(|p| p.positions() == expected)).await;

        assert!(matches!(backup.take_over().await, Err(PeerError::Runtime(m)) if m.contains("尚未就緒")));
        connect(&backup, &guest);
        let standby = guest.channel(&backup.identity).unwrap();
        // An announcement over a real channel alone cannot authorize promotion.
        backup
            .channel(&guest.identity)
            .unwrap()
            .send(json!({"room": host.room, "kind": "claimed", "term": 2}).to_string());
        assert!(matches!(guest.follow_handoff(&backup.identity).await, Err(PeerError::Value(m)) if m.contains("目錄")));
        assert_eq!(guest.host(), host.identity);

        let (a, b, c) = tokio::join!(host.hand_off(&backup.identity), backup.take_over(), guest.follow_handoff(&backup.identity));
        a.unwrap();
        b.unwrap();
        c.unwrap();
        first.close();
        second.close();
        assert!(Arc::ptr_eq(&guest.channel(&backup.identity).unwrap(), &standby) && standby.is_open());
        assert_eq!((guest.term(), backup.term()), (2, 2));
        assert_eq!((guest.host(), backup.host()), (backup.identity.clone(), backup.identity.clone()));
        let members: HashSet<String> = [guest.identity.clone(), backup.identity.clone()].into();
        assert_eq!((guest.members(), backup.members()), (members.clone(), members));
        assert_eq!(guest.positions(), expected);
        assert_eq!(backup.positions(), expected);
        guest.move_to(0.76).unwrap();
        backup.move_to(0.84).unwrap();
        let expected = positions(&[(&guest, 0.76), (&backup, 0.84)]);
        until(|| guest.positions() == expected && backup.positions() == expected).await;
        for p in [&host, &backup, &guest] {
            p.close().await;
        }
    }

    async fn abrupt_host_loss(silent: bool) {
        let d = directory().await;
        let timing = Timing {
            renew: 0.12,
            retry: 0.04,
            host_silence: 0.4,
        };
        let [host, backup, guest] = players(&d, monotonic(), timing).await;
        let first = connect(&host, &backup);
        let second = connect(&host, &guest);
        connect(&backup, &guest);
        guest.move_to(0.25).unwrap();
        until(|| backup.positions().get(&guest.identity) == Some(&0.25)).await;
        let election = tokio::spawn({
            let b = backup.clone();
            async move { b.take_over().await }
        });
        let follower = tokio::spawn({
            let (g, id) = (guest.clone(), backup.identity.clone());
            async move { g.follow_handoff(&id).await }
        });
        host.arm_backup(&backup.identity).await.unwrap();
        if !silent {
            // Only the host/backup link has failed. The host still serves the guest.
            first.close();
            until(|| d.seen("claim", 409, None)).await;
            d.advance(LEASE_SECONDS - 1.0);
            until(|| d.seen("renew", 200, Some(d.now()))).await;
            d.advance(2.0); // Past the initial lease, within the renewed one.
            until(|| d.seen("claim", 409, Some(d.now()))).await;
            guest.move_to(0.5).unwrap();
            until(|| host.positions().get(&guest.identity) == Some(&0.5)).await;
            assert_eq!((guest.host(), backup.host()), (host.identity.clone(), host.identity.clone()));
            second.close();
        }
        // No release request. In the silent case the channel stays open but the host stops all activity.
        host.close().await;
        d.outage.lock().unwrap().extend(["claim".to_string(), "lookup".to_string()]);
        d.advance(LEASE_SECONDS);
        until(|| d.seen("claim", 503, Some(d.now()))).await;
        assert_eq!((backup.term(), guest.term()), (1, 1));
        assert!(!election.is_finished() && !follower.is_finished());
        d.outage.lock().unwrap().remove("claim");
        until(|| d.seen("lookup", 503, Some(d.now()))).await;
        assert_eq!((backup.term(), guest.term()), (2, 1));
        d.outage.lock().unwrap().clear();
        let (e, f) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(election, follower) })
            .await
            .unwrap();
        e.unwrap().unwrap();
        f.unwrap().unwrap();
        assert_eq!((guest.host(), backup.host()), (backup.identity.clone(), backup.identity.clone()));
        assert_eq!((guest.term(), backup.term()), (2, 2));
        let last_x = if silent { 0.25 } else { 0.5 };
        until(|| guest.positions().get(&guest.identity) == Some(&last_x) && backup.positions().get(&guest.identity) == Some(&last_x)).await;
        assert!(!d.log.lock().unwrap().iter().any(|(a, _, _)| a == "release"));
        if silent {
            // Delayed old-term traffic over the still-open connection.
            host.channel(&guest.identity)
                .unwrap()
                .send(json!({"room": host.room, "term": 1, "kind": "snapshot", "positions": {host.identity.clone(): 0.9}}).to_string());
        }
        guest.move_to(0.73).unwrap();
        backup.move_to(0.81).unwrap();
        let expected = positions(&[(&guest, 0.73), (&backup, 0.81)]);
        until(|| guest.positions() == expected && backup.positions() == expected).await;
        for p in [&backup, &guest] {
            p.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn abrupt_host_loss_after_channel_loss() {
        abrupt_host_loss(false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn abrupt_host_loss_without_heartbeats() {
        abrupt_host_loss(true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn partitioned_host_stops_sending_after_lease_expires() {
        let d = directory().await;
        d.partition.store(true, Ordering::SeqCst);
        let shared = d.clock.clone();
        let clock: Arc<dyn Fn() -> f64 + Send + Sync> = Arc::new(move || *shared.lock().unwrap());
        let [host, backup, guest] = players(
            &d,
            clock,
            Timing {
                renew: 0.05,
                retry: 0.05,
                host_silence: 2.0 * LEASE_SECONDS / 3.0,
            },
        )
        .await;
        connect(&host, &backup);
        connect(&host, &guest);
        connect(&backup, &guest);
        let election = tokio::spawn({
            let b = backup.clone();
            async move { b.take_over().await }
        });
        host.arm_backup(&backup.identity).await.unwrap();
        until(|| d.seen("renew", 503, None)).await;
        d.advance(LEASE_SECONDS - 1.0);
        host.move_to(0.4).unwrap();
        until(|| guest.positions().get(&host.identity) == Some(&0.4)).await;
        d.advance(1.0);
        assert!(matches!(host.move_to(0.6), Err(PeerError::Value(m)) if m.contains("無法更新")));
        assert_eq!(guest.positions()[&host.identity], 0.4);
        election.abort();
        for p in [&host, &backup, &guest] {
            p.close().await;
        }
    }
}
