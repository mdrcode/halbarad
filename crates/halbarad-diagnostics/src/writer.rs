use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use halbarad_connection::{ProtocolDetail, ProtocolEvent, SessionEndReason, SessionStart};
use halbarad_telnet::{OutboundFrame, TelnetOption};
use sea_orm::{
    ActiveModelTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait, Set,
    TransactionTrait,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::config::QueueConfig;
use crate::entities::{protocol_logical, sessions};
use crate::util::now_micros;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadyState {
    Pending,
    Ready,
    Failed,
}

pub(crate) enum Command {
    Start {
        uuid: String,
        start: SessionStart,
        journal: String,
        started_at_micros: i64,
    },
    Event {
        session_uuid: String,
        event: ProtocolEvent,
        recorded_at_micros: i64,
    },
    End {
        session_uuid: String,
        reason: SessionEndReason,
        ended_at_micros: i64,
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

    fn is_control(&self) -> bool {
        matches!(self, Self::End { .. } | Self::Shutdown)
    }

    fn size(&self) -> usize {
        match self {
            Self::Start { start, journal, .. } => {
                256 + start.endpoint.len() + start.client_version.len() + journal.len()
            }
            Self::Event { event, .. } => {
                let payload = event.payload.as_ref().map_or(0, |payload| payload.len());
                let frames = event.frames.as_ref().map_or(0, |frames| {
                    frames
                        .iter()
                        .map(|frame| match frame {
                            OutboundFrame::Data(data) => data.len(),
                            OutboundFrame::Subnegotiation { payload, .. } => payload.len(),
                            OutboundFrame::Command(_) | OutboundFrame::Negotiation { .. } => 0,
                        })
                        .sum::<usize>()
                });
                payload + frames + 64
            }
            Self::End { .. } => 64,
            Self::Flush { .. } => 8,
            Self::Shutdown => 8,
        }
    }
}

pub(crate) struct Shared {
    pub db: Mutex<Option<DatabaseConnection>>,
    pub queued_bytes: AtomicUsize,
    pub queued_commands: AtomicUsize,
    pub enqueued: AtomicU64,
    pub written: AtomicU64,
    pub dropped: AtomicU64,
    pub disabled: AtomicBool,
    pub ready: watch::Sender<ReadyState>,
    pub open_error: Mutex<Option<String>>,
    pub done: watch::Sender<bool>,
    pub queue: QueueConfig,
    pub journal: String,
    pub redact_gmcp_auth: bool,
}

impl Shared {
    pub(crate) fn disable(&self, reason: &str) {
        if !self.disabled.swap(true, Ordering::Relaxed) {
            tracing::error!(reason, "diagnostics disabled");
        }
    }

    pub(crate) fn mark_ready(&self) {
        self.ready.send_replace(ReadyState::Ready);
    }

    pub(crate) fn mark_failed(&self, error: String) {
        tracing::error!(error = %error, "diagnostics worker failed");
        *self.open_error.lock().unwrap() = Some(error);
        self.ready.send_replace(ReadyState::Failed);
    }

    pub(crate) fn finish(&self) {
        self.done.send_replace(true);
    }
}

pub(crate) struct Queue {
    pub tx: mpsc::Sender<Command>,
    pub shared: Arc<Shared>,
}

impl Queue {
    pub(crate) fn enqueue(&self, command: Command) -> bool {
        let control = command.is_control();
        if self.shared.disabled.load(Ordering::Relaxed) && !control {
            return false;
        }
        let size = command.size();
        if !control && size > self.shared.queue.max_bytes {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            self.shared.disable("event exceeds queue byte cap");
            return false;
        }
        let previous = self.shared.queued_bytes.fetch_add(size, Ordering::Relaxed);
        if !control && previous.saturating_add(size) > self.shared.queue.max_bytes {
            self.shared.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            self.shared.disable("queue byte cap reached");
            return false;
        }

        self.shared.enqueued.fetch_add(1, Ordering::Relaxed);
        self.shared.queued_commands.fetch_add(1, Ordering::Relaxed);
        if let Err(error) = self.tx.try_send(command) {
            self.shared.queued_bytes.fetch_sub(size, Ordering::Relaxed);
            self.shared.queued_commands.fetch_sub(1, Ordering::Relaxed);
            self.shared.enqueued.fetch_sub(1, Ordering::Relaxed);
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            self.shared
                .disable(&format!("queue rejected event: {error}"));
            return false;
        }
        true
    }
}

pub(crate) async fn run(
    db: DatabaseConnection,
    mut rx: mpsc::Receiver<Command>,
    shared: Arc<Shared>,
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
        match write_batch(&db, &mut seqs, batch, shared.redact_gmcp_auth).await {
            Ok((next, written)) => {
                seqs = next;
                shared.written.fetch_add(written, Ordering::Relaxed);
            }
            Err(error) => {
                shared.disable(&format!("database write failed: {error}"));
                break;
            }
        }
        for ack in acks {
            let _ = ack.send(());
        }
        if shutdown {
            break;
        }
    }
    shared.finish();
}

async fn write_batch(
    db: &DatabaseConnection,
    seqs: &mut HashMap<String, (i64, i64)>,
    batch: Vec<Command>,
    redact_gmcp_auth: bool,
) -> Result<(HashMap<String, (i64, i64)>, u64), DbErr> {
    let mut next_seqs = std::mem::take(seqs);
    let result = db
        .transaction::<_, (HashMap<String, (i64, i64)>, u64), DbErr>(move |txn| {
            Box::pin(async move {
                let mut pending = Vec::new();
                let mut written = 0u64;
                for command in batch {
                    match command {
                        Command::Start {
                            uuid,
                            start,
                            journal,
                            started_at_micros,
                        } => {
                            flush_events(txn, &mut pending).await?;
                            let session = sessions::ActiveModel {
                                uuid: Set(uuid.clone()),
                                started_at: Set(started_at_micros),
                                ended_at: Set(None),
                                end_reason: Set(None),
                                endpoint: Set(start.endpoint),
                                client_version: Set(start.client_version),
                                journal: Set(journal),
                                ..Default::default()
                            }
                            .insert(txn)
                            .await?;
                            next_seqs.insert(uuid, (session.id, 0));
                            written += 1;
                        }
                        Command::Event {
                            session_uuid,
                            event,
                            recorded_at_micros,
                        } => {
                            let Some((session_id, seq)) = next_seqs.get_mut(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping event without session start");
                                continue;
                            };
                            *seq += 1;
                            let origin = event.origin;
                            let kind = event.kind;
                            let (payload, detail) = event_detail(event, redact_gmcp_auth);
                            pending.push(protocol_logical::ActiveModel {
                                session_id: Set(*session_id),
                                seq: Set(*seq),
                                origin: Set(origin.as_str().to_owned()),
                                recorded_at: Set(recorded_at_micros),
                                kind: Set(kind.as_str().to_owned()),
                                payload: Set(payload.map(|bytes| bytes.to_vec())),
                                detail: Set(detail),
                                ..Default::default()
                            });
                            written += 1;
                            if pending.len() >= 100 {
                                flush_events(txn, &mut pending).await?;
                            }
                        }
                        Command::End {
                            session_uuid,
                            reason,
                            ended_at_micros,
                        } => {
                            flush_events(txn, &mut pending).await?;
                            let Some((session_id, _)) = next_seqs.remove(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping end without session start");
                                continue;
                            };
                            sessions::ActiveModel {
                                id: Set(session_id),
                                ended_at: Set(Some(ended_at_micros)),
                                end_reason: Set(Some(reason.as_str().to_owned())),
                                ..Default::default()
                            }
                            .update(txn)
                            .await?;
                            written += 1;
                        }
                        Command::Flush { .. } => {}
                        Command::Shutdown => {
                            flush_events(txn, &mut pending).await?;
                            let open: Vec<i64> =
                                next_seqs.values().map(|(session_id, _)| *session_id).collect();
                            let ended_at = now_micros();
                            for session_id in open {
                                sessions::ActiveModel {
                                    id: Set(session_id),
                                    ended_at: Set(Some(ended_at)),
                                    end_reason: Set(Some(
                                        SessionEndReason::Error.as_str().to_owned(),
                                    )),
                                    ..Default::default()
                                }
                                .update(txn)
                                .await?;
                                written += 1;
                            }
                            next_seqs.clear();
                        }
                    }
                }
                flush_events(txn, &mut pending).await?;
                Ok((next_seqs, written))
            })
        })
        .await;
    match result {
        Ok(value) => Ok(value),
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

fn event_detail(
    mut event: ProtocolEvent,
    redact_gmcp_auth: bool,
) -> (Option<bytes::Bytes>, Option<String>) {
    let payload = event.payload;
    let redacted = redact_gmcp_auth && is_sensitive_gmcp(event.detail.as_ref(), payload.as_deref());
    let detail_payload = payload.as_deref();
    let mut detail = event.detail.take().map(|detail| {
        if redacted {
            redacted_detail_json(&detail, detail_payload)
        } else {
            detail_json(&detail, detail_payload)
        }
    });
    if let Some(frames) = event.frames.take() {
        let mut value = detail.take().unwrap_or_else(|| json!({}));
        if let Some(object) = value.as_object_mut() {
            object.insert("frames".to_owned(), frames_json(frames));
        }
        detail = Some(value);
    }
    let payload = if redacted { None } else { payload };
    (payload, detail.map(|value| value.to_string()))
}

fn is_sensitive_gmcp(detail: Option<&ProtocolDetail>, payload: Option<&[u8]>) -> bool {
    let Some(ProtocolDetail::Subnegotiation {
        option: TelnetOption::Gmcp,
    }) = detail
    else {
        return false;
    };
    let Some(payload) = payload else {
        return false;
    };
    let text = String::from_utf8_lossy(payload);
    let Some(package) = text.split_whitespace().next() else {
        return false;
    };
    let package = package.to_ascii_lowercase();
    ["login", "auth", "password", "account"]
        .iter()
        .any(|needle| package.contains(needle))
}

fn redacted_detail_json(detail: &ProtocolDetail, payload: Option<&[u8]>) -> Value {
    match detail {
        ProtocolDetail::Subnegotiation { option } => {
            let text = String::from_utf8_lossy(payload.unwrap_or_default());
            let package = text.split_whitespace().next().unwrap_or("").to_owned();
            json!({
                "option": option.name(),
                "option_byte": option.byte(),
                "package": package,
                "redacted": true,
                "bytes": payload.map_or(0, |payload| payload.len()),
            })
        }
        _ => detail_json(detail, payload),
    }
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
