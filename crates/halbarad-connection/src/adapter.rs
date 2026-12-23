use std::collections::VecDeque;
use std::io;
use std::sync::Arc;

use bytes::{Bytes, BytesMut};
use halbarad_protocol::{
    ConnectionEvent, Origin, ProtocolEmitter, ProtocolKind, ProtocolMeta, ProtocolObservation,
    ServerLine, ServerPrompt, SessionEndDetail, SessionEndReason, SessionStart, TerminalSize,
};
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
/// adapter owns the socket, line assembly, and the async transport API.
pub struct TelnetConnection {
    stream: Option<TcpStream>,
    session: TelnetSession,
    input: BytesMut,
    output: ServerOutputBuffer,
    events: VecDeque<ConnectionEvent>,
    mccp3: Option<MccpEncoder>,
    encoding: CharacterEncoding,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
    session_id: Option<String>,
    session_end_reason: SessionEndReason,
    session_end_detail: Option<SessionEndDetail>,
    gmcp_modules: Option<Vec<String>>,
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
            emitter: None,
            session_id: None,
            session_end_reason: SessionEndReason::Normal,
            session_end_detail: None,
            gmcp_modules: None,
        }
    }

    /// Advertise a profile-provided GMCP module list on the next handshake.
    pub fn with_gmcp_modules(mut self, modules: Vec<String>) -> Self {
        self.gmcp_modules = Some(modules);
        self.apply_gmcp_modules();
        self
    }

    /// Update the modules used by future GMCP handshakes.
    pub fn set_gmcp_modules(&mut self, modules: Vec<String>) {
        if self.gmcp_modules.as_deref() == Some(modules.as_slice()) {
            return;
        }
        self.gmcp_modules = Some(modules);
        self.apply_gmcp_modules();
    }

    fn apply_gmcp_modules(&mut self) {
        if let Some(modules) = &self.gmcp_modules {
            self.session.set_gmcp_modules(modules);
        }
    }

    fn emit(&self, build: impl FnOnce() -> ProtocolObservation) {
        if let (Some(emitter), Some(session_id)) = (&self.emitter, &self.session_id) {
            emitter.emit(session_id, build());
        }
    }

    fn end_journal_session(&mut self, reason: SessionEndReason, detail: Option<SessionEndDetail>) {
        if let (Some(emitter), Some(session_id)) = (&self.emitter, self.session_id.take()) {
            emitter.end_session(&session_id, reason, detail);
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
            self.session_end_detail = Some(SessionEndDetail::WriteError);
            return result;
        }
        let result = stream.flush().await;
        if result.is_err() {
            self.session_end_reason = SessionEndReason::Error;
            self.session_end_detail = Some(SessionEndDetail::WriteError);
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
                TelnetEvent::Data(bytes) => self.push_data(bytes),
                TelnetEvent::Send { frames, bytes } => {
                    let bytes = Bytes::from(bytes);
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Client, ProtocolKind::TelnetSend)
                            .with_payload(bytes.clone())
                            .with_frames(frames)
                    });
                    self.write_outgoing(&bytes).await?;
                }
                TelnetEvent::Command(command) => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Command)
                            .with_meta(ProtocolMeta::Command { command })
                    });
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
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Negotiation)
                            .with_meta(ProtocolMeta::Negotiation { command, option })
                    });
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Subnegotiation)
                            .with_payload(Bytes::copy_from_slice(&payload))
                            .with_meta(ProtocolMeta::Subnegotiation { option })
                    });
                    if option == TelnetOption::Gmcp {
                        tracing::trace!(
                            direction = "in",
                            payload = %String::from_utf8_lossy(&payload),
                            "gmcp payload"
                        );
                        if let Some(event) = ConnectionEvent::gmcp(&payload) {
                            self.events.push_back(event);
                        } else {
                            tracing::warn!(bytes = payload.len(), "malformed gmcp subnegotiation");
                            self.events
                                .push_back(ConnectionEvent::Subnegotiation { option, payload });
                        }
                    } else {
                        self.events
                            .push_back(ConnectionEvent::Subnegotiation { option, payload });
                    }
                }
                TelnetEvent::EchoMode { enabled, sga } => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Echo)
                            .with_meta(ProtocolMeta::Echo { enabled, sga })
                    });
                    self.events
                        .push_back(ConnectionEvent::Echo { enabled, sga });
                }
                TelnetEvent::GmcpReady { advertised_specs } => {
                    self.emit(|| ProtocolObservation::new(Origin::Server, ProtocolKind::GmcpReady));
                    self.events
                        .push_back(ConnectionEvent::GmcpReady { advertised_specs });
                }
                TelnetEvent::GmcpDisabled => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::GmcpDisabled)
                    });
                    self.events.push_back(ConnectionEvent::GmcpDisabled);
                }
                TelnetEvent::Charset { encoding } => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Charset)
                            .with_meta(ProtocolMeta::Charset { encoding })
                    });
                    self.encoding = encoding;
                    self.events.push_back(ConnectionEvent::Charset(encoding));
                }
                TelnetEvent::Compression { enabled, option } => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Compression)
                            .with_meta(ProtocolMeta::Compression { enabled, option })
                    });
                    if option == halbarad_telnet::TelnetOption::Mccp3 {
                        self.mccp3 = enabled.then(MccpEncoder::new);
                    }
                    self.events
                        .push_back(ConnectionEvent::Compression { enabled, option });
                }
                TelnetEvent::Error(error) => {
                    self.emit(|| {
                        ProtocolObservation::new(Origin::Server, ProtocolKind::Error).with_meta(
                            ProtocolMeta::Error {
                                message: error.clone(),
                            },
                        )
                    });
                    self.events.push_back(ConnectionEvent::ProtocolError(error));
                }
            }
        }
        Ok(())
    }

    fn push_data(&mut self, bytes: Vec<u8>) {
        let mut lines = Vec::<BufferServerLine>::new();
        let decoded = self.encoding.decode(&bytes);
        self.output.feed(&decoded, &mut lines);
        drop(decoded);
        let encoding = self.encoding;
        self.emit(move || {
            ProtocolObservation::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(bytes)
                .with_meta(ProtocolMeta::ApplicationData { encoding })
        });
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
        let encoding = self.encoding;
        let mut bytes = self.session.encode_client_data(&encoded);
        bytes.extend_from_slice(b"\r\n");
        if secret {
            self.emit(|| {
                ProtocolObservation::new(Origin::Client, ProtocolKind::Secret).with_meta(
                    ProtocolMeta::Secret {
                        bytes: encoded.len(),
                        channel: "line",
                    },
                )
            });
            encoded.zeroize();
        } else {
            self.emit(move || {
                ProtocolObservation::new(Origin::Client, ProtocolKind::ApplicationData)
                    .with_payload(encoded)
                    .with_meta(ProtocolMeta::ApplicationData { encoding })
            });
        }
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

impl TelnetConnection {
    /// Establish and negotiate the connection.
    pub async fn connect(&mut self, endpoint: &str) -> io::Result<()> {
        let stream = TcpStream::connect(endpoint)
            .await
            .map_err(|error| io::Error::new(error.kind(), format!("{endpoint}: {error}")))?;
        stream.set_nodelay(true)?;
        self.stream = Some(stream);
        self.session = TelnetSession::new(SessionConfig::default());
        self.apply_gmcp_modules();
        self.mccp3 = None;
        self.encoding = CharacterEncoding::Utf8;
        self.input.clear();
        self.output.clear();
        self.events.clear();
        self.session_end_reason = SessionEndReason::Normal;
        self.session_end_detail = None;
        self.session_id = self.emitter.as_ref().and_then(|emitter| {
            emitter.start_session(SessionStart {
                endpoint: endpoint.to_owned(),
                client_version: env!("CARGO_PKG_VERSION").to_owned(),
            })
        });

        let events = self.session.start();
        if let Err(error) = self.handle_events(events).await {
            self.session_end_reason = SessionEndReason::Error;
            self.session_end_detail = Some(SessionEndDetail::HandshakeError);
            self.end_journal_session(
                SessionEndReason::Error,
                Some(SessionEndDetail::HandshakeError),
            );
            return Err(error);
        }
        Ok(())
    }

    /// Send one logical input line; the connection owns line endings.
    pub async fn send_line(&mut self, line: &str) -> io::Result<()> {
        if line.is_empty() {
            self.flush_pending_prompt();
        }
        // The client has moved past the displayed prompt. Clearing it here
        // makes any server text appended to the old prompt a fresh generation
        // instead of a same-generation prompt update.
        self.output.clear();
        self.send_wire(line, false).await
    }

    /// Send a line that must not be echoed back by the adapter.
    pub async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        self.output.clear();
        self.send_wire(line, true).await
    }

    /// Send a GMCP module message with Telnet framing and compression.
    pub async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        let enabled = self.session.remote_enabled().contains(&TelnetOption::Gmcp);
        if !enabled {
            return Ok(());
        }
        tracing::trace!(direction = "out", payload = %message, "gmcp payload");
        self.emit(|| {
            ProtocolObservation::new(Origin::Client, ProtocolKind::Subnegotiation)
                .with_payload(Bytes::copy_from_slice(message.as_bytes()))
                .with_meta(ProtocolMeta::Subnegotiation {
                    option: TelnetOption::Gmcp,
                })
        });
        let mut bytes = Vec::new();
        encode_subnegotiation(TelnetOption::Gmcp, message.as_bytes(), &mut bytes);
        let result = self.write_outgoing(&bytes).await;
        bytes.zeroize();
        result
    }

    /// Send raw terminal input bytes without adding line endings.
    pub async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let input = self.encoding.encode_bytes(bytes);
        let encoding = self.encoding;
        let mut encoded = self.session.encode_client_data(&input);
        self.emit(move || {
            ProtocolObservation::new(Origin::Client, ProtocolKind::ApplicationData)
                .with_payload(input)
                .with_meta(ProtocolMeta::ApplicationData { encoding })
        });
        let result = self.write_outgoing(&encoded).await;
        encoded.zeroize();
        result
    }

    /// Yield the next decoded event. `None` means the connection ended.
    pub async fn next_event(&mut self) -> Option<ConnectionEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            if !self.input.is_empty() {
                let bytes = std::mem::take(&mut self.input);
                let events = self.session.feed(&bytes);
                if let Err(error) = self.handle_events(events).await {
                    tracing::warn!(%error, "connection event handling failed");
                    self.session_end_reason = SessionEndReason::Error;
                    self.session_end_detail
                        .get_or_insert(SessionEndDetail::WriteError);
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
                    self.session_end_detail = Some(SessionEndDetail::ServerEof);
                    return self.output.take_prompt().map(|prompt| {
                        ConnectionEvent::ServerLine(ServerLine {
                            text: prompt.text,
                            generation: prompt.generation,
                        })
                    });
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "connection read failed");
                    self.session_end_reason = SessionEndReason::Error;
                    self.session_end_detail = Some(SessionEndDetail::ReadError);
                    return None;
                }
            }
        }
    }

    /// Update the peer-visible content dimensions.
    pub async fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        let events = self.session.set_window_size(size.cols, size.rows);
        self.handle_events(events).await
    }

    /// Close and release the connection.
    pub async fn close(&mut self) -> io::Result<()> {
        self.close_inner(SessionEndDetail::Closed).await
    }

    /// Close with a caller-supplied detail when no transport detail was recorded.
    pub async fn close_with_detail(&mut self, detail: SessionEndDetail) -> io::Result<()> {
        self.close_inner(detail).await
    }

    async fn close_inner(&mut self, detail: SessionEndDetail) -> io::Result<()> {
        let detail = self.session_end_detail.or(Some(detail));
        self.end_journal_session(self.session_end_reason, detail);
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.shutdown().await;
        }
        self.mccp3 = None;
        self.input.clear();
        self.output.clear();
        self.events.clear();
        Ok(())
    }

    /// Attach a logical protocol emitter.
    pub fn set_protocol_emitter(&mut self, emitter: Option<Arc<dyn ProtocolEmitter>>) {
        self.emitter = emitter;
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
    async fn decodes_gmcp_subnegotiation_into_module_event() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Char.Vitals {\"hp\":10}".to_vec(),
            }])
            .await
            .unwrap();

        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::Gmcp {
                module: "Char.Vitals".to_owned(),
                raw: "{\"hp\":10}".to_owned(),
                json: Some(serde_json::json!({ "hp": 10 })),
            })
        );
    }

    #[tokio::test]
    async fn keeps_malformed_gmcp_payload_as_raw_subnegotiation() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: vec![0xff, 0xfe],
            }])
            .await
            .unwrap();

        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: vec![0xff, 0xfe],
            })
        );
    }

    #[tokio::test]
    async fn ga_flushes_partial_line_and_emits_ready() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"prompt> ".to_vec());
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
        connection.push_data(b"hel".to_vec());
        connection.push_data(b"lo\r".to_vec());
        connection.push_data(b"\nworld".to_vec());
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::ServerLine(ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            }))
        );
        assert_eq!(
            connection
                .output
                .snapshot_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("world")
        );
        assert_eq!(
            connection
                .output
                .take_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("world")
        );
    }

    #[test]
    fn replaces_prompt_on_carriage_return() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"HP: 100> \rHP: 90> ".to_vec());
        assert!(connection.events.is_empty());
        assert_eq!(
            connection
                .output
                .snapshot_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("HP: 90> ")
        );
    }

    #[test]
    fn blank_submit_flushes_pending_prompt() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"trailing text".to_vec());
        connection.flush_pending_prompt();
        assert_eq!(
            connection.events.pop_front(),
            Some(ConnectionEvent::ServerLine(ServerLine {
                text: "trailing text".to_owned(),
                generation: 1,
            }))
        );
        assert!(connection.output.snapshot_prompt().is_none());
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
        connection.push_data(b"Caf\xe9\r\n".to_vec());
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
        connection.push_data(b"Password: ".to_vec());
        assert!(connection.output.snapshot_prompt().is_some());
        let _ = connection.send_secret("hunter2").await;
        assert!(connection.output.snapshot_prompt().is_none());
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
                Some(ConnectionEvent::Compression {
                    enabled: true,
                    option: TelnetOption::Mccp3,
                }) => {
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

    #[tokio::test]
    async fn connect_error_includes_endpoint() {
        let mut connection = TelnetConnection::new();
        let error = connection.connect("not-an-endpoint").await.unwrap_err();
        assert!(error.to_string().contains("not-an-endpoint"));
    }
}

#[cfg(test)]
mod emitter_tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use halbarad_protocol::{
        ProtocolEmitter, ProtocolMeta, ProtocolObservation, SessionEndDetail, SessionEndReason,
        SessionStart,
    };

    type EndedSession = (String, SessionEndReason, Option<SessionEndDetail>);

    #[derive(Clone, Default)]
    struct EmitterSink {
        events: Arc<Mutex<Vec<(String, ProtocolObservation)>>>,
        ended: Arc<Mutex<Vec<EndedSession>>>,
    }

    impl ProtocolEmitter for EmitterSink {
        fn start_session(&self, _start: SessionStart) -> Option<String> {
            Some("session".to_owned())
        }

        fn emit(&self, session_id: &str, event: ProtocolObservation) {
            self.events
                .lock()
                .unwrap()
                .push((session_id.to_owned(), event));
        }

        fn end_session(
            &self,
            session_id: &str,
            reason: SessionEndReason,
            detail: Option<SessionEndDetail>,
        ) {
            self.ended
                .lock()
                .unwrap()
                .push((session_id.to_owned(), reason, detail));
        }
    }

    #[test]
    fn disabled_emitter_does_not_build_events() {
        let connection = TelnetConnection::new();
        connection.emit(|| panic!("event built without an emitter"));
    }

    #[test]
    fn emits_inbound_application_data() {
        let emitter = EmitterSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_emitter(Some(Arc::new(emitter.clone())));
        connection.session_id = Some("session".to_owned());

        connection.push_data(b"\x1b[31mred\x1b[0m\n".to_vec());

        let events = emitter.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.origin, Origin::Server);
        assert_eq!(events[0].1.kind, ProtocolKind::ApplicationData);
        assert_eq!(
            events[0].1.payload.as_deref(),
            Some(b"\x1b[31mred\x1b[0m\n".as_slice())
        );
        assert_eq!(
            events[0].1.meta.as_ref().unwrap(),
            &ProtocolMeta::ApplicationData {
                encoding: CharacterEncoding::Utf8
            }
        );
    }

    #[tokio::test]
    async fn emits_outbound_telnet_frames_before_write() {
        let emitter = EmitterSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_emitter(Some(Arc::new(emitter.clone())));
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

        let events = emitter.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.origin, Origin::Client);
        assert_eq!(events[0].1.kind, ProtocolKind::TelnetSend);
        assert_eq!(
            events[0].1.payload.as_deref(),
            Some([255, 251, 201].as_slice())
        );
    }

    #[tokio::test]
    async fn secret_send_emits_redacted_marker() {
        let emitter = EmitterSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_emitter(Some(Arc::new(emitter.clone())));
        connection.session_id = Some("session".to_owned());

        let _ = connection.send_wire("hunter2", true).await;

        let events = emitter.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.kind, ProtocolKind::Secret);
        assert!(events[0].1.payload.is_none());
        assert_eq!(
            events[0].1.meta.as_ref().unwrap(),
            &ProtocolMeta::Secret {
                bytes: 7,
                channel: "line"
            }
        );
    }

    #[tokio::test]
    async fn close_preserves_error_end_reason() {
        let emitter = EmitterSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_emitter(Some(Arc::new(emitter.clone())));
        connection.session_id = Some("session".to_owned());
        connection.session_end_reason = SessionEndReason::Error;

        connection.close().await.unwrap();

        let ended = emitter.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [(
                "session".to_owned(),
                SessionEndReason::Error,
                Some(SessionEndDetail::Closed)
            )]
        );
    }

    #[tokio::test]
    async fn close_ends_journal_session() {
        let emitter = EmitterSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_emitter(Some(Arc::new(emitter.clone())));
        connection.session_id = Some("session".to_owned());

        connection.close().await.unwrap();

        let ended = emitter.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [(
                "session".to_owned(),
                SessionEndReason::Normal,
                Some(SessionEndDetail::Closed)
            )]
        );
        assert!(connection.session_id.is_none());
    }
}
