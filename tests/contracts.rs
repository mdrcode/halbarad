use std::convert::Infallible;

use halbarad::component_traits::{MudConnection, MudEngine, TerminalSize, UserInterface};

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
    type Event = ();
    type Action = String;

    fn apply(&mut self, _event: Self::Event) -> Vec<Self::Action> {
        Vec::new()
    }
}

struct MockUi;

impl UserInterface for MockUi {
    type Connection = MockConnection;
    type Engine = MockEngine;
    type Error = Infallible;

    fn run(
        &mut self,
        _engine: Self::Engine,
        _connection: Self::Connection,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn contracts_are_implementable() {
    let mut ui = MockUi;
    ui.run(MockEngine, MockConnection).unwrap();
}
