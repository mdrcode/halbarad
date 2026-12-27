use std::io;
use std::sync::Arc;
use std::time::Instant;

use halbarad_engine::{Engine, EngineAction, TelnetEngine};
use halbarad_protocol::{ProtocolJournal, SessionEndDetail};
use halbarad_script::ScriptedEngine;

use super::connection::ConnectionSlot;

/// Supervisor-owned connection, VM, and GMCP lifecycle state.
pub(super) struct SessionLifecycle {
    endpoint: String,
    connection: ConnectionSlot,
    journal: Option<Arc<dyn ProtocolJournal>>,
    engine: ScriptedEngine<TelnetEngine>,
    started: Instant,
}

/// Token preserving the previous VM's connection-owned GMCP state across a
/// two-step reset (reset VM, load scripts/baseline, then activate).
pub(super) struct VmReset {
    gmcp_was_ready: bool,
    initial_actions: Vec<EngineAction>,
}

pub(super) struct DisconnectOutcome {
    pub(super) close_result: io::Result<()>,
    pub(super) actions: Vec<EngineAction>,
}

impl SessionLifecycle {
    pub(super) fn new(
        engine: ScriptedEngine<TelnetEngine>,
        journal: Option<Arc<dyn ProtocolJournal>>,
    ) -> Self {
        Self::from_parts(engine, journal, Instant::now())
    }

    fn from_parts(
        engine: ScriptedEngine<TelnetEngine>,
        journal: Option<Arc<dyn ProtocolJournal>>,
        started: Instant,
    ) -> Self {
        Self {
            endpoint: "disconnected".to_owned(),
            connection: ConnectionSlot::disconnected(),
            journal,
            engine,
            started,
        }
    }

    #[cfg(test)]
    pub(super) fn with_started(
        engine: ScriptedEngine<TelnetEngine>,
        journal: Option<Arc<dyn ProtocolJournal>>,
        started: Instant,
    ) -> Self {
        Self::from_parts(engine, journal, started)
    }

    #[cfg(test)]
    pub(super) fn from_parts_for_test(
        endpoint: String,
        connection: ConnectionSlot,
        journal: Option<Arc<dyn ProtocolJournal>>,
        engine: ScriptedEngine<TelnetEngine>,
        started: Instant,
    ) -> Self {
        Self {
            endpoint,
            connection,
            journal,
            engine,
            started,
        }
    }

    pub(super) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(super) fn is_connected(&self) -> bool {
        self.connection.is_connected()
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    #[cfg(test)]
    pub(super) fn started_at(&self) -> Instant {
        self.started
    }

    pub(super) fn engine(&self) -> &ScriptedEngine<TelnetEngine> {
        &self.engine
    }

    pub(super) fn engine_mut(&mut self) -> &mut ScriptedEngine<TelnetEngine> {
        &mut self.engine
    }

    pub(super) fn connection_mut(&mut self) -> &mut ConnectionSlot {
        &mut self.connection
    }

    /// Open the transport, preserving the current VM and advertising its
    /// effective GMCP modules. Connect hooks run only after transport success.
    pub(super) async fn connect(&mut self, endpoint: &str) -> io::Result<Vec<EngineAction>> {
        if self.is_connected() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already connected",
            ));
        }
        let gmcp_modules = self.engine.gmcp_modules();
        self.engine.reset_connection();
        self.connection
            .connect(endpoint, self.journal.as_ref(), Some(&gmcp_modules))
            .await?;
        let actions = self.engine.connection_connected();
        self.sync_gmcp_modules();
        self.endpoint = endpoint.to_owned();
        Ok(actions)
    }

    /// Close the transport, reset connection-scoped engine/script state, run
    /// disconnect hooks once, and return to the disconnected endpoint.
    pub(super) async fn disconnect(&mut self, detail: SessionEndDetail) -> DisconnectOutcome {
        let close_result = self.connection.close_with_detail(detail).await;
        let actions = self.engine.connection_disconnected();
        self.endpoint = "disconnected".to_owned();
        DisconnectOutcome {
            close_result,
            actions,
        }
    }

    /// Close the transport for quit/error cleanup without running disconnect
    /// hooks or changing session state.
    pub(super) async fn close_transport(&mut self, detail: SessionEndDetail) -> io::Result<()> {
        self.connection.close_with_detail(detail).await
    }

    /// Install a fresh engine while disconnected, resetting the engine clock.
    pub(super) fn replace_engine(&mut self, engine: ScriptedEngine<TelnetEngine>) {
        debug_assert!(!self.is_connected());
        self.endpoint = "disconnected".to_owned();
        self.engine = engine;
        self.started = Instant::now();
    }

    /// Replace the current VM and capture whether the old VM's connection had
    /// GMCP ready. Call `finish_vm_reset` after applying baseline/scripts.
    pub(super) fn begin_vm_reset(&mut self) -> anyhow::Result<VmReset> {
        let gmcp_was_ready = self.engine.reset_vm()?;
        Ok(VmReset {
            gmcp_was_ready,
            initial_actions: vec![EngineAction::ClearCharacter],
        })
    }

    /// Finish a two-step VM reset: emit reset actions before script-load
    /// actions, reactivate connected GMCP if it was ready before the reset,
    /// then sync effective modules to the connection.
    pub(super) fn finish_vm_reset(
        &mut self,
        reset: VmReset,
        script_actions: Vec<EngineAction>,
    ) -> Vec<EngineAction> {
        let VmReset {
            gmcp_was_ready,
            mut initial_actions,
        } = reset;
        initial_actions.extend(script_actions);
        if gmcp_was_ready {
            initial_actions.extend(self.engine.activate_connected_gmcp());
        }
        self.sync_gmcp_modules();
        initial_actions
    }

    /// Replace the VM, clear character context, and reactivate connected GMCP.
    pub(super) fn reset_script_vm(&mut self) -> anyhow::Result<Vec<EngineAction>> {
        let reset = self.begin_vm_reset()?;
        let mut actions = self.finish_vm_reset(reset, Vec::new());
        actions.push(EngineAction::Notice("Reset: script VM cleared".to_owned()));
        Ok(actions)
    }

    pub(super) fn sync_gmcp_modules(&mut self) {
        let modules = self.engine.gmcp_modules();
        self.connection.set_gmcp_modules(modules);
    }
}

#[cfg(test)]
mod tests {
    use halbarad_engine::{EngineAction, TelnetEngine};
    use halbarad_script::ScriptedEngine;

    use super::*;

    #[test]
    fn reset_script_vm_clears_scripts_and_emits_character_clear() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("marker.luau");
        std::fs::write(&path, r#"marker = "kept""#).unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&path).unwrap();
        let mut session = SessionLifecycle::new(engine, None);

        assert_eq!(
            session.reset_script_vm().unwrap(),
            [
                EngineAction::ClearCharacter,
                EngineAction::Notice("Reset: script VM cleared".to_owned()),
            ]
        );
        assert!(session.engine().scripts().is_empty());
    }
}
