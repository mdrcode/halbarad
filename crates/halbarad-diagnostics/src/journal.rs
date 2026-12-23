use std::sync::Arc;

use halbarad_protocol::{
    ProtocolEmitter, ProtocolObservation, SessionEndDetail, SessionEndReason, SessionStart,
};
use uuid::Uuid;

use crate::util::now_micros;
use crate::writer::{Command, Queue};

/// Append-only logical protocol journal.
#[derive(Clone)]
pub struct ProtocolLogicalJournal {
    pub(crate) inner: Option<Arc<Queue>>,
}

impl ProtocolEmitter for ProtocolLogicalJournal {
    fn start_session(&self, start: SessionStart) -> Option<String> {
        let queue = self.inner.as_ref()?;
        let id = Uuid::now_v7().to_string();
        let command = Command::Start {
            uuid: id.clone(),
            start,
            journal: queue.shared.journal.clone(),
            started_at_micros: now_micros(),
        };
        queue.enqueue(command).then_some(id)
    }

    fn emit(&self, session_id: &str, event: ProtocolObservation) {
        let Some(queue) = self.inner.as_ref() else {
            return;
        };
        queue.enqueue(Command::Event {
            session_uuid: session_id.to_owned(),
            event,
            recorded_at_micros: now_micros(),
        });
    }

    fn end_session(
        &self,
        session_id: &str,
        reason: SessionEndReason,
        detail: Option<SessionEndDetail>,
    ) {
        let Some(queue) = self.inner.as_ref() else {
            return;
        };
        queue.enqueue(Command::End {
            session_uuid: session_id.to_owned(),
            reason,
            detail,
            ended_at_micros: now_micros(),
        });
    }
}
