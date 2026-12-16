use std::convert::Infallible;

use halbarad_connection::{MudConnection, TerminalSize};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};

struct MockConnection;

impl MudConnection for MockConnection {
    type Event = ();
    type Error = Infallible;

    async fn connect(&mut self, _endpoint: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_line(&mut self, _line: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_secret(&mut self, _line: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_bytes(&mut self, _bytes: &[u8]) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_gmcp(&mut self, _message: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn next_event(&mut self) -> Option<Self::Event> {
        None
    }

    async fn resize(&mut self, _size: TerminalSize) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

struct MockEngine;

impl MudEngine for MockEngine {
    fn apply(&mut self, _event: EngineEvent) -> Vec<EngineAction> {
        Vec::new()
    }
}

#[test]
fn ports_are_implementable() {
    let mut engine = MockEngine;
    assert!(engine.apply(EngineEvent::SecretInput).is_empty());
    let _connection = MockConnection;
}
