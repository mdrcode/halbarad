use std::collections::VecDeque;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::future::pending;

use halbarad_engine::MudEngine;

use halbarad_connection::ConnectionEvent;
use halbarad_connection::{MudConnection, TerminalSize};
use halbarad_engine::{EngineEvent, SessionEngine, ShellAction, StatusEvent};

const MAX_BULK_LINES: usize = 100_000;

/// In-memory connection used to exercise the shell without a server.
#[derive(Debug, Default)]
pub struct InMemoryConnection {
    events: VecDeque<ConnectionEvent>,
    closed: bool,
}

impl InMemoryConnection {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MudConnection for InMemoryConnection {
    type Event = ConnectionEvent;
    type Error = Infallible;

    async fn connect(&mut self, _endpoint: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        self.events
            .push_back(ConnectionEvent::Line(format!("echo: {line}")));
        self.events.push_back(ConnectionEvent::Ready);
        Ok(())
    }

    async fn send_secret(&mut self, _line: &str) -> Result<(), Self::Error> {
        self.events.push_back(ConnectionEvent::Ready);
        Ok(())
    }

    async fn send_bytes(&mut self, _bytes: &[u8]) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_gmcp(&mut self, _message: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn next_event(&mut self) -> Option<Self::Event> {
        if let Some(event) = self.events.pop_front() {
            Some(event)
        } else if self.closed {
            None
        } else {
            pending::<Option<Self::Event>>().await
        }
    }

    async fn resize(&mut self, _size: TerminalSize) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.closed = true;
        Ok(())
    }
}

/// Session engine plus demo-only stream commands.
#[derive(Debug, Default)]
pub struct DemoEngine {
    session: SessionEngine,
}

impl DemoEngine {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MudEngine for DemoEngine {
    type Event = EngineEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        if let EngineEvent::Input(line) = &event
            && let Some(actions) = stream_actions(line)
        {
            return actions;
        }
        self.session.apply(event)
    }
}

fn stream_actions(line: &str) -> Option<Vec<ShellAction>> {
    if line == "/stream" {
        let mut actions = [
            "Hello ",
            "from ",
            "the in-memory connection.\n",
            "Partial tail stays live.",
        ]
        .into_iter()
        .map(|chunk| ShellAction::StreamChunk(chunk.to_owned()))
        .collect::<Vec<_>>();
        actions.push(ShellAction::Status(StatusEvent::Text(
            "demo stream: partial tail live".to_owned(),
        )));
        return Some(actions);
    }
    let rest = line.strip_prefix("/stream ")?;
    Some(match rest.trim().parse::<usize>() {
        Ok(count) if count > 0 => {
            let requested = count;
            let count = count.min(MAX_BULK_LINES);
            vec![
                ShellAction::StreamChunk(bulk_text(count)),
                ShellAction::Status(StatusEvent::Text(format!(
                    "bulk stream: {count} lines{}",
                    if requested > count { " (capped)" } else { "" }
                ))),
            ]
        }
        _ => vec![ShellAction::Status(StatusEvent::Text(
            "usage: /stream [count]".to_owned(),
        ))],
    })
}

fn bulk_text(count: usize) -> String {
    let mut text = String::with_capacity(count * 32);
    for index in 0..count {
        let _ = writeln!(text, "stream {index:05} | bulk scroll test");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_commands_emit_chunks() {
        let mut engine = DemoEngine::new();
        let actions = engine.apply(EngineEvent::Input("/stream 3".to_owned()));
        assert!(matches!(
            &actions[0],
            ShellAction::StreamChunk(chunk)
                if chunk.lines().count() == 3
                    && chunk.starts_with("stream 00000 | bulk scroll test\n")
        ));
        assert_eq!(
            actions[1],
            ShellAction::Status(StatusEvent::Text("bulk stream: 3 lines".to_owned()))
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/stream nope".to_owned())),
            [ShellAction::Status(StatusEvent::Text(
                "usage: /stream [count]".to_owned()
            ))]
        );
    }

    #[test]
    fn bulk_text_generates_requested_lines() {
        let text = bulk_text(500);
        assert_eq!(text.lines().count(), 500);
        assert!(text.starts_with("stream 00000 | bulk scroll test\n"));
        assert!(text.ends_with("stream 00499 | bulk scroll test\n"));
    }

    #[tokio::test]
    async fn in_memory_connection_echoes() {
        let mut connection = InMemoryConnection::new();
        connection.connect("memory").await.unwrap();
        connection.send_line("hello").await.unwrap();
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Line("echo: hello".to_owned()))
        );
        assert_eq!(connection.next_event().await, Some(ConnectionEvent::Ready));
        connection.close().await.unwrap();
        assert_eq!(connection.next_event().await, None);
    }

    #[tokio::test]
    async fn in_memory_secret_send_is_silent() {
        let mut connection = InMemoryConnection::new();
        connection.connect("memory").await.unwrap();
        connection.send_secret("hunter2").await.unwrap();
        assert_eq!(connection.next_event().await, Some(ConnectionEvent::Ready));
        connection.close().await.unwrap();
        assert_eq!(connection.next_event().await, None);
    }
}
