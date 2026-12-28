use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use halbarad_engine::{Engine, EngineAction, TelnetEngine};
use halbarad_protocol::{ProtocolJournal, SessionEndDetail};
use halbarad_script::{ConfigLoadOutcome, PreparedConfigLoad, ScriptedEngine};

use super::connection::{ConnectionSlot, connect_owned};

/// Supervisor-owned connection, VM, and GMCP lifecycle state.
pub(super) struct SessionLifecycle {
    endpoint: String,
    connection: ConnectionSlot,
    journal: Option<Arc<dyn ProtocolJournal>>,
    engine: ScriptedEngine<TelnetEngine>,
    started: Instant,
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

    /// Begin opening the transport without mutating the transport slot until
    /// the attempt completes on the event loop.
    pub(super) fn prepare_connect(
        &mut self,
        endpoint: &str,
    ) -> io::Result<Pin<Box<dyn Future<Output = io::Result<ConnectionSlot>>>>> {
        if self.is_connected() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already connected",
            ));
        }
        let gmcp_modules = self.engine.gmcp_modules();
        self.engine.reset_connection();
        Ok(Box::pin(connect_owned(
            endpoint.to_owned(),
            self.journal.clone(),
            Some(gmcp_modules),
        )))
    }

    /// Install a successfully opened transport and run connect hooks.
    pub(super) fn apply_connected(
        &mut self,
        endpoint: String,
        connection: ConnectionSlot,
    ) -> Vec<EngineAction> {
        self.connection = connection;
        let actions = self.engine.connection_connected();
        self.sync_gmcp_modules();
        self.endpoint = endpoint;
        actions
    }

    /// Open the transport, preserving the current VM and advertising its
    /// effective GMCP modules. Connect hooks run only after transport success.
    pub(super) async fn connect(&mut self, endpoint: &str) -> io::Result<Vec<EngineAction>> {
        let connection = self.prepare_connect(endpoint)?.await?;
        Ok(self.apply_connected(endpoint.to_owned(), connection))
    }

    /// Begin closing the transport without running disconnect hooks yet.
    pub(super) fn prepare_disconnect(
        &mut self,
        detail: SessionEndDetail,
    ) -> Pin<Box<dyn Future<Output = io::Result<()>>>> {
        let mut closing = self.connection.take();
        Box::pin(async move { closing.close_with_detail(detail).await })
    }

    /// Complete a disconnect: reset connection-scoped engine/script state, run
    /// disconnect hooks once, and return to the disconnected endpoint.
    pub(super) fn apply_disconnected(&mut self, close_result: io::Result<()>) -> DisconnectOutcome {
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

    /// Reset the VM, load prepared config scripts/packages, and sync GMCP modules.
    pub(super) fn reload_config_connected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> anyhow::Result<ConfigLoadOutcome> {
        let outcome = self
            .engine
            .reload_config_connected_prepared(gmcp_modules, prepared)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        self.sync_gmcp_modules();
        Ok(outcome)
    }

    /// Replace the disconnected VM and load prepared config scripts/packages.
    pub(super) fn reload_config_disconnected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> anyhow::Result<ConfigLoadOutcome> {
        let outcome = self
            .engine
            .reload_config_disconnected_prepared(gmcp_modules, prepared)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        self.endpoint = "disconnected".to_owned();
        self.started = Instant::now();
        Ok(outcome)
    }

    /// Reset the VM to empty, clear script/package load state, and reactivate
    /// connected GMCP if it was ready before the reset.
    pub(super) fn reset_script_vm(&mut self) -> anyhow::Result<Vec<EngineAction>> {
        let gmcp_was_ready = self
            .engine
            .reset_vm()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let mut actions = vec![EngineAction::ClearCharacter];
        if gmcp_was_ready {
            actions.extend(self.engine.activate_connected_gmcp());
        }
        actions.push(EngineAction::Notice("Reset: script VM cleared".to_owned()));
        self.sync_gmcp_modules();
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
