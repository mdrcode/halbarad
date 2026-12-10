use std::collections::VecDeque;
use std::io;
use std::sync::Arc;

use crate::events::{ConnectionEvent, ServerLine, ServerPrompt};
use crate::protocol::{
    Origin, ProtocolEvent, ProtocolKind, ProtocolSink, SessionEndReason, SessionStart,
};
use crate::traits::{MudConnection, TerminalSize};
use bytes::BytesMut;
use halbarad_telnet::codec::{TelnetEvent, encode_subnegotiation};
use halbarad_telnet::protocol::{TelnetCommand, TelnetOption};
use halbarad_telnet::session::{SessionConfig, TelnetSession};
use halbarad_telnet::{
    CharacterEncoding, MccpEncoder, ServerLine as BufferServerLine, ServerOutputBuffer,
};
use serde_json::json;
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
    sink: Option<Arc<dyn ProtocolSink>>,
    session_id: Option<String>,
    session_end_reason: SessionEndReason,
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
            sink: None,
            session_id: None,
            session_end_reason: SessionEndReason::Normal,
        }
    }

    fn record(&self, event: ProtocolEvent) {
        if let (Some(sink), Some(session_id)) = (&self.sink, &self.session_id) {
            sink.record(session_id, event);
        }
    }

    fn end_captured_session(&mut self, reason: SessionEndReason) {
        if let (Some(sink), Some(session_id)) = (&self.sink, self.session_id.take()) {
            sink.end_session(&session_id, reason);
        }
    }

    async fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Telnet connection is not open",
            ));
        };
        let result = stream.write_all(bytes).await;
        if result.is_err() {
            self.session_end_reason = SessionEndReason::Error;
            return result;
        }
        let result = stream.flush().await;
        if result.is_err() {
            self.session_end_reason = SessionEndReason::Error;
        }
        result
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
                TelnetEvent::Send { frames, bytes } => {
                    self.record(
                        ProtocolEvent::new(Origin::Client, ProtocolKind::TelnetSend)
                            .with_payload(bytes.clone())
                            .with_frames(frames),
                    );
                    self.write_outgoing(&bytes).await?;
                }
                TelnetEvent::Command(command) => {
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Command)
                            .with_detail(json!({ "command": command.name() })),
                    );
                    if command == TelnetCommand::GoAhead {
                        if let Some(prompt) = self.output.snapshot_prompt() {
                            self.events
                                .push_back(ConnectionEvent::ServerPrompt(ServerPrompt {
                                    text: prompt.text,
                                    generation: prompt.generation,
                                }));
                        }
                        self.events.push_back(ConnectionEvent::Ready);
                    }
                }
                TelnetEvent::Negotiation { command, option } => {
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Negotiation).with_detail(
                            json!({
                                "command": format!("{command:?}"),
                                "option": option.name(),
                                "option_byte": option.byte(),
                            }),
                        ),
                    );
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    let text = String::from_utf8_lossy(&payload).into_owned();
                    let package = text.split_whitespace().next().unwrap_or("").to_owned();
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Subnegotiation)
                            .with_payload(payload.clone())
                            .with_detail(json!({
                                "option": option.name(),
                                "option_byte": option.byte(),
                                "package": package,
                                "text": text,
                            })),
                    );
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
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Echo)
                            .with_detail(json!({ "enabled": enabled, "sga": sga })),
                    );
                    self.events
                        .push_back(ConnectionEvent::Echo { enabled, sga });
                }
                TelnetEvent::GmcpReady => {
                    self.record(ProtocolEvent::new(Origin::Server, ProtocolKind::GmcpReady));
                    self.events.push_back(ConnectionEvent::GmcpReady);
                }
                TelnetEvent::GmcpDisabled => {
                    self.record(ProtocolEvent::new(
                        Origin::Server,
                        ProtocolKind::GmcpDisabled,
                    ));
                    self.events.push_back(ConnectionEvent::GmcpDisabled);
                }
                TelnetEvent::Charset { encoding } => {
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Charset)
                            .with_detail(json!({ "encoding": encoding.as_str() })),
                    );
                    self.encoding = encoding;
                    self.events.push_back(ConnectionEvent::Charset(encoding));
                }
                TelnetEvent::Compression { enabled, option } => {
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Compression).with_detail(
                            json!({
                                "enabled": enabled,
                                "option": option.name(),
                                "option_byte": option.byte(),
                            }),
                        ),
                    );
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
                    self.record(
                        ProtocolEvent::new(Origin::Server, ProtocolKind::Error)
                            .with_detail(json!({ "message": error })),
                    );
                    self.events
                        .push_back(ConnectionEvent::Status(format!("telnet error: {error}")));
                }
            }
        }
        Ok(())
    }

    fn push_data(&mut self, bytes: &[u8]) {
        let mut lines = Vec::<BufferServerLine>::new();
        let decoded = self.encoding.decode(bytes);
        let (text, ansi) = strip_ansi(&String::from_utf8_lossy(&decoded));
        self.record(
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(bytes.to_vec())
                .with_detail(json!({
                    "text": text,
                    "ansi": ansi,
                    "encoding": self.encoding.as_str(),
                })),
        );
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

    async fn send_wire(&mut self, line: &str, secret: bool) -> io::Result<()> {
        let mut encoded = self.encoding.encode(line);
        if secret {
            self.record(
                ProtocolEvent::new(Origin::Client, ProtocolKind::Secret).with_detail(json!({
                    "redacted": true,
                    "bytes": encoded.len(),
                    "channel": "line",
                })),
            );
        } else {
            let (text, ansi) = strip_ansi(line);
            self.record(
                ProtocolEvent::new(Origin::Client, ProtocolKind::ApplicationData)
                    .with_payload(encoded.clone())
                    .with_detail(json!({
                        "text": text,
                        "ansi": ansi,
                        "encoding": self.encoding.as_str(),
                    })),
            );
        }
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
        self.session_end_reason = SessionEndReason::Normal;
        self.session_id = self.sink.as_ref().and_then(|sink| {
            sink.start_session(SessionStart {
                endpoint: endpoint.to_owned(),
                client_version: env!("CARGO_PKG_VERSION").to_owned(),
            })
        });

        let events = self.session.start();
        if let Err(error) = self.handle_events(events).await {
            self.session_end_reason = SessionEndReason::Error;
            self.end_captured_session(SessionEndReason::Error);
            return Err(error);
        }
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
        self.send_wire(line, false).await
    }

    async fn send_secret(&mut self, line: &str) -> Result<(), Self::Error> {
        self.output.clear();
        self.send_wire(line, true).await
    }

    async fn send_gmcp(&mut self, message: &str) -> Result<(), Self::Error> {
        let enabled = self.session.remote_enabled().contains(&TelnetOption::Gmcp);
        if !enabled {
            return Ok(());
        }
        tracing::trace!(direction = "out", payload = %message, "gmcp payload");
        let package = message.split_whitespace().next().unwrap_or("").to_owned();
        self.record(
            ProtocolEvent::new(Origin::Client, ProtocolKind::Subnegotiation)
                .with_payload(message.as_bytes().to_vec())
                .with_detail(json!({
                    "option": TelnetOption::Gmcp.name(),
                    "option_byte": TelnetOption::Gmcp.byte(),
                    "package": package,
                    "text": message,
                })),
        );
        let mut bytes = Vec::new();
        encode_subnegotiation(TelnetOption::Gmcp, message.as_bytes(), &mut bytes);
        let result = self.write_outgoing(&bytes).await;
        bytes.zeroize();
        result
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut input = self.encoding.encode_bytes(bytes);
        let (text, ansi) = strip_ansi(&String::from_utf8_lossy(&input));
        self.record(
            ProtocolEvent::new(Origin::Client, ProtocolKind::ApplicationData)
                .with_payload(input.clone())
                .with_detail(json!({
                    "text": text,
                    "ansi": ansi,
                    "encoding": self.encoding.as_str(),
                })),
        );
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
                Err(_) => {
                    self.session_end_reason = SessionEndReason::Error;
                    return None;
                }
            }
        }
    }

    async fn resize(&mut self, size: TerminalSize) -> Result<(), Self::Error> {
        let events = self.session.set_window_size(size.cols, size.rows);
        self.handle_events(events).await
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.end_captured_session(self.session_end_reason);
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.shutdown().await;
        }
        self.mccp3 = None;
        self.input.clear();
        self.output.clear();
        self.events.clear();
        Ok(())
    }

    fn set_protocol_sink(&mut self, sink: Option<Arc<dyn ProtocolSink>>) {
        self.sink = sink;
    }
}

fn strip_ansi(input: &str) -> (String, bool) {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut ansi = false;

    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            output.push(ch);
            continue;
        }
        ansi = true;
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            Some(_) | None => {}
        }
    }

    (output, ansi)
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

#[cfg(test)]
mod capture_tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::protocol::{ProtocolEvent, ProtocolSink, SessionEndReason, SessionStart};

    #[derive(Clone, Default)]
    struct CaptureSink {
        events: Arc<Mutex<Vec<(String, ProtocolEvent)>>>,
        ended: Arc<Mutex<Vec<(String, SessionEndReason)>>>,
    }

    impl ProtocolSink for CaptureSink {
        fn start_session(&self, _start: SessionStart) -> Option<String> {
            Some("session".to_owned())
        }

        fn record(&self, session_id: &str, event: ProtocolEvent) {
            self.events
                .lock()
                .unwrap()
                .push((session_id.to_owned(), event));
        }

        fn end_session(&self, session_id: &str, reason: SessionEndReason) {
            self.ended
                .lock()
                .unwrap()
                .push((session_id.to_owned(), reason));
        }
    }

    #[test]
    fn strips_ansi_and_reports_presence() {
        let (text, ansi) = strip_ansi("\x1b[31mred\x1b[0m\n");
        assert_eq!(text, "red\n");
        assert!(ansi);
    }

    #[test]
    fn records_inbound_application_data() {
        let sink = CaptureSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(sink.clone())));
        connection.session_id = Some("session".to_owned());

        connection.push_data(b"\x1b[31mred\x1b[0m\n");

        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.origin, Origin::Server);
        assert_eq!(events[0].1.kind, ProtocolKind::ApplicationData);
        assert_eq!(
            events[0].1.payload.as_deref(),
            Some(b"\x1b[31mred\x1b[0m\n".as_slice())
        );
        assert_eq!(events[0].1.detail.as_ref().unwrap()["text"], "red\n");
        assert_eq!(events[0].1.detail.as_ref().unwrap()["ansi"], true);
    }

    #[tokio::test]
    async fn records_outbound_telnet_frames_before_write() {
        let sink = CaptureSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(sink.clone())));
        connection.session_id = Some("session".to_owned());

        let _ = connection
            .handle_events(vec![TelnetEvent::Send {
                frames: vec![halbarad_telnet::OutboundFrame::Negotiation {
                    command: halbarad_telnet::Negotiation::Will,
                    option: TelnetOption::Gmcp,
                }],
                bytes: vec![255, 251, 201],
            }])
            .await;

        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.origin, Origin::Client);
        assert_eq!(events[0].1.kind, ProtocolKind::TelnetSend);
        assert_eq!(
            events[0].1.payload.as_deref(),
            Some([255, 251, 201].as_slice())
        );
    }

    #[tokio::test]
    async fn secret_send_records_redacted_marker() {
        let sink = CaptureSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(sink.clone())));
        connection.session_id = Some("session".to_owned());

        let _ = connection.send_wire("hunter2", true).await;

        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.kind, ProtocolKind::Secret);
        assert!(events[0].1.payload.is_none());
        assert_eq!(events[0].1.detail.as_ref().unwrap()["redacted"], true);
        assert_eq!(events[0].1.detail.as_ref().unwrap()["bytes"], 7);
    }

    #[tokio::test]
    async fn close_preserves_error_end_reason() {
        let sink = CaptureSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(sink.clone())));
        connection.session_id = Some("session".to_owned());
        connection.session_end_reason = SessionEndReason::Error;

        connection.close().await.unwrap();

        let ended = sink.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [("session".to_owned(), SessionEndReason::Error)]
        );
    }

    #[tokio::test]
    async fn close_ends_captured_session() {
        let sink = CaptureSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(sink.clone())));
        connection.session_id = Some("session".to_owned());

        connection.close().await.unwrap();

        let ended = sink.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [("session".to_owned(), SessionEndReason::Normal)]
        );
        assert!(connection.session_id.is_none());
    }
}
