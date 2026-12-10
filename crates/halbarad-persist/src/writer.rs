use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use halbarad_connection::{ProtocolEvent, ProtocolKind, SessionEndReason, SessionStart};
use halbarad_telnet::codec::{TelnetCodec, TelnetEvent};
use sea_orm::{ActiveModelTrait, DatabaseConnection, DbErr, Set, TransactionTrait};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::config::QueueConfig;
use crate::entities::{protocol_logical, sessions};
use crate::util::now_micros;

pub(crate) enum Command {
    Start {
        uuid: String,
        start: SessionStart,
        capture: String,
    },
    Event {
        session_uuid: String,
        event: ProtocolEvent,
    },
    End {
        session_uuid: String,
        reason: SessionEndReason,
    },
    Shutdown,
}

impl Command {
    fn size(&self) -> usize {
        match self {
            Self::Start { .. } => 256,
            Self::Event { event, .. } => {
                event.payload.as_ref().map_or(0, Vec::len)
                    + event
                        .detail
                        .as_ref()
                        .map_or(0, |detail| detail.to_string().len())
                    + 64
            }
            Self::End { .. } => 64,
            Self::Shutdown => 8,
        }
    }
}

pub(crate) struct Shared {
    pub db: DatabaseConnection,
    pub tx: mpsc::Sender<Command>,
    pub queued_bytes: AtomicUsize,
    pub disabled: AtomicBool,
    pub done: Notify,
    pub queue: QueueConfig,
    pub capture: String,
}

impl Shared {
    pub(crate) fn enqueue(&self, command: Command) -> bool {
        if self.disabled.load(Ordering::Relaxed) {
            return false;
        }
        let size = command.size();
        if size > self.queue.max_bytes {
            self.disable("event exceeds queue byte cap");
            return false;
        }
        let previous = self.queued_bytes.fetch_add(size, Ordering::Relaxed);
        if previous.saturating_add(size) > self.queue.max_bytes {
            self.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.disable("queue byte cap reached");
            return false;
        }
        if let Err(error) = self.tx.try_send(command) {
            self.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.disable(&format!("queue rejected event: {error}"));
            return false;
        }
        true
    }

    pub(crate) fn disable(&self, reason: &str) {
        if !self.disabled.swap(true, Ordering::Relaxed) {
            tracing::error!(reason, "persistence disabled");
        }
    }
}

pub(crate) async fn run(
    db: DatabaseConnection,
    mut rx: mpsc::Receiver<Command>,
    shared: std::sync::Arc<Shared>,
) {
    let mut seqs: HashMap<String, (i64, i64)> = HashMap::new();
    loop {
        let Some(first) = rx.recv().await else {
            break;
        };
        let mut batch = vec![first];
        while batch.len() < 500 {
            match rx.try_recv() {
                Ok(command) => batch.push(command),
                Err(_) => break,
            }
        }
        for command in &batch {
            shared
                .queued_bytes
                .fetch_sub(command.size(), Ordering::Relaxed);
        }
        let shutdown = batch
            .iter()
            .any(|command| matches!(command, Command::Shutdown));
        if let Err(error) = write_batch(&db, &mut seqs, batch).await {
            shared.disable(&format!("database write failed: {error}"));
            break;
        }
        if shutdown {
            break;
        }
    }
    shared.done.notify_one();
}

async fn write_batch(
    db: &DatabaseConnection,
    seqs: &mut HashMap<String, (i64, i64)>,
    batch: Vec<Command>,
) -> Result<(), DbErr> {
    let mut next_seqs = std::mem::take(seqs);
    let result = db
        .transaction::<_, HashMap<String, (i64, i64)>, DbErr>(move |txn| {
            Box::pin(async move {
                for command in batch {
                    match command {
                        Command::Start {
                            uuid,
                            start,
                            capture,
                        } => {
                            let session = sessions::ActiveModel {
                                uuid: Set(uuid.clone()),
                                started_at: Set(now_micros()),
                                ended_at: Set(None),
                                end_reason: Set(None),
                                endpoint: Set(start.endpoint),
                                client_version: Set(start.client_version),
                                capture: Set(capture),
                                ..Default::default()
                            }
                            .insert(txn)
                            .await?;
                            next_seqs.insert(uuid, (session.id, 0));
                        }
                        Command::Event {
                            session_uuid,
                            event,
                        } => {
                            let Some((session_id, seq)) = next_seqs.get_mut(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping event without session start");
                                continue;
                            };
                            *seq += 1;
                            let event = enrich_event(event);
                            let detail = event
                                .detail
                                .map(|detail| serde_json::to_string(&detail))
                                .transpose()
                                .map_err(|error| DbErr::Custom(error.to_string()))?;
                            protocol_logical::ActiveModel {
                                session_id: Set(*session_id),
                                seq: Set(*seq),
                                origin: Set(event.origin.as_str().to_owned()),
                                recorded_at: Set(now_micros()),
                                kind: Set(event.kind.as_str().to_owned()),
                                payload: Set(event.payload),
                                detail: Set(detail),
                                ..Default::default()
                            }
                            .insert(txn)
                            .await?;
                        }
                        Command::End {
                            session_uuid,
                            reason,
                        } => {
                            let Some((session_id, _)) = next_seqs.get(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping end without session start");
                                continue;
                            };
                            sessions::ActiveModel {
                                id: Set(*session_id),
                                ended_at: Set(Some(now_micros())),
                                end_reason: Set(Some(reason.as_str().to_owned())),
                                ..Default::default()
                            }
                            .update(txn)
                            .await?;
                        }
                        Command::Shutdown => {}
                    }
                }
                Ok(next_seqs)
            })
        })
        .await;
    match result {
        Ok(next) => {
            *seqs = next;
            Ok(())
        }
        Err(error) => Err(DbErr::Custom(error.to_string())),
    }
}

fn enrich_event(event: ProtocolEvent) -> ProtocolEvent {
    if event.kind != ProtocolKind::TelnetSend {
        return event;
    }
    let Some(payload) = event.payload.as_deref() else {
        return event;
    };
    let mut detail = event.detail.unwrap_or_else(|| json!({}));
    if let Some(object) = detail.as_object_mut() {
        object.insert("frames".to_owned(), parse_frames(payload));
    }
    ProtocolEvent {
        detail: Some(detail),
        ..event
    }
}

fn parse_frames(bytes: &[u8]) -> Value {
    let mut events = Vec::new();
    TelnetCodec::new().feed(bytes, &mut events);
    Value::Array(
        events
            .into_iter()
            .map(|event| match event {
                TelnetEvent::Data(data) => json!({ "type": "data", "bytes": data.len() }),
                TelnetEvent::Command(command) => {
                    json!({ "type": "command", "command": command.name() })
                }
                TelnetEvent::Negotiation { command, option } => json!({
                    "type": "negotiation",
                    "command": format!("{command:?}"),
                    "option": option.name(),
                    "option_byte": option.byte(),
                }),
                TelnetEvent::Subnegotiation { option, payload } => json!({
                    "type": "subnegotiation",
                    "option": option.name(),
                    "option_byte": option.byte(),
                    "bytes": payload.len(),
                }),
                TelnetEvent::EchoMode { enabled, sga } => {
                    json!({ "type": "echo", "enabled": enabled, "sga": sga })
                }
                TelnetEvent::Charset { encoding } => {
                    json!({ "type": "charset", "encoding": encoding.as_str() })
                }
                TelnetEvent::Compression { enabled, option } => json!({
                    "type": "compression",
                    "enabled": enabled,
                    "option": option.name(),
                }),
                TelnetEvent::GmcpReady => json!({ "type": "gmcp_ready" }),
                TelnetEvent::GmcpDisabled => json!({ "type": "gmcp_disabled" }),
                TelnetEvent::Error(error) => json!({ "type": "error", "message": error }),
                TelnetEvent::Send(bytes) => json!({ "type": "send", "bytes": bytes.len() }),
            })
            .collect(),
    )
}
