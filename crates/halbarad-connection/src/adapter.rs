use std::collections::VecDeque;
use std::io;

use crate::events::{ConnectionEvent, ServerLine, ServerPrompt};
use crate::traits::{MudConnection, TerminalSize};
use bytes::BytesMut;
use halbarad_telnet::codec::{TelnetEvent, encode_subnegotiation};
use halbarad_telnet::protocol::{TelnetCommand, TelnetOption};
use halbarad_telnet::session::{SessionConfig, TelnetSession};
use halbarad_telnet::{
    CharacterEncoding, MccpEncoder, ServerLine as BufferServerLine, ServerOutputBuffer,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroize;

/// Telnet-aware TCP connection.
///
/// Negotiation, NAWS, and terminal-type handling live in this module; this
/// adapter owns the socket, line assembly, and the async `MudConnection` shape.
pub struct TelnetConnection {
    stream: Option<TcpStream>,
    session: TelnetSession,
    input: BytesMut,
    output: ServerOutputBuffer,
    events: VecDeque<ConnectionEvent>,
    mccp3: Option<MccpEncoder>,
    encoding: CharacterEncoding,
}

impl TelnetConnection {
    pub fn new() -> Self {
        Self {
            stream: None,
            session: TelnetSession::new(SessionConfig::default()),
            input: BytesMut::new(),
            output: ServerOutputBuffer::new(),
            events: VecDeque::new(),
            mccp3: None,
            encoding: CharacterEncoding::Utf8,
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

    async fn write_outgoing(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(encoder) = self.mccp3.as_mut() {
            let mut encoded = Vec::new();
            encoder
                .encode(bytes, &mut encoded)
                .map_err(|error| io::Error::other(error.to_string()))?;
            let result = self.write_bytes(&encoded).await;
            encoded.zeroize();
            result
        } else {
            self.write_bytes(bytes).await
        }
    }

    async fn handle_events(&mut self, events: Vec<TelnetEvent>) -> io::Result<()> {
        for event in events {
            match event {
                TelnetEvent::Data(bytes) => self.push_data(&bytes),
                TelnetEvent::Send(bytes) => self.write_outgoing(&bytes).await?,
                TelnetEvent::Command(TelnetCommand::GoAhead) => {
                    if let Some(prompt) = self.output.snapshot_prompt() {
                        self.events
                            .push_back(ConnectionEvent::ServerPrompt(ServerPrompt {
                                text: prompt.text,
                                generation: prompt.generation,
                            }));
                    }
                    self.events.push_back(ConnectionEvent::Ready);
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    if option == TelnetOption::Gmcp {
                        tracing::trace!(
                            direction = "in",
                            payload = %String::from_utf8_lossy(&payload),
                            "gmcp payload"
                        );
                    }
                    self.events
                        .push_back(ConnectionEvent::Subnegotiation { option, payload });
                }
                TelnetEvent::EchoMode { enabled, sga } => {
                    self.events
                        .push_back(ConnectionEvent::Echo { enabled, sga });
                }
                TelnetEvent::GmcpReady => {
                    self.events.push_back(ConnectionEvent::GmcpReady);
                }
                TelnetEvent::GmcpDisabled => {
                    self.events.push_back(ConnectionEvent::GmcpDisabled);
                }
                TelnetEvent::Charset { encoding } => {
                    self.encoding = encoding;
                    self.events.push_back(ConnectionEvent::Charset(encoding));
                }
                TelnetEvent::Compression { enabled, option } => {
                    if option == halbarad_telnet::TelnetOption::Mccp3 {
                        self.mccp3 = enabled.then(MccpEncoder::new);
                    }
                    let state = if enabled { "enabled" } else { "disabled" };
                    self.events.push_back(ConnectionEvent::Status(format!(
                        "{} compression {state}",
                        option.name()
                    )));
                }
                TelnetEvent::Error(error) => {
                    self.events
                        .push_back(ConnectionEvent::Status(format!("telnet error: {error}")));
                }
                TelnetEvent::Command(_) | TelnetEvent::Negotiation { .. } => {}
            }
        }
        Ok(())
    }

    fn push_data(&mut self, bytes: &[u8]) {
        let mut lines = Vec::<BufferServerLine>::new();
        let decoded = self.encoding.decode(bytes);
        self.output.feed(&decoded, &mut lines);
        for line in lines {
            self.events
                .push_back(ConnectionEvent::ServerLine(ServerLine {
                    text: line.text,
                    generation: line.generation,
                }));
        }
    }

    fn flush_pending_prompt(&mut self) {
        if let Some(prompt) = self.output.take_prompt() {
            self.events
                .push_back(ConnectionEvent::ServerLine(ServerLine {
                    text: prompt.text,
                    generation: prompt.generation,
                }));
        }
    }

    async fn send_wire(&mut self, line: &str) -> io::Result<()> {
        let mut encoded = self.encoding.encode(line);
        let mut bytes = self.session.encode_client_data(&encoded);
        bytes.extend_from_slice(b"\r\n");
        encoded.zeroize();
        let result = self.write_outgoing(&bytes).await;
        bytes.zeroize();
        result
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
        stream.set_nodelay(true)?;
        self.stream = Some(stream);
        self.session = TelnetSession::new(SessionConfig::default());
        self.mccp3 = None;
        self.encoding = CharacterEncoding::Utf8;
        self.input.clear();
        self.output.clear();
        self.events.clear();

        let events = self.session.start();
        self.handle_events(events).await?;
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        if line.is_empty() {
            self.flush_pending_prompt();
        }
        // The client has moved past the displayed prompt. Clearing it here
        // makes any server text appended to the old prompt a fresh generation
        // instead of a same-generation prompt update.
        self.output.clear();
        self.send_wire(line).await
    }

    async fn send_secret(&mut self, line: &str) -> Result<(), Self::Error> {
        self.output.clear();
        self.send_wire(line).await
    }

    async fn send_gmcp(&mut self, message: &str) -> Result<(), Self::Error> {
        let enabled = self.session.remote_enabled().contains(&TelnetOption::Gmcp);
        if !enabled {
            return Ok(());
        }
        tracing::trace!(direction = "out", payload = %message, "gmcp payload");
        let mut bytes = Vec::new();
        encode_subnegotiation(TelnetOption::Gmcp, message.as_bytes(), &mut bytes);
        let result = self.write_outgoing(&bytes).await;
        bytes.zeroize();
        result
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut input = self.encoding.encode_bytes(bytes);
        let mut encoded = self.session.encode_client_data(&input);
        input.zeroize();
        let result = self.write_outgoing(&encoded).await;
        encoded.zeroize();
        result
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
                Ok(0) => {
                    return self.output.take_prompt().map(|prompt| {
                        ConnectionEvent::ServerLine(ServerLine {
                            text: prompt.text,
                            generation: prompt.generation,
                        })
                    });
                }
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
        self.mccp3 = None;
        self.input.clear();
        self.output.clear();
        self.events.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn forwards_gmcp_disabled() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::GmcpDisabled])
            .await
            .unwrap();

        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::GmcpDisabled)
        );
    }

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
            Some(ConnectionEvent::ServerPrompt(ServerPrompt {
                text: "prompt> ".to_owned(),
                generation: 1,
            }))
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
            Some(ConnectionEvent::ServerLine(ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            }))
        );
        assert_eq!(connection.output.current(), "world");
        assert_eq!(connection.output.take().as_deref(), Some("world"));
    }

    #[test]
    fn replaces_prompt_on_carriage_return() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"HP: 100> \rHP: 90> ");
        assert!(connection.events.is_empty());
        assert_eq!(connection.output.current(), "HP: 90> ");
    }

    #[test]
    fn blank_submit_flushes_pending_prompt() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"trailing text");
        connection.flush_pending_prompt();
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::ServerLine(ServerLine {
                text: "trailing text".to_owned(),
                generation: 1,
            }))
        );
        assert!(connection.output.is_empty());
    }

    #[tokio::test]
    async fn decodes_latin1_prompt_lines() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::Charset {
                encoding: CharacterEncoding::Latin1,
            }])
            .await
            .unwrap();
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::Charset(CharacterEncoding::Latin1))
        );
        connection.push_data(b"Caf\xe9\r\n");
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::ServerLine(ServerLine {
                text: "Café".to_owned(),
                generation: 1,
            }))
        );
    }

    #[tokio::test]
    async fn secret_send_discards_pending_prompt() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"Password: ");
        assert!(!connection.output.is_empty());
        let _ = connection.send_secret("hunter2").await;
        assert!(connection.output.is_empty());
    }

    #[tokio::test]
    async fn tracks_mccp3_encoder_state() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::Compression {
                enabled: true,
                option: halbarad_telnet::TelnetOption::Mccp3,
            }])
            .await
            .unwrap();
        assert!(connection.mccp3.is_some());
        connection
            .handle_events(vec![TelnetEvent::Compression {
                enabled: false,
                option: halbarad_telnet::TelnetOption::Mccp3,
            }])
            .await
            .unwrap();
        assert!(connection.mccp3.is_none());
    }

    #[tokio::test]
    async fn mccp3_compresses_client_data() {
        use halbarad_telnet::MccpDecoder;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio::time::{Duration, timeout};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(&[255, 251, 87]).await.unwrap(); // IAC WILL MCCP3

            let mut raw = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0);
                raw.extend_from_slice(&buffer[..read]);
                if let Some(position) = raw
                    .windows(5)
                    .position(|window| window == [255, 250, 87, 255, 240])
                {
                    raw.drain(..position + 5);
                    break;
                }
            }

            let mut decoder = MccpDecoder::new();
            let mut decoded = Vec::new();
            loop {
                if !raw.is_empty() {
                    decoder.feed(&raw, &mut decoded).unwrap();
                    raw.clear();
                }
                if decoded.windows(7).any(|window| window == b"hello\r\n") {
                    break;
                }
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0);
                raw.extend_from_slice(&buffer[..read]);
            }
            decoded
        });

        let mut connection = TelnetConnection::new();
        connection.connect(&address.to_string()).await.unwrap();

        let mut enabled = false;
        for _ in 0..10 {
            match connection.next_event().await {
                Some(ConnectionEvent::Status(status))
                    if status.contains("MCCP3 compression enabled") =>
                {
                    enabled = true;
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        assert!(enabled);
        connection.send_line("hello").await.unwrap();

        let decoded = timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(decoded.windows(7).any(|window| window == b"hello\r\n"));
    }
}
