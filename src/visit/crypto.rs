//! Invitation-bound end-to-end encryption for visit messages.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde_json::{Map, Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey, StaticSecret};

pub const MAX_PLAINTEXT: usize = 2_000_000;

const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

pub fn encode(data: &[u8]) -> String {
    B64.encode(data)
}

pub fn decode(value: &str) -> Result<Vec<u8>, String> {
    B64.decode(value).map_err(|e| e.to_string())
}

fn invalid(message: &str) -> String {
    message.to_string()
}

/// `[0-9a-f]{32}`
pub fn is_room(room: &str) -> bool {
    room.len() == 32 && room.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_code(code: &str) -> bool {
    code.len() == 64 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    pub room: String,
    pub secret: Vec<u8>,
}

impl Invitation {
    pub fn create() -> Invitation {
        let mut room = [0u8; 16];
        let mut secret = vec![0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut room);
        rand::rngs::OsRng.fill_bytes(&mut secret);
        Invitation {
            room: hex::encode(room),
            secret,
        }
    }

    pub fn from_code(code: &str) -> Result<Invitation, String> {
        if !is_code(code) {
            return Err(invalid("邀請碼格式不正確"));
        }
        let raw = decode(code).map_err(|_| invalid("邀請碼格式不正確"))?;
        if raw.len() != 48 {
            return Err(invalid("邀請碼長度不正確"));
        }
        Ok(Invitation {
            room: hex::encode(&raw[..16]),
            secret: raw[16..].to_vec(),
        })
    }

    pub fn code(&self) -> Result<String, String> {
        if !is_room(&self.room) || self.secret.len() != 32 {
            return Err(invalid("邀請資料不正確"));
        }
        let mut raw = hex::decode(&self.room).unwrap();
        raw.extend_from_slice(&self.secret);
        Ok(encode(&raw))
    }

    pub fn link(&self, service_url: &str) -> Result<String, String> {
        let service = validate_service_url(service_url)?;
        let query: String = url::form_urlencoded::Serializer::new(String::new()).append_pair("service", &service).finish();
        Ok(format!("temineko://visit?{query}#{}", self.code()?))
    }

    fn room_bytes(&self) -> Vec<u8> {
        hex::decode(&self.room).unwrap_or_default()
    }
}

/// The parts of Python's `urllib.parse.urlsplit` that the checks below need.
#[derive(Debug, Default, PartialEq)]
pub struct Split {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

pub fn urlsplit(url: &str) -> Split {
    let url: String = url
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    let mut split = Split::default();
    if let Some(i) = rest.find(':') {
        let scheme = &rest[..i];
        if !scheme.is_empty() && scheme.as_bytes()[0].is_ascii_alphabetic() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
            split.scheme = scheme.to_ascii_lowercase();
            rest = &rest[i + 1..];
        }
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        split.netloc = after[..end].to_string();
        rest = &after[end..];
    }
    if let Some(i) = rest.find('#') {
        split.fragment = rest[i + 1..].to_string();
        rest = &rest[..i];
    }
    if let Some(i) = rest.find('?') {
        split.query = rest[i + 1..].to_string();
        rest = &rest[..i];
    }
    split.path = rest.to_string();
    split
}

impl Split {
    fn userinfo_and_host(&self) -> (Option<&str>, &str) {
        match self.netloc.rfind('@') {
            Some(i) => (Some(&self.netloc[..i]), &self.netloc[i + 1..]),
            None => (None, &self.netloc),
        }
    }

    pub fn has_credentials(&self) -> bool {
        match self.userinfo_and_host().0 {
            None => false,
            Some(info) => {
                let (user, password) = match info.split_once(':') {
                    Some((u, p)) => (u, Some(p)),
                    None => (info, None),
                };
                !user.is_empty() || password.is_some_and(|p| !p.is_empty())
            }
        }
    }

    /// Lowercased host without brackets, and the port (validated like Python).
    pub fn host_port(&self) -> Result<(Option<String>, Option<u16>), String> {
        let hostport = self.userinfo_and_host().1;
        let (host, port) = if let Some(inner) = hostport.strip_prefix('[') {
            let Some(close) = inner.find(']') else {
                return Err("Invalid IPv6 URL".into());
            };
            let after = &inner[close + 1..];
            (&inner[..close], after.strip_prefix(':'))
        } else {
            if hostport.contains(']') {
                return Err("Invalid IPv6 URL".into());
            }
            match hostport.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (hostport, None),
            }
        };
        let port = match port {
            None | Some("") => None,
            Some(p) => {
                if !p.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("Port could not be cast to integer value as '{p}'"));
                }
                match p.parse::<u32>() {
                    Ok(n) if n <= 65535 => Some(n as u16),
                    _ => return Err("Port out of range 0-65535".into()),
                }
            }
        };
        let host = (!host.is_empty()).then(|| host.to_lowercase());
        Ok((host, port))
    }
}

pub fn validate_service_url(address: &str) -> Result<String, String> {
    let bad = || invalid("連線服務網址不正確");
    let parsed = urlsplit(address);
    let (host, _) = parsed.host_port().map_err(|_| bad())?;
    if parsed.has_credentials() || !parsed.query.is_empty() || !parsed.fragment.is_empty() || parsed.path != "/visit" {
        return Err(bad());
    }
    if parsed.scheme == "wss" && host.is_some() {
        return Ok(address.to_string());
    }
    if parsed.scheme == "ws" && matches!(host.as_deref(), Some("localhost" | "127.0.0.1" | "::1")) {
        return Ok(address.to_string());
    }
    Err(invalid("遠端連線服務必須使用 wss"))
}

/// Python's `parse_qs` (blank values dropped).
fn parse_qs(query: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(query.as_bytes())
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

pub fn parse_invitation(text: &str, default_service_url: &str) -> Result<(String, Invitation), String> {
    let text = text.trim();
    if text.starts_with("temineko:") {
        let parsed = urlsplit(text);
        let parameters = parse_qs(&parsed.query);
        let only_service = !parameters.is_empty() && parameters.iter().all(|(k, _)| k == "service");
        if parsed.scheme != "temineko" || parsed.netloc != "visit" || !parsed.path.is_empty() || !only_service || parameters.len() != 1 {
            return Err(invalid("邀請連結格式不正確"));
        }
        return Ok((validate_service_url(&parameters[0].1)?, Invitation::from_code(&parsed.fragment)?));
    }
    if let Some((service_url, code)) = text.split_once('#') {
        return Ok((validate_service_url(service_url)?, Invitation::from_code(code)?));
    }
    Ok((validate_service_url(default_service_url)?, Invitation::from_code(text)?))
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionError {
    /// The key exchange has not finished (Python's RuntimeError).
    NotReady,
    Invalid(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::NotReady => f.write_str("加密連線尚未建立"),
            SessionError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for SessionError {}

/// Encrypts application messages; the coordination service never receives the secret.
pub struct SecureSession {
    pub invitation: Invitation,
    pub role: &'static str,
    private: StaticSecret,
    public: [u8; 32],
    send: Option<Aes256Gcm>,
    receive: Option<Aes256Gcm>,
    sent: u128,
    received: u128,
}

impl SecureSession {
    pub fn new(invitation: Invitation, role: &str) -> Result<SecureSession, String> {
        let role = match role {
            "owner" => "owner",
            "host" => "host",
            _ => return Err(invalid("不認得的拜訪角色")),
        };
        let private = StaticSecret::random_from_rng(rand::rngs::OsRng);
        let public = PublicKey::from(&private).to_bytes();
        Ok(SecureSession {
            invitation,
            role,
            private,
            public,
            send: None,
            receive: None,
            sent: 0,
            received: 0,
        })
    }

    pub fn ready(&self) -> bool {
        self.send.is_some()
    }

    pub fn hello(&self) -> Value {
        json!({
            "role": self.role,
            "public": encode(&self.public),
            "proof": encode(&self.proof(self.role, &self.public)),
        })
    }

    fn proof(&self, role: &str, public: &[u8]) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.invitation.secret).expect("any key length");
        mac.update(b"TemiNeko visit hello v1\0");
        mac.update(&self.invitation.room_bytes());
        mac.update(role.as_bytes());
        mac.update(public);
        mac.finalize().into_bytes().into()
    }

    pub fn accept_hello(&mut self, hello: &Value) -> Result<(), String> {
        let peer_role = if self.role == "owner" { "host" } else { "owner" };
        if hello.get("role").and_then(Value::as_str) != Some(peer_role) {
            return Err(invalid("拜訪角色不正確"));
        }
        let unproven = || invalid("對方無法證明持有邀請碼");
        let field = |key: &str| {
            hello
                .get(key)
                .and_then(Value::as_str)
                .ok_or_else(unproven)
                .and_then(|v| decode(v).map_err(|_| unproven()))
        };
        let public = field("public")?;
        let proof = field("proof")?;
        if public.len() != 32 || proof.len() != 32 {
            return Err(unproven());
        }
        if !bool::from(self.proof(peer_role, &public).ct_eq(&proof)) {
            return Err(unproven());
        }
        let peer: [u8; 32] = public.try_into().unwrap();
        let shared = self.private.diffie_hellman(&PublicKey::from(peer));
        if !shared.was_contributory() {
            return Err(unproven());
        }
        let mut info = b"TemiNeko visit traffic v1\0".to_vec();
        info.extend_from_slice(&self.invitation.room_bytes());
        let mut keys = [0u8; 64];
        Hkdf::<Sha256>::new(Some(&self.invitation.secret), shared.as_bytes())
            .expand(&info, &mut keys)
            .expect("64 bytes is a valid length");
        let (first, second) = keys.split_at(32);
        let (outgoing, incoming) = if self.role == "owner" { (first, second) } else { (second, first) };
        self.send = Some(Aes256Gcm::new_from_slice(outgoing).unwrap());
        self.receive = Some(Aes256Gcm::new_from_slice(incoming).unwrap());
        Ok(())
    }

    pub fn seal(&mut self, message: &Value) -> Result<String, SessionError> {
        let Some(cipher) = &self.send else {
            return Err(SessionError::NotReady);
        };
        let plaintext = serde_json::to_vec(message).expect("serializable");
        if plaintext.len() > MAX_PLAINTEXT {
            return Err(SessionError::Invalid("訊息過大".into()));
        }
        self.sent += 1;
        let nonce_bytes: [u8; 12] = self.sent.to_be_bytes()[4..].try_into().unwrap();
        let room = self.invitation.room_bytes();
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: &plaintext, aad: &room })
            .map_err(|_| SessionError::Invalid("訊息過大".into()))?;
        let mut packet = nonce_bytes.to_vec();
        packet.extend_from_slice(&encrypted);
        Ok(encode(&packet))
    }

    pub fn open(&mut self, packet: &Value) -> Result<Map<String, Value>, SessionError> {
        let Some(cipher) = &self.receive else {
            return Err(SessionError::NotReady);
        };
        let bad = || SessionError::Invalid("無法解讀加密訊息".into());
        let Some(packet) = packet.as_str().filter(|p| p.chars().count() <= (MAX_PLAINTEXT + 64) * 2) else {
            return Err(SessionError::Invalid("訊息格式不正確".into()));
        };
        let raw = decode(packet).map_err(|_| bad())?;
        if raw.len() < 29 {
            return Err(bad());
        }
        let (nonce, encrypted) = raw.split_at(12);
        let mut sequence_bytes = [0u8; 16];
        sequence_bytes[4..].copy_from_slice(nonce);
        let sequence = u128::from_be_bytes(sequence_bytes);
        if sequence <= self.received {
            return Err(bad());
        }
        let room = self.invitation.room_bytes();
        let plaintext = cipher
            .decrypt(Nonce::from_slice(nonce), Payload { msg: encrypted, aad: &room })
            .map_err(|_| bad())?;
        let text = std::str::from_utf8(&plaintext).map_err(|_| bad())?;
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(text) else {
            return Err(bad());
        };
        self.received = sequence;
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (SecureSession, SecureSession) {
        let invitation = Invitation::create();
        let mut owner = SecureSession::new(invitation.clone(), "owner").unwrap();
        let mut host = SecureSession::new(Invitation::from_code(&invitation.code().unwrap()).unwrap(), "host").unwrap();
        owner.accept_hello(&host.hello()).unwrap();
        host.accept_hello(&owner.hello()).unwrap();
        (owner, host)
    }

    #[test]
    fn invited_peers_exchange_private_messages() {
        let (mut owner, mut host) = pair();
        let message = json!({"type": "cat", "name": "小黑"});
        let packet = owner.seal(&message).unwrap();
        assert!(!packet.contains("小黑"));
        assert_eq!(Value::Object(host.open(&json!(packet)).unwrap()), message);
    }

    #[test]
    fn tampered_or_replayed_packets_are_rejected() {
        let (mut owner, mut host) = pair();
        let packet = owner.seal(&json!({"type": "cat", "name": "小黑"})).unwrap();
        let tail = if &packet[packet.len() - 2..] != "AA" { "AA" } else { "BB" };
        let corrupt = format!("{}{tail}", &packet[..packet.len() - 2]);
        assert!(host.open(&json!(corrupt)).is_err());
        assert_eq!(host.open(&json!(packet)).unwrap()["name"], "小黑");
        assert!(host.open(&json!(packet)).is_err());
    }

    #[test]
    fn wrong_secret_or_role_cannot_join() {
        let invitation = Invitation::create();
        let owner = SecureSession::new(invitation, "owner").unwrap();
        let mut stranger = SecureSession::new(Invitation::create(), "host").unwrap();
        assert_eq!(stranger.accept_hello(&owner.hello()).unwrap_err(), "對方無法證明持有邀請碼");
        let mut other_owner = SecureSession::new(owner.invitation.clone(), "owner").unwrap();
        assert_eq!(other_owner.accept_hello(&owner.hello()).unwrap_err(), "拜訪角色不正確");
        assert!(SecureSession::new(Invitation::create(), "guest").is_err());
        assert_eq!(stranger.seal(&json!({})).unwrap_err(), SessionError::NotReady);
    }

    #[test]
    fn invite_link_carries_service_address_without_exposing_secret_to_service() {
        let invitation = Invitation::create();
        let link = invitation.link("wss://visit.example.org/visit").unwrap();
        assert!(link.starts_with("temineko://visit?"));
        let (address, joined) = parse_invitation(&link, "ws://127.0.0.1:8765/visit").unwrap();
        assert_eq!(address, "wss://visit.example.org/visit");
        assert_eq!(joined, invitation);
        assert!(!address.contains(&invitation.code().unwrap()));
        assert!(parse_invitation(&format!("ws://localhost.evil/visit#{}", invitation.code().unwrap()), &address).is_err());
        let doubled = link.replacen('?', "?service=wss%3A%2F%2Fevil.example%2Fvisit&", 1);
        assert!(parse_invitation(&doubled, &address).is_err());
    }

    #[test]
    fn service_urls_follow_python_rules() {
        assert!(validate_service_url("wss://h.example/visit").is_ok());
        assert!(validate_service_url("ws://[::1]:8765/visit").is_ok());
        assert!(validate_service_url("ws://localhost:8765/visit").is_ok());
        assert!(validate_service_url("wss://h.example:99999/visit").is_err());
        assert!(validate_service_url("wss://u:p@h.example/visit").is_err());
        assert!(validate_service_url("wss://h.example/visit?x=1").is_err());
        assert!(validate_service_url("wss://h.example/visit/").is_err());
        assert_eq!(validate_service_url("ws://h.example/visit").unwrap_err(), "遠端連線服務必須使用 wss");
        let code = Invitation::create().code().unwrap();
        let (address, _) = parse_invitation(&code, "ws://127.0.0.1:8765/visit").unwrap();
        assert_eq!(address, "ws://127.0.0.1:8765/visit");
        assert!(Invitation::from_code("short").is_err());
    }
}
