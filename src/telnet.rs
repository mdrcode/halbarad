use std::collections::VecDeque;
use std::io;

use bytes::BytesMut;
use halbarad_telnet::codec::TelnetEvent;
use halbarad_telnet::protocol::TelnetCommand;
use halbarad_telnet::session::{SessionConfig, TelnetSession};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::component_traits::{MudConnection, TerminalSize};
use crate::events::ConnectionEvent;

/// Telnet-aware TCP connection.
///
/// Negotiation, NAWS, and terminal-type handling live in `halbarad-telnet`; this
/// adapter owns the socket, line assembly, and the async `MudConnection` shape.
pub struct TelnetConnection {
    stream: Option<TcpStream>,
    session: TelnetSession,
    input: BytesMut,
    line_buffer: Vec<u8>,
    events: VecDeque<ConnectionEvent>,
}

impl TelnetConnection {
    pub fn new() -> Self {
        Self {
            stream: None,
            session: TelnetSession::new(SessionConfig::default()),
            input: BytesMut::new(),
            line_buffer: Vec::new(),
            events: VecDeque::new(),
        }
    }

    async fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Telnet connection is not open",
            ));
        };
        stream.write_all(bytes).await?;
        stream.flush().await?;
        Ok(())
    }

    async fn handle_events(&mut self, events: Vec<TelnetEvent>) -> io::Result<()> {
        for event in events {
            match event {
                TelnetEvent::Data(bytes) => self.push_data(&bytes),
                TelnetEvent::Send(bytes) => self.write_bytes(&bytes).await?,
                TelnetEvent::Command(TelnetCommand::GoAhead) => {
                    if let Some(prompt) = self.take_partial() {
                        self.events.push_back(ConnectionEvent::Prompt(prompt));
                    }
                    self.events.push_back(ConnectionEvent::Ready);
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    self.events
                        .push_back(ConnectionEvent::Subnegotiation { option, payload });
                }
                TelnetEvent::Command(_) | TelnetEvent::Negotiation { .. } => {}
            }
        }
        Ok(())
    }

    fn push_data(&mut self, bytes: &[u8]) {
        self.line_buffer.extend_from_slice(bytes);

        while let Some(newline) = self.line_buffer.iter().position(|byte| *byte == b'\n') {
            let line = self.line_buffer.drain(..=newline).collect::<Vec<_>>();
            let text = String::from_utf8_lossy(&line);
            self.events.push_back(ConnectionEvent::Line(
                text.trim_end_matches(['\r', '\n']).to_owned(),
            ));
        }
    }

    fn take_partial(&mut self) -> Option<String> {
        if self.line_buffer.is_empty() {
            return None;
        }
        let bytes = std::mem::take(&mut self.line_buffer);
        let text = String::from_utf8_lossy(&bytes);
        Some(text.trim_end_matches(['\r', '\n']).to_owned())
    }
}

impl Default for TelnetConnection {
    fn default() -> Self {
        Self::new()
    }
}

impl MudConnection for TelnetConnection {
    type Event = ConnectionEvent;
    type Error = io::Error;

    async fn connect(&mut self, endpoint: &str) -> Result<(), Self::Error> {
        let stream = TcpStream::connect(endpoint).await?;
        self.stream = Some(stream);
        self.input.clear();
        self.line_buffer.clear();
        self.events.clear();

        let events = self.session.start();
        self.handle_events(events).await?;
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        let mut bytes = self.session.encode_client_data(line.as_bytes());
        bytes.extend_from_slice(b"\r\n");
        self.write_bytes(&bytes).await
    }

    async fn next_event(&mut self) -> Option<Self::Event> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            if !self.input.is_empty() {
                let bytes = std::mem::take(&mut self.input);
                let events = self.session.feed(&bytes);
                if self.handle_events(events).await.is_err() {
                    return None;
                }
                if let Some(event) = self.events.pop_front() {
                    return Some(event);
                }
                continue;
            }

            let Self { stream, input, .. } = self;
            let stream = stream.as_mut()?;
            match stream.read_buf(input).await {
                Ok(0) => return self.take_partial().map(ConnectionEvent::Line),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    async fn resize(&mut self, size: TerminalSize) -> Result<(), Self::Error> {
        let events = self.session.set_window_size(size.cols, size.rows);
        self.handle_events(events).await
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.shutdown().await;
        }
        self.input.clear();
        self.line_buffer.clear();
        self.events.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ga_flushes_partial_line_and_emits_ready() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"prompt> ");
        connection
            .handle_events(vec![TelnetEvent::Command(TelnetCommand::GoAhead)])
            .await
            .unwrap();

        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::Prompt("prompt> ".to_owned()))
        );
        assert_eq!(connection.events.pop_front(), Some(ConnectionEvent::Ready));
    }

    #[test]
    fn assembles_lines_from_fragmented_data() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"hel");
        connection.push_data(b"lo\r");
        connection.push_data(b"\nworld");
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::Line("hello".to_owned()))
        );
        assert_eq!(connection.line_buffer, b"world");
        assert_eq!(connection.take_partial().as_deref(), Some("world"));
    }
}
