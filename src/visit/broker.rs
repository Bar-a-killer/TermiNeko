//! Content-blind invitation and relay rules, independent of the transport.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::crypto::is_room;

pub const INVITE_SECONDS: f64 = 600.0;
pub const MAX_PACKET_CHARS: usize = 2_800_000;

pub type Peer = u64;
pub type Outgoing = Vec<(Peer, Value)>;

#[derive(Debug, Clone)]
struct Room {
    owner: Peer,
    created: f64,
    host: Option<Peer>,
    owner_confirmed: bool,
    host_confirmed: bool,
    active: bool,
}

pub struct Broker {
    pub now: Box<dyn Fn() -> f64 + Send + Sync>,
    pub stun_url: Option<String>,
    rooms: HashMap<String, Room>,
    participants: HashMap<Peer, (String, &'static str)>,
}

/// Length of Python's `str(dict)` for a JSON value, used for the signalling size limit.
pub fn py_repr_len(v: &Value) -> usize {
    fn s(text: &str) -> usize {
        // Python picks double quotes when the text has a single quote and no double quote.
        let double = text.contains('\'') && !text.contains('"');
        let mut n = 2;
        for c in text.chars() {
            let code = c as u32;
            n += match c {
                '\\' | '\n' | '\r' | '\t' => 2,
                '\'' if !double => 2,
                _ if code < 0x20 || (0x7f..0xa0).contains(&code) => 4,
                _ => 1,
            };
        }
        n
    }
    match v {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => crate::fmt::repr(f).len(),
            _ => n.to_string().len(),
        },
        Value::String(t) => s(t),
        Value::Array(a) => 2 + a.iter().map(py_repr_len).sum::<usize>() + a.len().saturating_sub(1) * 2,
        Value::Object(m) => 2 + m.iter().map(|(k, v)| s(k) + 2 + py_repr_len(v)).sum::<usize>() + m.len().saturating_sub(1) * 2,
    }
}

struct VisitError(&'static str);

impl Broker {
    pub fn new(now: impl Fn() -> f64 + Send + Sync + 'static, stun_url: Option<String>) -> Broker {
        Broker {
            now: Box::new(now),
            stun_url,
            rooms: HashMap::new(),
            participants: HashMap::new(),
        }
    }

    fn end(&mut self, room_id: &str, reason: &str) -> Outgoing {
        let room = self.rooms.remove(room_id).expect("room exists");
        let peers: Vec<Peer> = std::iter::once(room.owner).chain(room.host).collect();
        for peer in &peers {
            self.participants.remove(peer);
        }
        peers.into_iter().map(|p| (p, json!({"type": "ended", "reason": reason}))).collect()
    }

    pub fn handle(&mut self, ws: Peer, message: &Value) -> Outgoing {
        match self.handle_inner(ws, message) {
            Ok(out) => out,
            Err(VisitError(m)) => vec![(ws, json!({"type": "error", "message": m}))],
        }
    }

    fn handle_inner(&mut self, ws: Peer, message: &Value) -> Result<Outgoing, VisitError> {
        let Value::Object(message) = message else {
            return Err(VisitError("訊息格式不正確"));
        };
        let kind = message.get("type").and_then(Value::as_str);
        let now = (self.now)();
        if matches!(kind, Some("create" | "join")) {
            if self.participants.contains_key(&ws) {
                return Err(VisitError("一次只能參與一場拜訪"));
            }
            let Some(room_id) = message.get("room").and_then(Value::as_str).filter(|r| is_room(r)) else {
                return Err(VisitError("房間識別碼不正確"));
            };
            let room_id = room_id.to_string();
            if kind == Some("create") {
                if self.rooms.contains_key(&room_id) {
                    return Err(VisitError("邀請已存在"));
                }
                self.rooms.insert(
                    room_id.clone(),
                    Room {
                        owner: ws,
                        created: now,
                        host: None,
                        owner_confirmed: false,
                        host_confirmed: false,
                        active: false,
                    },
                );
                self.participants.insert(ws, (room_id, "owner"));
                return Ok(vec![(
                    ws,
                    json!({"type": "created", "expires_in": INVITE_SECONDS as i64, "stun_url": self.stun_url}),
                )]);
            }
            let Some(room) = self.rooms.get(&room_id) else {
                return Err(VisitError("邀請不存在"));
            };
            if now - room.created >= INVITE_SECONDS && !room.active {
                let mut out = self.end(&room_id, "expired");
                out.push((ws, json!({"type": "error", "message": "邀請已過期"})));
                return Ok(out);
            }
            if room.host.is_some() {
                return Err(VisitError("邀請已使用"));
            }
            let owner = room.owner;
            self.rooms.get_mut(&room_id).unwrap().host = Some(ws);
            self.participants.insert(ws, (room_id, "host"));
            return Ok(vec![
                (owner, json!({"type": "join_request"})),
                (ws, json!({"type": "pending", "stun_url": self.stun_url})),
            ]);
        }

        let Some((room_id, role)) = self.participants.get(&ws).cloned() else {
            return Err(VisitError("尚未加入拜訪"));
        };
        let Some(room) = self.rooms.get_mut(&room_id) else {
            return Err(VisitError("尚未加入拜訪"));
        };
        if !room.active && now - room.created >= INVITE_SECONDS {
            return Ok(self.end(&room_id, "expired"));
        }
        match kind {
            Some("confirm") => {
                let Some(host) = room.host else {
                    return Err(VisitError("尚無接待者"));
                };
                if room.active {
                    return Err(VisitError("拜訪已開始"));
                }
                if role == "owner" {
                    room.owner_confirmed = true;
                } else {
                    room.host_confirmed = true;
                }
                if room.owner_confirmed && room.host_confirmed {
                    room.active = true;
                    return Ok(vec![(room.owner, json!({"type": "active"})), (host, json!({"type": "active"}))]);
                }
                Ok(vec![(ws, json!({"type": "waiting"}))])
            }
            Some("end") => Ok(self.end(&room_id, "closed")),
            Some(k @ ("key" | "signal" | "packet")) => {
                if !room.active {
                    return Err(VisitError("拜訪尚未經雙方確認"));
                }
                let peer = if role == "owner" { room.host } else { Some(room.owner) };
                let Some(peer) = peer else {
                    return Err(VisitError("接待者已離線"));
                };
                let data = message.get("data").cloned().unwrap_or(Value::Null);
                if k == "packet" {
                    if !data.as_str().is_some_and(|d| d.chars().count() <= MAX_PACKET_CHARS) {
                        return Err(VisitError("封包格式不正確"));
                    }
                } else if !data.is_object() || py_repr_len(&data) > 100_000 {
                    return Err(VisitError("訊息格式不正確"));
                }
                Ok(vec![(peer, json!({"type": k, "data": data}))])
            }
            _ => Err(VisitError("不認得的拜訪訊息")),
        }
    }

    pub fn disconnect(&mut self, ws: Peer) -> Outgoing {
        match self.participants.get(&ws).map(|(r, _)| r.clone()) {
            Some(room_id) => self.end(&room_id, "disconnected").into_iter().filter(|(p, _)| *p != ws).collect(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const ROOM: &str = "0123456789abcdef0123456789abcdef";

    fn kinds(out: &Outgoing) -> Vec<(Peer, String)> {
        out.iter().map(|(p, m)| (*p, m["type"].as_str().unwrap().to_string())).collect()
    }

    #[test]
    fn visit_requires_both_approvals_and_relays_opaque_packets() {
        let mut b = Broker::new(|| 0.0, None);
        assert_eq!(kinds(&b.handle(1, &json!({"type": "create", "room": ROOM}))), [(1, "created".into())]);
        assert_eq!(
            kinds(&b.handle(2, &json!({"type": "join", "room": ROOM}))),
            [(1, "join_request".into()), (2, "pending".into())]
        );
        assert_eq!(kinds(&b.handle(2, &json!({"type": "packet", "data": "x"}))), [(2, "error".into())]);
        assert_eq!(kinds(&b.handle(1, &json!({"type": "confirm"}))), [(1, "waiting".into())]);
        assert_eq!(kinds(&b.handle(2, &json!({"type": "confirm"}))), [(1, "active".into()), (2, "active".into())]);
        assert_eq!(
            b.handle(1, &json!({"type": "packet", "data": "opaque-ciphertext"})),
            [(2, json!({"type": "packet", "data": "opaque-ciphertext"}))]
        );
        assert_eq!(kinds(&b.handle(1, &json!({"type": "signal", "data": "no"}))), [(1, "error".into())]);
        assert_eq!(b.disconnect(2), [(1, json!({"type": "ended", "reason": "disconnected"}))]);
        assert_eq!(b.handle(1, &json!({"type": "confirm"}))[0].1["message"], "尚未加入拜訪");
    }

    #[test]
    fn invitation_cannot_start_after_ten_minutes() {
        let clock = Arc::new(Mutex::new(100.0));
        let c = clock.clone();
        let mut b = Broker::new(move || *c.lock().unwrap(), None);
        b.handle(1, &json!({"type": "create", "room": ROOM}));
        b.handle(2, &json!({"type": "join", "room": ROOM}));
        *clock.lock().unwrap() += 601.0;
        assert_eq!(kinds(&b.handle(1, &json!({"type": "confirm"}))), [(1, "ended".into()), (2, "ended".into())]);
    }

    #[test]
    fn service_supplies_its_stun_address_to_both_peers() {
        let mut b = Broker::new(|| 0.0, Some("stun:visit.example.org:3478".into()));
        assert_eq!(
            b.handle(1, &json!({"type": "create", "room": ROOM}))[0].1["stun_url"],
            "stun:visit.example.org:3478"
        );
        assert_eq!(
            b.handle(2, &json!({"type": "join", "room": ROOM}))[1].1["stun_url"],
            "stun:visit.example.org:3478"
        );
    }

    #[test]
    fn rejects_bad_rooms_and_double_participation() {
        let mut b = Broker::new(|| 0.0, None);
        assert_eq!(b.handle(1, &json!({"type": "create", "room": "ABC"}))[0].1["message"], "房間識別碼不正確");
        assert_eq!(b.handle(1, &json!([]))[0].1["message"], "訊息格式不正確");
        b.handle(1, &json!({"type": "create", "room": ROOM}));
        assert_eq!(b.handle(1, &json!({"type": "join", "room": ROOM}))[0].1["message"], "一次只能參與一場拜訪");
        assert_eq!(b.handle(3, &json!({"type": "create", "room": ROOM}))[0].1["message"], "邀請已存在");
        b.handle(2, &json!({"type": "join", "room": ROOM}));
        assert_eq!(b.handle(3, &json!({"type": "join", "room": ROOM}))[0].1["message"], "邀請已使用");
        assert_eq!(
            py_repr_len(&json!({"a": 1, "b": [true, null, "x'"]})),
            "{'a': 1, 'b': [True, None, \"x'\"]}".len()
        );
    }
}
