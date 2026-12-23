use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use halbarad_protocol::{ProtocolObservation, SessionEndDetail, SessionEndReason, SessionStart};
use halbarad_telnet::{OutboundFrame, TelnetOption};
use sea_orm::{
    ActiveModelTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait, Set,
    TransactionTrait,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use vte::{Params, Perform};

use crate::entities::{protocol_logical, sessions};
use crate::util::now_micros;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadyState {
    Pending,
    Ready,
    Failed,
}

#[derive(Clone, Copy)]
struct SessionState {
    id: i64,
    seq: i64,
    event_count: i64,
    payload_bytes: i64,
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
        event: ProtocolObservation,
        recorded_at_micros: i64,
    },
    End {
        session_uuid: String,
        reason: SessionEndReason,
        detail: Option<SessionEndDetail>,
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
}

pub(crate) struct Shared {
    pub db: Mutex<Option<DatabaseConnection>>,
    pub queued_commands: AtomicUsize,
    pub enqueued: AtomicU64,
    pub written: AtomicU64,
    pub dropped: AtomicU64,
    pub disabled: AtomicBool,
    pub ready: watch::Sender<ReadyState>,
    pub open_error: Mutex<Option<String>>,
    pub done: watch::Sender<bool>,
    pub journal: String,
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
        if self.shared.disabled.load(Ordering::Relaxed) && !command.is_control() {
            return false;
        }

        self.shared.enqueued.fetch_add(1, Ordering::Relaxed);
        self.shared.queued_commands.fetch_add(1, Ordering::Relaxed);
        if let Err(error) = self.tx.try_send(command) {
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
    let mut seqs: HashMap<String, SessionState> = HashMap::new();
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
        match write_batch(&db, &mut seqs, batch).await {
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
    seqs: &mut HashMap<String, SessionState>,
    batch: Vec<Command>,
) -> Result<(HashMap<String, SessionState>, u64), DbErr> {
    let mut next_seqs = std::mem::take(seqs);
    let result = db
        .transaction::<_, (HashMap<String, SessionState>, u64), DbErr>(move |txn| {
            Box::pin(async move {
                let mut pending = Vec::new();
                let mut dirty_stats: HashMap<i64, (i64, i64)> = HashMap::new();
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
                                end_detail: Set(None),
                                endpoint: Set(start.endpoint),
                                client_version: Set(start.client_version),
                                journal: Set(journal),
                                event_count: Set(0),
                                payload_bytes: Set(0),
                                ..Default::default()
                            }
                            .insert(txn)
                            .await?;
                            next_seqs.insert(
                                uuid,
                                SessionState {
                                    id: session.id,
                                    seq: 0,
                                    event_count: 0,
                                    payload_bytes: 0,
                                },
                            );
                            written += 1;
                        }
                        Command::Event {
                            session_uuid,
                            event,
                            recorded_at_micros,
                        } => {
                            let origin = event.origin();
                            let kind = event.kind();
                            let EventColumns {
                                payload,
                                meta,
                                preview,
                                gmcp_module,
                                payload_bytes,
                            } = observation_columns(event);
                            let Some(state) = next_seqs.get_mut(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping event without session start");
                                continue;
                            };
                            state.seq += 1;
                            state.event_count += 1;
                            state.payload_bytes = state.payload_bytes.saturating_add(payload_bytes);
                            let session_id = state.id;
                            let seq = state.seq;
                            let event_count = state.event_count;
                            let total_payload_bytes = state.payload_bytes;
                            pending.push(protocol_logical::ActiveModel {
                                session_id: Set(session_id),
                                seq: Set(seq),
                                origin: Set(origin.as_str().to_owned()),
                                recorded_at: Set(recorded_at_micros),
                                kind: Set(kind.to_owned()),
                                payload: Set(payload.map(|bytes| bytes.to_vec())),
                                meta: Set(meta),
                                preview: Set(preview),
                                gmcp_module: Set(gmcp_module),
                                payload_bytes: Set(payload_bytes),
                                ..Default::default()
                            });
                            dirty_stats.insert(session_id, (event_count, total_payload_bytes));
                            written += 1;
                            if pending.len() >= 100 {
                                flush_events(txn, &mut pending).await?;
                            }
                        }
                        Command::End {
                            session_uuid,
                            reason,
                            detail,
                            ended_at_micros,
                        } => {
                            flush_events(txn, &mut pending).await?;
                            let Some(state) = next_seqs.remove(&session_uuid) else {
                                tracing::warn!(%session_uuid, "dropping end without session start");
                                continue;
                            };
                            sessions::ActiveModel {
                                id: Set(state.id),
                                ended_at: Set(Some(ended_at_micros)),
                                end_reason: Set(Some(reason.as_str().to_owned())),
                                end_detail: Set(
                                    detail.map(|detail| detail.as_str().to_owned())
                                ),
                                event_count: Set(state.event_count),
                                payload_bytes: Set(state.payload_bytes),
                                ..Default::default()
                            }
                            .update(txn)
                            .await?;
                            dirty_stats.remove(&state.id);
                            written += 1;
                        }
                        Command::Flush { .. } => {}
                        Command::Shutdown => {
                            flush_events(txn, &mut pending).await?;
                            let ended_at = now_micros();
                            let open: Vec<SessionState> = next_seqs.values().copied().collect();
                            for state in open {
                                sessions::ActiveModel {
                                    id: Set(state.id),
                                    ended_at: Set(Some(ended_at)),
                                    end_reason: Set(Some(
                                        SessionEndReason::Error.as_str().to_owned(),
                                    )),
                                    end_detail: Set(Some(
                                        SessionEndDetail::Shutdown.as_str().to_owned(),
                                    )),
                                    event_count: Set(state.event_count),
                                    payload_bytes: Set(state.payload_bytes),
                                    ..Default::default()
                                }
                                .update(txn)
                                .await?;
                                written += 1;
                            }
                            next_seqs.clear();
                            dirty_stats.clear();
                        }
                    }
                }
                flush_events(txn, &mut pending).await?;
                for (session_id, (event_count, payload_bytes)) in dirty_stats {
                    sessions::ActiveModel {
                        id: Set(session_id),
                        event_count: Set(event_count),
                        payload_bytes: Set(payload_bytes),
                        ..Default::default()
                    }
                    .update(txn)
                    .await?;
                }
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

#[derive(Default)]
struct EventColumns {
    payload: Option<bytes::Bytes>,
    meta: Option<String>,
    preview: Option<String>,
    gmcp_module: Option<String>,
    payload_bytes: i64,
}

fn payload_bytes(payload: &bytes::Bytes) -> i64 {
    i64::try_from(payload.len()).unwrap_or(i64::MAX)
}

fn observation_columns(observation: ProtocolObservation) -> EventColumns {
    match observation {
        ProtocolObservation::ApplicationData {
            encoding, payload, ..
        } => {
            let decoded = encoding.decode(&payload);
            let (preview, ansi) = strip_ansi(&String::from_utf8_lossy(&decoded));
            EventColumns {
                payload_bytes: payload_bytes(&payload),
                payload: Some(payload),
                meta: Some(
                    json!({
                        "ansi": ansi,
                        "encoding": encoding.as_str(),
                    })
                    .to_string(),
                ),
                preview: Some(preview),
                gmcp_module: None,
            }
        }
        ProtocolObservation::TelnetSend {
            frames, payload, ..
        } => EventColumns {
            payload_bytes: payload_bytes(&payload),
            payload: Some(payload),
            meta: Some(json!({ "frames": frames_json(frames) }).to_string()),
            ..Default::default()
        },
        ProtocolObservation::Negotiation {
            command, option, ..
        } => EventColumns {
            meta: Some(
                json!({
                    "command": command.name(),
                    "option": option.name(),
                    "option_byte": option.byte(),
                })
                .to_string(),
            ),
            ..Default::default()
        },
        ProtocolObservation::Subnegotiation {
            option, payload, ..
        } => {
            let text = String::from_utf8_lossy(&payload).into_owned();
            let module = text.split_whitespace().next().unwrap_or("").to_owned();
            let gmcp_module =
                (option == TelnetOption::Gmcp && !module.is_empty()).then(|| module.clone());
            EventColumns {
                payload_bytes: payload_bytes(&payload),
                payload: Some(payload),
                meta: Some(
                    json!({
                        "option": option.name(),
                        "option_byte": option.byte(),
                        "module": module,
                        "payload_text": text,
                    })
                    .to_string(),
                ),
                gmcp_module,
                ..Default::default()
            }
        }
        ProtocolObservation::Compression {
            enabled, option, ..
        } => EventColumns {
            meta: Some(
                json!({
                    "enabled": enabled,
                    "option": option.name(),
                    "option_byte": option.byte(),
                })
                .to_string(),
            ),
            ..Default::default()
        },
        ProtocolObservation::Echo { enabled, sga, .. } => EventColumns {
            meta: Some(json!({ "enabled": enabled, "sga": sga }).to_string()),
            ..Default::default()
        },
        ProtocolObservation::Charset { encoding, .. } => EventColumns {
            meta: Some(json!({ "encoding": encoding.as_str() }).to_string()),
            ..Default::default()
        },
        ProtocolObservation::GmcpReady { .. } | ProtocolObservation::GmcpDisabled { .. } => {
            EventColumns::default()
        }
        ProtocolObservation::Command { command, .. } => EventColumns {
            meta: Some(json!({ "command": command.name() }).to_string()),
            ..Default::default()
        },
        ProtocolObservation::Secret { bytes, channel, .. } => EventColumns {
            meta: Some(
                json!({
                    "redacted": true,
                    "bytes": bytes,
                    "channel": channel,
                })
                .to_string(),
            ),
            ..Default::default()
        },
        ProtocolObservation::Error { message, .. } => EventColumns {
            meta: Some(json!({ "message": message }).to_string()),
            ..Default::default()
        },
    }
}

struct AnsiStripper {
    text: String,
    ansi: bool,
}

impl Perform for AnsiStripper {
    fn print(&mut self, c: char) {
        self.text.push(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | b'\r' | b'\t' => self.text.push(byte as char),
            _ => self.ansi = true,
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {
        self.ansi = true;
    }

    fn put(&mut self, _byte: u8) {}

    fn unhook(&mut self) {}

    fn osc_dispatch(&mut self, _params: &[&[u8]], _bell_terminated: bool) {
        self.ansi = true;
    }

    fn csi_dispatch(
        &mut self,
        _params: &Params,
        _intermediates: &[u8],
        _ignore: bool,
        _action: char,
    ) {
        self.ansi = true;
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, _byte: u8) {
        self.ansi = true;
    }
}

fn strip_ansi(input: &str) -> (String, bool) {
    let mut parser = vte::Parser::new();
    let mut stripper = AnsiStripper {
        text: String::with_capacity(input.len()),
        ansi: false,
    };
    parser.advance(&mut stripper, input.as_bytes());
    (stripper.text, stripper.ansi)
}

fn frames_json(frames: Vec<OutboundFrame>) -> Value {
    Value::Array(
        frames
            .into_iter()
            .map(|frame| match frame {
                OutboundFrame::Command(command) => {
                    json!({ "type": "command", "command": command.name() })
                }
                OutboundFrame::Negotiation { command, option } => json!({
                    "type": "negotiation",
                    "command": command.name(),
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use halbarad_protocol::Origin;
    use halbarad_telnet::CharacterEncoding;
    use tokio::sync::{mpsc, watch};

    use super::*;

    fn shared() -> Arc<Shared> {
        Arc::new(Shared {
            db: Mutex::new(None),
            queued_commands: AtomicUsize::new(0),
            enqueued: AtomicU64::new(0),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            disabled: AtomicBool::new(false),
            ready: watch::channel(ReadyState::Pending).0,
            open_error: Mutex::new(None),
            done: watch::channel(false).0,
            journal: "{}".to_owned(),
        })
    }

    fn event() -> Command {
        Command::Event {
            session_uuid: "session".to_owned(),
            event: ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: bytes::Bytes::from_static(b"hello"),
            },
            recorded_at_micros: 0,
        }
    }

    #[test]
    fn strips_csi_osc_and_dcs() {
        let (text, ansi) =
            strip_ansi("a\x1b[31mb\x1b[0m\x1b]0;title\x07c\x1bP1;2|payload\x1b\\d\n");
        assert_eq!(text, "abcd\n");
        assert!(ansi);
    }

    #[test]
    fn queue_overflow_disables_and_end_bypasses() {
        let (tx, mut rx) = mpsc::channel(1);
        let shared = shared();
        let queue = Queue {
            tx,
            shared: shared.clone(),
        };

        assert!(queue.enqueue(event()));
        assert!(!queue.enqueue(event()));
        assert!(shared.disabled.load(Ordering::Relaxed));

        let _ = rx.try_recv();
        assert!(queue.enqueue(Command::End {
            session_uuid: "session".to_owned(),
            reason: SessionEndReason::Normal,
            detail: None,
            ended_at_micros: 0,
        }));
        assert!(matches!(rx.try_recv(), Ok(Command::End { .. })));
    }
}
