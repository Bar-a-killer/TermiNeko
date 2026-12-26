//! Runs one visit connection on the tokio runtime and forwards its events.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use serde_json::{Value, json};
use tokio::sync::mpsc as tmpsc;

use crate::visit::client::VisitConnection;
use crate::visit::crypto::Invitation;

enum Command {
    Send(Value, Arc<AtomicBool>),
    Confirm,
    Stop,
}

pub struct NetworkRunner {
    pub id: u64,
    commands: tmpsc::UnboundedSender<Command>,
}

impl NetworkRunner {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: u64,
        runtime: &tokio::runtime::Runtime,
        service_url: String,
        invitation: Invitation,
        role: &'static str,
        stun: Option<String>,
        events: mpsc::Sender<(u64, Value)>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> NetworkRunner {
        let (commands, mut rx) = tmpsc::unbounded_channel();
        let wake = Arc::new(wake);
        runtime.spawn(async move {
            let emit = |event: Value| {
                let _ = events.send((id, event));
                wake();
            };
            let connection = match VisitConnection::open(&service_url, invitation, role, stun, true).await {
                Ok(c) => Arc::new(c),
                Err(e) => {
                    emit(json!({"type": "error", "message": e}));
                    emit(json!({"type": "ended", "reason": "error"}));
                    return;
                }
            };
            loop {
                tokio::select! {
                    event = connection.next_event() => match event {
                        Some(event) => {
                            let ended = event.get("type").and_then(Value::as_str) == Some("ended");
                            emit(event);
                            if ended {
                                break;
                            }
                        }
                        None => {
                            emit(json!({"type": "ended", "reason": "closed"}));
                            break;
                        }
                    },
                    command = rx.recv() => match command {
                        Some(Command::Send(message, pending)) => {
                            // Sends run beside the loop so a slow peer never delays incoming events.
                            let connection = connection.clone();
                            let events = events.clone();
                            let wake = wake.clone();
                            tokio::spawn(async move {
                                if let Err(e) = connection.send(&message).await {
                                    let _ = events.send((id, json!({"type": "error", "message": e})));
                                    wake();
                                }
                                pending.store(false, Ordering::SeqCst);
                            });
                        }
                        Some(Command::Confirm) => {
                            if let Err(e) = connection.confirm().await {
                                emit(json!({"type": "error", "message": e}));
                            }
                        }
                        Some(Command::Stop) | None => break,
                    },
                }
            }
            connection.close().await;
        });
        NetworkRunner { id, commands }
    }

    /// Queue a message; the flag stays set until it is sent, like Python's pending future.
    pub fn send(&self, message: Value) -> Arc<AtomicBool> {
        let pending = Arc::new(AtomicBool::new(true));
        if self.commands.send(Command::Send(message, pending.clone())).is_err() {
            pending.store(false, Ordering::SeqCst);
        }
        pending
    }

    pub fn confirm(&self) {
        let _ = self.commands.send(Command::Confirm);
    }

    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }
}
