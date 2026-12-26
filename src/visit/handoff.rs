//! Single-process room directory prototype for host handoff (loopback only).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rand::RngCore;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const LEASE_SECONDS: f64 = 90.0;
pub const RECOVERY_SECONDS: f64 = 90.0;
pub const MAX_ROOMS: usize = 128;

#[derive(Debug)]
pub struct HttpError {
    pub status: StatusCode,
    pub detail: Value,
    pub retry_after: bool,
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let mut response = (self.status, axum::Json(json!({"detail": self.detail}))).into_response();
        if self.retry_after {
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("3"));
        }
        response
    }
}

fn fail(status: u16, message: &str) -> HttpError {
    HttpError {
        status: StatusCode::from_u16(status).unwrap(),
        detail: json!(message),
        retry_after: false,
    }
}

fn is_hex_key(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn fingerprint(secret_hex: &str) -> String {
    hex::encode(Sha256::digest(hex::decode(secret_hex).unwrap_or_default()))
}

struct Body(Map<String, Value>, Vec<Value>);

impl Body {
    fn parse(bytes: &Bytes) -> Result<Body, HttpError> {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(Value::Object(m)) => Ok(Body(m, Vec::new())),
            Ok(other) => Err(HttpError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                detail: json!([{"type": "model_attributes_type", "loc": ["body"], "msg": "Input should be a valid dictionary or object to extract fields from", "input": other}]),
                retry_after: false,
            }),
            Err(_) if bytes.is_empty() => Err(HttpError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                detail: json!([{"type": "missing", "loc": ["body"], "msg": "Field required", "input": null}]),
                retry_after: false,
            }),
            Err(e) => Err(HttpError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                detail: json!([{"type": "json_invalid", "loc": ["body", e.column().saturating_sub(1)], "msg": "JSON decode error", "input": {}}]),
                retry_after: false,
            }),
        }
    }

    fn error(&mut self, kind: &str, field: &str, msg: &str, input: Value) {
        self.1.push(json!({"type": kind, "loc": ["body", field], "msg": msg, "input": input}));
    }

    fn key(&mut self, field: &str) -> String {
        match self.0.get(field).cloned() {
            None => {
                self.error("missing", field, "Field required", Value::Null);
                String::new()
            }
            Some(Value::String(s)) if is_hex_key(&s) => s,
            Some(Value::String(s)) if s.chars().count() != 64 => {
                let (kind, msg) = if s.chars().count() < 64 {
                    ("string_too_short", "String should have at least 64 characters")
                } else {
                    ("string_too_long", "String should have at most 64 characters")
                };
                self.error(kind, field, msg, json!(s));
                String::new()
            }
            Some(Value::String(s)) => {
                self.error("string_pattern_mismatch", field, "String should match pattern '^[0-9a-f]{64}$'", json!(s));
                String::new()
            }
            Some(other) => {
                self.error("string_type", field, "Input should be a valid string", other);
                String::new()
            }
        }
    }

    /// `term: int = Field(ge=1, strict=True)`
    fn term(&mut self) -> i64 {
        match self.0.get("term").cloned() {
            None => {
                self.error("missing", "term", "Field required", Value::Null);
                0
            }
            Some(Value::Number(n)) if n.is_i64() || n.is_u64() => match n.as_i64() {
                Some(t) if t >= 1 => t,
                _ => {
                    self.1.push(json!({"type": "greater_than_equal", "loc": ["body", "term"], "msg": "Input should be greater than or equal to 1", "input": n, "ctx": {"ge": 1}}));
                    0
                }
            },
            Some(other) => {
                self.error("int_type", "term", "Input should be a valid integer", other);
                0
            }
        }
    }

    fn finish(self) -> Result<(), HttpError> {
        if self.1.is_empty() {
            Ok(())
        } else {
            Err(HttpError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                detail: Value::Array(self.1),
                retry_after: false,
            })
        }
    }
}

struct Authority {
    term: i64,
    secret: String,
}

impl Authority {
    fn read(bytes: &Bytes, successor: bool) -> Result<(Authority, String), HttpError> {
        let mut body = Body::parse(bytes)?;
        let term = body.term();
        let secret = body.key("secret");
        let next = if successor { body.key("successor") } else { String::new() };
        body.finish()?;
        Ok((Authority { term, secret }, next))
    }

    fn fingerprint(&self) -> String {
        fingerprint(&self.secret)
    }
}

#[derive(Debug, Clone)]
struct Room {
    host: String,
    expires: f64,
    term: i64,
    successor: Option<String>,
}

impl Room {
    fn check_host(&self, auth: &Authority, now: f64) -> Result<(), HttpError> {
        if self.term != auth.term || now >= self.expires {
            return Err(fail(409, "房主任期已失效"));
        }
        if !bool::from(self.host.as_bytes().ct_eq(auth.fingerprint().as_bytes())) {
            return Err(fail(403, "沒有房主權限"));
        }
        Ok(())
    }
}

struct Directory {
    now: Box<dyn Fn() -> f64 + Send + Sync>,
    rooms: Mutex<HashMap<String, Room>>,
}

type Shared = Arc<Directory>;
type Reply = Result<(StatusCode, axum::Json<Value>), HttpError>;

fn ok(v: Value) -> Reply {
    Ok((StatusCode::OK, axum::Json(v)))
}

impl Directory {
    fn find<'a>(&self, rooms: &'a mut HashMap<String, Room>, room_id: &str) -> Result<&'a mut Room, HttpError> {
        let now = (self.now)();
        match rooms.get_mut(room_id) {
            Some(room) if now < room.expires + RECOVERY_SECONDS => Ok(room),
            _ => Err(fail(404, "房間已結束")),
        }
    }
}

async fn create(State(d): State<Shared>, bytes: Bytes) -> Reply {
    let mut body = Body::parse(&bytes)?;
    let key = body.key("fingerprint");
    body.finish()?;
    let timestamp = (d.now)();
    let mut rooms = d.rooms.lock().unwrap();
    rooms.retain(|_, room| timestamp < room.expires + RECOVERY_SECONDS);
    if rooms.len() >= MAX_ROOMS {
        return Err(fail(503, "房間目錄已滿"));
    }
    let mut id = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut id);
    let room_id = hex::encode(id);
    rooms.insert(
        room_id.clone(),
        Room {
            host: key,
            expires: timestamp + LEASE_SECONDS,
            term: 1,
            successor: None,
        },
    );
    Ok((StatusCode::CREATED, axum::Json(json!({"room": room_id, "term": 1}))))
}

async fn current_host(State(d): State<Shared>, Path(room_id): Path<String>) -> Reply {
    let mut rooms = d.rooms.lock().unwrap();
    let room = d.find(&mut rooms, &room_id)?;
    if (d.now)() >= room.expires {
        return Err(fail(409, "正在等待備援接任"));
    }
    ok(json!({"room": room_id, "term": room.term, "host": room.host}))
}

async fn renew(State(d): State<Shared>, Path(room_id): Path<String>, bytes: Bytes) -> Reply {
    let (auth, _) = Authority::read(&bytes, false)?;
    let mut rooms = d.rooms.lock().unwrap();
    let room = d.find(&mut rooms, &room_id)?;
    room.check_host(&auth, (d.now)())?;
    room.expires = (d.now)() + LEASE_SECONDS;
    ok(json!({"term": room.term}))
}

async fn nominate(State(d): State<Shared>, Path(room_id): Path<String>, bytes: Bytes) -> Reply {
    let (auth, successor) = Authority::read(&bytes, true)?;
    let mut rooms = d.rooms.lock().unwrap();
    let room = d.find(&mut rooms, &room_id)?;
    room.check_host(&auth, (d.now)())?;
    if successor == room.host {
        return Err(fail(409, "請指定另一位玩家接任"));
    }
    room.successor = Some(successor);
    ok(json!({"term": room.term}))
}

async fn release(State(d): State<Shared>, Path(room_id): Path<String>, bytes: Bytes) -> Reply {
    let (auth, _) = Authority::read(&bytes, false)?;
    let mut rooms = d.rooms.lock().unwrap();
    let room = d.find(&mut rooms, &room_id)?;
    room.check_host(&auth, (d.now)())?;
    if room.successor.is_none() {
        return Err(fail(409, "尚未指定備援房主"));
    }
    room.expires = (d.now)();
    ok(json!({"term": room.term}))
}

async fn claim(State(d): State<Shared>, Path(room_id): Path<String>, bytes: Bytes) -> Reply {
    let (auth, _) = Authority::read(&bytes, false)?;
    let mut rooms = d.rooms.lock().unwrap();
    let room = d.find(&mut rooms, &room_id)?;
    let candidate = auth.fingerprint();
    let now = (d.now)();
    if room.term == auth.term + 1 && room.host == candidate && now < room.expires {
        return ok(json!({"room": room_id, "term": room.term})); // The previous reply may have been lost.
    }
    if room.term != auth.term {
        return Err(fail(409, "任期已更新"));
    }
    if room.successor.as_deref() != Some(candidate.as_str()) {
        return Err(fail(403, "只有指定的備援房主能接任"));
    }
    if now < room.expires {
        return Err(HttpError {
            retry_after: true,
            ..fail(409, "房主仍在任內")
        });
    }
    room.host = candidate;
    room.term += 1;
    room.successor = None;
    room.expires = now + LEASE_SECONDS;
    ok(json!({"room": room_id, "term": room.term}))
}

pub fn create_directory(now: impl Fn() -> f64 + Send + Sync + 'static) -> Router {
    let shared = Arc::new(Directory {
        now: Box::new(now),
        rooms: Mutex::new(HashMap::new()),
    });
    Router::new()
        .route("/v2/rooms", post(create))
        .route("/v2/rooms/:room", get(current_host))
        .route("/v2/rooms/:room/renew", post(renew))
        .route("/v2/rooms/:room/nominate", post(nominate))
        .route("/v2/rooms/:room/release", post(release))
        .route("/v2/rooms/:room/claim", post(claim))
        .fallback(|| async { fail(404, "Not Found") })
        .with_state(shared)
}

/// Run the prototype directory on loopback; it keeps rooms in memory in one process.
pub fn main(args: &[String]) -> i32 {
    let mut port: u16 = 8766;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match (arg.as_str(), it.as_slice().first()) {
            ("--port", Some(value)) => match value.parse() {
                Ok(p) => {
                    port = p;
                    it.next();
                }
                Err(_) => {
                    eprintln!("neko-visit-handoff: 無效的埠號 {value}");
                    return 2;
                }
            },
            _ => {
                eprintln!("用法：neko-visit-handoff [--port 埠號]");
                return 2;
            }
        }
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("neko-visit-handoff: {e}");
            return 1;
        }
    };
    runtime.block_on(async move {
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("neko-visit-handoff: 無法監聽 127.0.0.1:{port}：{e}");
                return 1;
            }
        };
        eprintln!("neko-visit-handoff 在 127.0.0.1:{port} 上執行");
        match axum::serve(listener, create_directory(crate::visit::service::monotonic())).await {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("neko-visit-handoff: {e}");
                1
            }
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::body::Body as AxBody;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    pub fn credential() -> (Value, String) {
        let mut secret = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let secret = hex::encode(secret);
        let key = fingerprint(&secret);
        (json!({"term": 1, "secret": secret}), key)
    }

    fn with(base: &Value, extra: Value) -> Value {
        let mut m = base.as_object().unwrap().clone();
        m.extend(extra.as_object().unwrap().clone());
        Value::Object(m)
    }

    async fn post_json(app: &Router, uri: &str, body: &Value) -> (u16, Value) {
        let req = Request::post(uri)
            .header("content-type", "application/json")
            .body(AxBody::from(body.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let code = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn clock() -> (Arc<Mutex<f64>>, Router) {
        let c = Arc::new(Mutex::new(1000.0));
        let c2 = c.clone();
        (c, create_directory(move || *c2.lock().unwrap()))
    }

    async fn takeover(graceful: bool) {
        let (clock, app) = clock();
        let (host, host_key) = credential();
        let (backup, backup_key) = credential();
        let (stranger, stranger_key) = credential();
        let (code, created) = post_json(&app, "/v2/rooms", &json!({"fingerprint": host_key})).await;
        assert_eq!(code, 201);
        let room_id = created["room"].as_str().unwrap().to_string();
        let url = format!("/v2/rooms/{room_id}");
        let p = |suffix: &str| format!("{url}{suffix}");
        assert_eq!(post_json(&app, &p("/release"), &host).await.0, 409);
        assert_eq!(
            post_json(&app, &p("/nominate"), &with(&stranger, json!({"successor": stranger_key}))).await.0,
            403
        );
        for key in [&stranger_key, &backup_key] {
            assert_eq!(post_json(&app, &p("/nominate"), &with(&host, json!({"successor": key}))).await.0, 200);
        }
        assert_eq!(post_json(&app, &p("/claim"), &backup).await.0, 409);
        if graceful {
            assert_eq!(post_json(&app, &p("/release"), &host).await.0, 200);
        } else {
            *clock.lock().unwrap() += LEASE_SECONDS - 1.0;
            assert_eq!(post_json(&app, &p("/renew"), &host).await.0, 200);
            *clock.lock().unwrap() += LEASE_SECONDS - 1.0;
            assert_eq!(post_json(&app, &p("/claim"), &backup).await.0, 409);
            *clock.lock().unwrap() += 1.0;
        }
        assert_eq!(post_json(&app, &p("/renew"), &host).await.0, 409);
        assert_eq!(post_json(&app, &p("/claim"), &stranger).await.0, 403);
        let claim_url = p("/claim");
        let (a, b) = tokio::join!(post_json(&app, &claim_url, &backup), post_json(&app, &claim_url, &backup));
        assert_eq!(a.1, json!({"room": room_id, "term": 2}));
        assert_eq!(b.1, json!({"room": room_id, "term": 2}));
        assert_eq!(post_json(&app, &p("/renew"), &host).await.0, 409);
        assert_eq!(post_json(&app, &p("/renew"), &with(&host, json!({"term": 2}))).await.0, 403);
        assert_eq!(post_json(&app, &p("/renew"), &with(&backup, json!({"term": 2}))).await.0, 200);
        assert_eq!(post_json(&app, &p("/release"), &with(&backup, json!({"term": 2}))).await.0, 409);
    }

    #[tokio::test]
    async fn only_nominated_player_can_take_over_after_leave() {
        takeover(true).await;
    }

    #[tokio::test]
    async fn only_nominated_player_can_take_over_after_lease_timeout() {
        takeover(false).await;
    }

    #[tokio::test]
    async fn expired_room_cannot_be_revived() {
        let (clock, app) = clock();
        let (host, host_key) = credential();
        let (backup, backup_key) = credential();
        let room_id = post_json(&app, "/v2/rooms", &json!({"fingerprint": host_key})).await.1["room"]
            .as_str()
            .unwrap()
            .to_string();
        let url = format!("/v2/rooms/{room_id}");
        assert_eq!(
            post_json(&app, &format!("{url}/nominate"), &with(&host, json!({"successor": backup_key})))
                .await
                .0,
            200
        );
        *clock.lock().unwrap() += LEASE_SECONDS + RECOVERY_SECONDS;
        assert_eq!(post_json(&app, &format!("{url}/claim"), &backup).await.0, 404);
        assert_eq!(post_json(&app, &format!("{url}/renew"), &host).await.0, 404);
    }

    #[tokio::test]
    async fn strict_term_and_hex_keys() {
        let (_, app) = clock();
        assert_eq!(post_json(&app, "/v2/rooms", &json!({"fingerprint": "ABC"})).await.0, 422);
        let (host, host_key) = credential();
        let room = post_json(&app, "/v2/rooms", &json!({"fingerprint": host_key})).await.1["room"]
            .as_str()
            .unwrap()
            .to_string();
        let r = post_json(&app, &format!("/v2/rooms/{room}/renew"), &with(&host, json!({"term": "1"}))).await;
        assert_eq!(r.0, 422);
        assert_eq!(
            post_json(&app, &format!("/v2/rooms/{room}/renew"), &with(&host, json!({"term": true}))).await.0,
            422
        );
    }
}
