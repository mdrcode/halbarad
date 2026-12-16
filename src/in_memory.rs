use std::collections::VecDeque;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::future::pending;

use halbarad_connection::ConnectionEvent;
use halbarad_connection::{MudConnection, TerminalSize};

const MAX_BULK_LINES: usize = 100_000;

/// In-memory fixture connection used to exercise the shell without a server.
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
        if let Some(events) = stream_events(line) {
            self.events.extend(events);
            return Ok(());
        }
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

fn stream_events(line: &str) -> Option<Vec<ConnectionEvent>> {
    let line = line.trim();
    if line == "stream" {
        return Some(vec![
            ConnectionEvent::Chunk("Hello ".to_owned()),
            ConnectionEvent::Chunk("from ".to_owned()),
            ConnectionEvent::Chunk("the in-memory connection.\n".to_owned()),
            ConnectionEvent::Chunk("Partial tail stays live.".to_owned()),
            ConnectionEvent::Status("fixture stream: partial tail live".to_owned()),
        ]);
    }

    let rest = line.strip_prefix("stream ")?;
    Some(match rest.trim().parse::<usize>() {
        Ok(count) if count > 0 => {
            let requested = count;
            let count = count.min(MAX_BULK_LINES);
            vec![
                ConnectionEvent::Chunk(bulk_text(count)),
                ConnectionEvent::Status(format!(
                    "bulk stream: {count} lines{}",
                    if requested > count { " (capped)" } else { "" }
                )),
            ]
        }
        _ => vec![ConnectionEvent::Status("usage: stream [count]".to_owned())],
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

    #[tokio::test]
    async fn stream_commands_emit_chunks() {
        let mut connection = InMemoryConnection::new();
        connection.send_line("stream 3").await.unwrap();
        assert!(matches!(
            connection.next_event().await,
            Some(ConnectionEvent::Chunk(chunk))
                if chunk.lines().count() == 3
                    && chunk.starts_with("stream 00000 | bulk scroll test\n")
        ));
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Status("bulk stream: 3 lines".to_owned()))
        );
    }

    #[tokio::test]
    async fn stream_keeps_partial_tail_live() {
        let mut connection = InMemoryConnection::new();
        connection.send_line("stream").await.unwrap();
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Chunk("Hello ".to_owned()))
        );
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Chunk("from ".to_owned()))
        );
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Chunk(
                "the in-memory connection.\n".to_owned()
            ))
        );
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Chunk(
                "Partial tail stays live.".to_owned()
            ))
        );
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Status(
                "fixture stream: partial tail live".to_owned()
            ))
        );
    }

    #[tokio::test]
    async fn invalid_stream_count_reports_usage() {
        let mut connection = InMemoryConnection::new();
        connection.send_line("stream nope").await.unwrap();
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Status("usage: stream [count]".to_owned()))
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
