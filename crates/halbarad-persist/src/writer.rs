use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use halbarad_connection::{ProtocolDetail, ProtocolEvent, SessionEndReason, SessionStart};
use halbarad_telnet::OutboundFrame;
use sea_orm::{
    ActiveModelTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait, Set,
    TransactionTrait,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};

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
    Flush {
        ack: Option<oneshot::Sender<()>>,
    },
    Shutdown,
}

impl Command {
    fn counted(&self) -> bool {
        !matches!(self, Self::Flush { .. } | Self::Shutdown)
    }

    fn size(&self) -> usize {
        match self {
            Self::Start { .. } => 256,
            Self::Event { event, .. } => {
                event.payload.as_ref().map_or(0, |payload| payload.len()) + 64
            }
            Self::End { .. } => 64,
            Self::Flush { .. } => 8,
            Self::Shutdown => 8,
        }
    }
}

pub(crate) struct Shared {
    pub db: Mutex<Option<DatabaseConnection>>,
    pub tx: mpsc::Sender<Command>,
    pub queued_bytes: AtomicUsize,
    pub queued_commands: AtomicUsize,
    pub enqueued: AtomicU64,
    pub written: AtomicU64,
    pub dropped: AtomicU64,
    pub disabled: AtomicBool,
    pub ready: AtomicBool,
    pub ready_notify: Notify,
    pub open_error: Mutex<Option<String>>,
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
            self.dropped.fetch_add(1, Ordering::Relaxed);
            self.disable("event exceeds queue byte cap");
            return false;
        }
        let previous = self.queued_bytes.fetch_add(size, Ordering::Relaxed);
        if previous.saturating_add(size) > self.queue.max_bytes {
            self.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            self.disable("queue byte cap reached");
            return false;
        }
        if let Err(error) = self.tx.try_send(command) {
            self.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            self.disable(&format!("queue rejected event: {error}"));
            return false;
        }
        self.enqueued.fetch_add(1, Ordering::Relaxed);
        self.queued_commands.fetch_add(1, Ordering::Relaxed);
        true
    }

    pub(crate) fn disable(&self, reason: &str) {
        if !self.disabled.swap(true, Ordering::Relaxed) {
            tracing::error!(reason, "persistence disabled");
        }
    }

    pub(crate) fn mark_ready(&self) {
        self.ready.store(true, Ordering::Release);
        self.ready_notify.notify_one();
    }

    pub(crate) fn mark_failed(&self, error: String) {
        *self.open_error.lock().unwrap() = Some(error);
        self.mark_ready();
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
            if command.counted() {
                shared
                    .queued_bytes
                    .fetch_sub(command.size(), Ordering::Relaxed);
                shared.queued_commands.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let mut acks = Vec::new();
        for command in &mut batch {
            if let Command::Flush { ack } = command
                && let Some(ack) = ack.take()
            {
                acks.push(ack);
            }
        }
        let shutdown = batch
            .iter()
            .any(|command| matches!(command, Command::Shutdown));
        let written = batch.iter().filter(|command| command.counted()).count() as u64;
        if let Err(error) = write_batch(&db, &mut seqs, batch).await {
            shared.disable(&format!("database write failed: {error}"));
            break;
        }
        shared.written.fetch_add(written, Ordering::Relaxed);
        for ack in acks {
            let _ = ack.send(());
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
                let mut pending = Vec::new();
                for command in batch {
                    match command {
                        Command::Start {
                            uuid,
                            start,
                            capture,
                        } => {
                            flush_events(txn, &mut pending).await?;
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
                            let origin = event.origin;
                            let kind = event.kind;
                            let (payload, detail) = event_detail(event);
                            pending.push(protocol_logical::ActiveModel {
                                session_id: Set(*session_id),
                                seq: Set(*seq),
                                origin: Set(origin.as_str().to_owned()),
                                recorded_at: Set(now_micros()),
                                kind: Set(kind.as_str().to_owned()),
                                payload: Set(payload.map(|bytes| bytes.to_vec())),
                                detail: Set(detail),
                                ..Default::default()
                            });
                            if pending.len() >= 100 {
                                flush_events(txn, &mut pending).await?;
                            }
                        }
                        Command::End {
                            session_uuid,
                            reason,
                        } => {
                            flush_events(txn, &mut pending).await?;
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
                        Command::Flush { .. } => {}
                        Command::Shutdown => {
                            flush_events(txn, &mut pending).await?;
                        }
                    }
                }
                flush_events(txn, &mut pending).await?;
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

async fn flush_events(
    txn: &DatabaseTransaction,
    pending: &mut Vec<protocol_logical::ActiveModel>,
) -> Result<(), DbErr> {
    if pending.is_empty() {
        return Ok(());
    }
    let chunk = std::mem::take(pending);
    protocol_logical::Entity::insert_many(chunk)
        .exec(txn)
        .await?;
    Ok(())
}

fn event_detail(mut event: ProtocolEvent) -> (Option<bytes::Bytes>, Option<String>) {
    let payload = event.payload;
    let mut detail = event
        .detail
        .take()
        .map(|detail| detail_json(&detail, payload.as_deref()));
    if let Some(frames) = event.frames.take() {
        let mut value = detail.take().unwrap_or_else(|| json!({}));
        if let Some(object) = value.as_object_mut() {
            object.insert("frames".to_owned(), frames_json(frames));
        }
        detail = Some(value);
    }
    (payload, detail.map(|value| value.to_string()))
}

fn detail_json(detail: &ProtocolDetail, payload: Option<&[u8]>) -> Value {
    match detail {
        ProtocolDetail::ApplicationData { encoding } => {
            let decoded = encoding.decode(payload.unwrap_or_default());
            let (text, ansi) = strip_ansi(&String::from_utf8_lossy(&decoded));
            json!({
                "text": text,
                "ansi": ansi,
                "encoding": encoding.as_str(),
            })
        }
        ProtocolDetail::Negotiation { command, option } => json!({
            "command": format!("{command:?}"),
            "option": option.name(),
            "option_byte": option.byte(),
        }),
        ProtocolDetail::Subnegotiation { option } => {
            let text = String::from_utf8_lossy(payload.unwrap_or_default()).into_owned();
            let package = text.split_whitespace().next().unwrap_or("").to_owned();
            json!({
                "option": option.name(),
                "option_byte": option.byte(),
                "package": package,
                "text": text,
            })
        }
        ProtocolDetail::Compression { enabled, option } => json!({
            "enabled": enabled,
            "option": option.name(),
            "option_byte": option.byte(),
        }),
        ProtocolDetail::Echo { enabled, sga } => {
            json!({ "enabled": enabled, "sga": sga })
        }
        ProtocolDetail::Charset { encoding } => {
            json!({ "encoding": encoding.as_str() })
        }
        ProtocolDetail::Command { command } => {
            json!({ "command": command.name() })
        }
        ProtocolDetail::Secret { bytes, channel } => json!({
            "redacted": true,
            "bytes": bytes,
            "channel": channel,
        }),
        ProtocolDetail::Error { message } => {
            json!({ "message": message })
        }
    }
}

fn strip_ansi(input: &str) -> (String, bool) {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut ansi = false;

    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            output.push(ch);
            continue;
        }
        ansi = true;
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            Some(_) | None => {}
        }
    }

    (output, ansi)
}

fn frames_json(frames: Vec<OutboundFrame>) -> Value {
    Value::Array(
        frames
            .into_iter()
            .map(|frame| match frame {
                OutboundFrame::Data(data) => json!({ "type": "data", "bytes": data.len() }),
                OutboundFrame::Command(command) => {
                    json!({ "type": "command", "command": command.name() })
                }
                OutboundFrame::Negotiation { command, option } => json!({
                    "type": "negotiation",
                    "command": format!("{command:?}"),
                    "option": option.name(),
                    "option_byte": option.byte(),
                }),
                OutboundFrame::Subnegotiation { option, payload } => json!({
                    "type": "subnegotiation",
                    "option": option.name(),
                    "option_byte": option.byte(),
                    "bytes": payload.len(),
                }),
            })
            .collect(),
    )
}
