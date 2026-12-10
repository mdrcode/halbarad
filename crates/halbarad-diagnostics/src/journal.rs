use std::sync::Arc;

use halbarad_connection::{ProtocolEmitter, ProtocolEvent, SessionEndReason, SessionStart};
use uuid::Uuid;

use crate::writer::{Command, Shared};

/// Append-only logical protocol journal.
#[derive(Clone)]
pub struct ProtocolLogicalJournal {
    pub(crate) inner: Option<Arc<Shared>>,
}

impl ProtocolEmitter for ProtocolLogicalJournal {
    fn start_session(&self, start: SessionStart) -> Option<String> {
        let inner = self.inner.as_ref()?;
        let id = Uuid::now_v7().to_string();
        let command = Command::Start {
            uuid: id.clone(),
            start,
            journal: inner.journal.clone(),
        };
        inner.enqueue(command).then_some(id)
    }

    fn emit(&self, session_id: &str, event: ProtocolEvent) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        inner.enqueue(Command::Event {
            session_uuid: session_id.to_owned(),
            event,
        });
    }

    fn end_session(&self, session_id: &str, reason: SessionEndReason) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        inner.enqueue(Command::End {
            session_uuid: session_id.to_owned(),
            reason,
        });
    }
}
