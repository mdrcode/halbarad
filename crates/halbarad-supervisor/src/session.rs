use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use halbarad_engine::{Engine, EngineAction, TelnetEngine};
use halbarad_protocol::{ProtocolJournal, SessionEndDetail};
use halbarad_script::{ConfigLoadOutcome, ScriptedEngine};

use super::connection::ConnectionSlot;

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

    pub(super) fn connection_and_engine_mut(
        &mut self,
    ) -> (&mut ConnectionSlot, &mut ScriptedEngine<TelnetEngine>) {
        (&mut self.connection, &mut self.engine)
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

    /// Reset the VM, reload config scripts and packages, and sync GMCP modules.
    pub(super) fn reload_config_connected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> anyhow::Result<ConfigLoadOutcome> {
        let outcome = self
            .engine
            .reload_config_connected(gmcp_modules, config_scripts, script_root)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        self.sync_gmcp_modules();
        Ok(outcome)
    }

    /// Replace the disconnected VM and reload config scripts and packages.
    pub(super) fn reload_config_disconnected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> anyhow::Result<ConfigLoadOutcome> {
        let outcome = self
            .engine
            .reload_config_disconnected(gmcp_modules, config_scripts, script_root)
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
