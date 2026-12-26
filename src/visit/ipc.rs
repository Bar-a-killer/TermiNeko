//! Send opened invitation links to an already running desktop companion.

use std::io::{Read, Write};
use std::path::Path;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream};
use sha2::{Digest, Sha256};

/// One instance per cat save.
pub fn server_name(state_path: &Path) -> String {
    let digest = hex::encode(Sha256::digest(state_path.display().to_string().as_bytes()));
    format!("temineko-visit-{}", &digest[..16])
}

pub fn send_to_running(server_name: &str, invitation: &str) -> bool {
    let Ok(name) = server_name.to_ns_name::<GenericNamespaced>() else {
        return false;
    };
    let Ok(mut stream) = Stream::connect(name) else {
        return false;
    };
    if !invitation.is_empty() {
        let _ = stream.write_all(invitation.as_bytes());
        let _ = stream.flush();
    }
    true
}

/// Accept invitations from later launches; each connection's text goes to `on_invitation`.
pub fn listen(server_name: &str, on_invitation: impl Fn(String) + Send + 'static) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("無法建立桌面程式的邀請入口：{e}");
    let name = server_name.to_ns_name::<GenericNamespaced>().map_err(fail)?;
    let listener = ListenerOptions::new().name(name).create_sync().map_err(fail)?;
    std::thread::Builder::new()
        .name("invite-receiver".into())
        .spawn(move || {
            for connection in listener.incoming() {
                let Ok(mut connection) = connection else {
                    continue;
                };
                let mut data = Vec::new();
                let _ = connection.read_to_end(&mut data);
                on_invitation(String::from_utf8_lossy(&data).into_owned());
            }
        })
        .map_err(fail)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_launch_forwards_its_invitation() {
        let name = format!("temineko-visit-test-{}", std::process::id());
        assert!(!send_to_running(&name, "nobody listens"));
        let (tx, rx) = std::sync::mpsc::channel();
        listen(&name, move |text| tx.send(text).unwrap()).unwrap();
        assert!(send_to_running(&name, "temineko://visit?service=x#code"));
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "temineko://visit?service=x#code");
        assert!(send_to_running(&name, ""));
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "");
        assert!(server_name(Path::new("/tmp/state.json")).starts_with("temineko-visit-"));
    }
}
