use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use halbarad_protocol::{
    Origin, ProtocolEvent, ProtocolJournal, ProtocolObservation, ServerLine, ServerPrompt,
    SessionEndDetail, SessionStart, TerminalSize,
};
use halbarad_telnet::codec::{TelnetEvent, encode_subnegotiation};
use halbarad_telnet::protocol::{TelnetCommand, TelnetOption};
use halbarad_telnet::session::{TelnetSession, TelnetSessionOptions};
use halbarad_telnet::{
    MccpEncoder, OutboundFrame, ServerLine as BufferServerLine, ServerOutputBuffer,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout};
use zeroize::Zeroize;

/// Idle time after which an unterminated partial line is treated as a prompt
/// when the server does not send IAC GA as a prompt marker.
const PROMPT_IDLE_TIMEOUT: Duration = Duration::from_millis(300);

/// Telnet-aware TCP connection.
///
/// Option negotiation and session policy live in `halbarad-telnet::TelnetSession`;
/// this adapter owns the socket, line assembly, MCCP3 framing, journaling, and
/// the async transport API.
pub struct TelnetConnection {
    stream: Option<TcpStream>,
    session: TelnetSession,
    input: BytesMut,
    output: ServerOutputBuffer,
    events: VecDeque<ProtocolEvent>,
    mccp3: Option<MccpEncoder>,
    journal: Option<Arc<dyn ProtocolJournal>>,
    session_id: Option<String>,
    session_end_detail: Option<SessionEndDetail>,
    gmcp_modules: Option<Vec<String>>,
    prompt_marker_seen: bool,
    prompt_idle_deadline: Option<Instant>,
}

impl TelnetConnection {
    pub fn new() -> Self {
        Self {
            stream: None,
            session: TelnetSession::new(TelnetSessionOptions::default()),
            input: BytesMut::new(),
            output: ServerOutputBuffer::new(),
            events: VecDeque::new(),
            mccp3: None,
            journal: None,
            session_id: None,
            session_end_detail: None,
            gmcp_modules: None,
            prompt_marker_seen: false,
            prompt_idle_deadline: None,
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

    fn record(&self, build: impl FnOnce() -> ProtocolObservation) {
        if let (Some(journal), Some(session_id)) = (&self.journal, &self.session_id) {
            journal.record(session_id, build());
        }
    }

    fn end_journal_session(&mut self, detail: SessionEndDetail) {
        if let (Some(journal), Some(session_id)) = (&self.journal, self.session_id.take()) {
            journal.end_session(&session_id, detail);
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
            self.session_end_detail = Some(SessionEndDetail::WriteError);
            return result;
        }
        let result = stream.flush().await;
        if result.is_err() {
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

    async fn finish_outgoing_mccp3(&mut self) -> io::Result<()> {
        let Some(mut encoder) = self.mccp3.take() else {
            return Ok(());
        };
        let mut trailer = Vec::new();
        let result = match encoder.finish(&mut trailer) {
            Ok(()) if self.stream.is_some() => self.write_bytes(&trailer).await,
            Ok(()) => Ok(()),
            Err(error) => Err(io::Error::other(error.to_string())),
        };
        trailer.zeroize();
        result
    }

    async fn handle_events(&mut self, events: Vec<TelnetEvent>) -> io::Result<()> {
        for event in events {
            match event {
                TelnetEvent::Data(bytes) => self.push_data(bytes),
                TelnetEvent::Send { frames, bytes } => {
                    for frame in frames {
                        self.record(move || observation_from_frame(frame));
                    }
                    self.write_outgoing(&bytes).await?;
                }
                TelnetEvent::Command(command) => {
                    self.record(|| ProtocolObservation::Command {
                        origin: Origin::Server,
                        command,
                    });
                    if command == TelnetCommand::GoAhead {
                        self.prompt_marker_seen = true;
                        self.emit_prompt();
                    }
                }
                TelnetEvent::Negotiation { command, option } => {
                    self.record(|| ProtocolObservation::Negotiation {
                        origin: Origin::Server,
                        command,
                        option,
                    });
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    self.record(|| ProtocolObservation::Subnegotiation {
                        origin: Origin::Server,
                        option,
                        payload: Bytes::copy_from_slice(&payload),
                    });
                    if option == TelnetOption::Gmcp {
                        tracing::trace!(
                            direction = "in",
                            payload = %String::from_utf8_lossy(&payload),
                            "gmcp payload"
                        );
                        if let Some(event) = ProtocolEvent::gmcp(&payload) {
                            self.events.push_back(event);
                        } else {
                            tracing::warn!(bytes = payload.len(), "malformed gmcp subnegotiation");
                            self.events
                                .push_back(ProtocolEvent::Subnegotiation { option, payload });
                        }
                    } else {
                        self.events
                            .push_back(ProtocolEvent::Subnegotiation { option, payload });
                    }
                }
                TelnetEvent::EchoMode { enabled, sga } => {
                    self.record(|| ProtocolObservation::Echo {
                        origin: Origin::Server,
                        enabled,
                        sga,
                    });
                    self.events.push_back(ProtocolEvent::Echo { enabled, sga });
                }
                TelnetEvent::GmcpReady { advertised_specs } => {
                    self.record(|| ProtocolObservation::GmcpReady {
                        origin: Origin::Server,
                        advertised_specs: advertised_specs.clone(),
                    });
                    self.events
                        .push_back(ProtocolEvent::GmcpReady { advertised_specs });
                }
                TelnetEvent::GmcpDisabled => {
                    self.record(|| ProtocolObservation::GmcpDisabled {
                        origin: Origin::Server,
                    });
                    self.events.push_back(ProtocolEvent::GmcpDisabled);
                }
                TelnetEvent::Charset { encoding } => {
                    self.record(|| ProtocolObservation::Charset {
                        origin: Origin::Server,
                        encoding,
                    });
                    self.events.push_back(ProtocolEvent::Charset(encoding));
                }
                TelnetEvent::Compression { enabled, option } => {
                    self.record(|| ProtocolObservation::Compression {
                        origin: Origin::Server,
                        enabled,
                        option,
                    });
                    if option == halbarad_telnet::TelnetOption::Mccp3 {
                        if enabled {
                            self.mccp3 = Some(MccpEncoder::new());
                        } else {
                            self.finish_outgoing_mccp3().await?;
                        }
                    }
                    self.events
                        .push_back(ProtocolEvent::Compression { enabled, option });
                }
                TelnetEvent::Error(error) => {
                    self.record(|| ProtocolObservation::Error {
                        origin: Origin::Server,
                        message: error.clone(),
                    });
                    self.events.push_back(ProtocolEvent::ProtocolError(error));
                }
            }
        }
        Ok(())
    }

    fn push_data(&mut self, bytes: Vec<u8>) {
        let mut lines = Vec::<BufferServerLine>::new();
        let encoding = self.session.charset();
        let decoded = encoding.decode(&bytes);
        self.output.feed(&decoded, &mut lines);
        drop(decoded);
        self.record(move || ProtocolObservation::ApplicationData {
            origin: Origin::Server,
            encoding,
            payload: bytes.into(),
        });
        for line in lines {
            self.events.push_back(ProtocolEvent::ServerLine(ServerLine {
                text: line.text,
                generation: line.generation,
            }));
        }
    }

    fn flush_pending_prompt(&mut self) {
        if let Some(prompt) = self.output.take_prompt() {
            self.events.push_back(ProtocolEvent::ServerLine(ServerLine {
                text: prompt.text,
                generation: prompt.generation,
            }));
        }
    }

    async fn send_wire(&mut self, line: &str, secret: bool) -> io::Result<()> {
        let encoding = self.session.charset();
        let mut encoded = encoding.encode(line);
        let mut bytes = self.session.encode_client_data(&encoded);
        bytes.extend_from_slice(b"\r\n");
        if secret {
            self.record(|| ProtocolObservation::Secret {
                origin: Origin::Client,
                bytes: encoded.len(),
                channel: "line",
            });
            encoded.zeroize();
        } else {
            self.record(move || ProtocolObservation::ApplicationData {
                origin: Origin::Client,
                encoding,
                payload: encoded.into(),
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
        self.session = TelnetSession::new(TelnetSessionOptions::default());
        self.apply_gmcp_modules();
        self.mccp3 = None;
        self.input.clear();
        self.output.clear();
        self.events.clear();
        self.session_end_detail = None;
        self.prompt_marker_seen = false;
        self.prompt_idle_deadline = None;
        self.session_id = self.journal.as_ref().and_then(|journal| {
            journal.start_session(SessionStart {
                endpoint: endpoint.to_owned(),
                client_version: env!("CARGO_PKG_VERSION").to_owned(),
            })
        });

        let events = self.session.start();
        if let Err(error) = self.handle_events(events).await {
            self.session_end_detail = Some(SessionEndDetail::HandshakeError);
            self.end_journal_session(SessionEndDetail::HandshakeError);
            return Err(error);
        }
        Ok(())
    }

    /// Send one logical input line; the connection owns line endings.
    pub async fn send_line(&mut self, line: &str) -> io::Result<()> {
        if line.is_empty() {
            self.flush_pending_prompt();
        }
        // The client has moved past the displayed prompt. Clear only that
        // prompt so in-progress streaming output is not discarded.
        self.output.clear_visible_prompt();
        self.send_wire(line, false).await
    }

    /// Send a line that must not be echoed back by the adapter.
    pub async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        self.output.clear_visible_prompt();
        self.send_wire(line, true).await
    }

    /// Send a GMCP module message with Telnet framing and compression.
    pub async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        let enabled = self.session.remote_enabled().contains(&TelnetOption::Gmcp);
        if !enabled {
            return Ok(());
        }
        tracing::trace!(direction = "out", payload = %message, "gmcp payload");
        self.record(|| ProtocolObservation::Subnegotiation {
            origin: Origin::Client,
            option: TelnetOption::Gmcp,
            payload: Bytes::copy_from_slice(message.as_bytes()),
        });
        let mut bytes = Vec::new();
        encode_subnegotiation(TelnetOption::Gmcp, message.as_bytes(), &mut bytes);
        let result = self.write_outgoing(&bytes).await;
        bytes.zeroize();
        result
    }

    /// Send raw terminal input bytes without adding line endings.
    pub async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let encoding = self.session.charset();
        let input = encoding.encode_bytes(bytes);
        let mut encoded = self.session.encode_client_data(&input);
        self.record(move || ProtocolObservation::ApplicationData {
            origin: Origin::Client,
            encoding,
            payload: input.into(),
        });
        let result = self.write_outgoing(&encoded).await;
        encoded.zeroize();
        result
    }

    /// Yield the next decoded event. `None` means the connection ended.
    pub async fn next_event(&mut self) -> Option<ProtocolEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            if !self.input.is_empty() {
                let bytes = std::mem::take(&mut self.input);
                let events = self.session.feed(&bytes);
                self.prompt_idle_deadline = None;
                if let Err(error) = self.handle_events(events).await {
                    tracing::warn!(%error, "connection event handling failed");
                    self.session_end_detail
                        .get_or_insert(SessionEndDetail::WriteError);
                    return None;
                }
                if let Some(event) = self.events.pop_front() {
                    return Some(event);
                }
                continue;
            }

            let read = if self.prompt_marker_seen || !self.output.has_unsettled_partial() {
                self.prompt_idle_deadline = None;
                let Self { stream, input, .. } = self;
                let stream = stream.as_mut()?;
                stream.read_buf(input).await
            } else {
                let deadline = *self
                    .prompt_idle_deadline
                    .get_or_insert_with(|| Instant::now() + PROMPT_IDLE_TIMEOUT);
                if Instant::now() >= deadline {
                    self.prompt_idle_deadline = None;
                    self.emit_prompt();
                    continue;
                }
                let Self { stream, input, .. } = self;
                let stream = stream.as_mut()?;
                match timeout(deadline - Instant::now(), stream.read_buf(input)).await {
                    Ok(result) => result,
                    Err(_) => continue,
                }
            };
            match read {
                Ok(0) => {
                    self.session_end_detail = Some(SessionEndDetail::ServerEof);
                    return self.output.take_prompt().map(|prompt| {
                        ProtocolEvent::ServerLine(ServerLine {
                            text: prompt.text,
                            generation: prompt.generation,
                        })
                    });
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "connection read failed");
                    self.session_end_detail = Some(SessionEndDetail::ReadError);
                    return None;
                }
            }
        }
    }

    fn emit_prompt(&mut self) {
        self.prompt_idle_deadline = None;
        if let Some(prompt) = self.output.snapshot_prompt() {
            self.events
                .push_back(ProtocolEvent::ServerPrompt(ServerPrompt {
                    text: prompt.text,
                    generation: prompt.generation,
                }));
        }
        self.events.push_back(ProtocolEvent::Ready);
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
        if let Err(error) = self.finish_outgoing_mccp3().await {
            tracing::warn!(%error, "failed to finish MCCP3 stream");
            self.session_end_detail
                .get_or_insert(SessionEndDetail::WriteError);
        }
        let detail = self.session_end_detail.unwrap_or(detail);
        self.end_journal_session(detail);
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.shutdown().await;
        }
        self.input.clear();
        self.output.clear();
        self.events.clear();
        Ok(())
    }

    /// Attach a logical protocol journal.
    pub fn set_protocol_journal(&mut self, journal: Option<Arc<dyn ProtocolJournal>>) {
        self.journal = journal;
    }
}

fn observation_from_frame(frame: OutboundFrame) -> ProtocolObservation {
    match frame {
        OutboundFrame::Negotiation { command, option } => ProtocolObservation::Negotiation {
            origin: Origin::Client,
            command,
            option,
        },
        OutboundFrame::Subnegotiation { option, payload } => ProtocolObservation::Subnegotiation {
            origin: Origin::Client,
            option,
            payload: payload.into(),
        },
        OutboundFrame::Command(command) => ProtocolObservation::Command {
            origin: Origin::Client,
            command,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_telnet::CharacterEncoding;

    #[tokio::test]
    async fn forwards_gmcp_disabled() {
        let mut connection = TelnetConnection::new();
        connection
            .handle_events(vec![TelnetEvent::GmcpDisabled])
            .await
            .unwrap();

        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::GmcpDisabled)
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
            Some(ProtocolEvent::Gmcp {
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
            Some(ProtocolEvent::Subnegotiation {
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
            Some(ProtocolEvent::ServerPrompt(ServerPrompt {
                text: "prompt> ".to_owned(),
                generation: 1,
            }))
        );
        assert_eq!(connection.events.pop_front(), Some(ProtocolEvent::Ready));
    }

    #[test]
    fn assembles_lines_from_fragmented_data() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"hel".to_vec());
        connection.push_data(b"lo\r".to_vec());
        connection.push_data(b"\nworld".to_vec());
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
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
            Some(ProtocolEvent::ServerLine(ServerLine {
                text: "trailing text".to_owned(),
                generation: 1,
            }))
        );
        assert!(connection.output.snapshot_prompt().is_none());
    }

    #[tokio::test]
    async fn decodes_latin1_prompt_lines() {
        let mut connection = TelnetConnection::new();
        let events = connection.session.feed(&[
            255, 250, 42, 2, b'L', b'a', b't', b'i', b'n', b'-', b'1', 255, 240,
        ]);
        connection.handle_events(events).await.unwrap();
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::Charset(CharacterEncoding::Latin1))
        );
        connection.push_data(b"Caf\xe9\r\n".to_vec());
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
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
    async fn send_line_preserves_in_progress_output() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"      Ettemo (Idle)\r\n   ".to_vec());
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
                text: "      Ettemo (Idle)".to_owned(),
                generation: 1,
            }))
        );
        let _ = connection.send_line("e").await;
        connection.push_data(b"   Epona\r\n".to_vec());
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
                text: "      Epona".to_owned(),
                generation: 2,
            }))
        );
    }

    #[tokio::test]
    async fn typeahead_output_after_prompt_starts_a_new_line() {
        let mut connection = TelnetConnection::new();
        connection.push_data(b"*#- cRsW>".to_vec());
        connection
            .handle_events(vec![TelnetEvent::Command(TelnetCommand::GoAhead)])
            .await
            .unwrap();
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerPrompt(ServerPrompt {
                text: "*#- cRsW>".to_owned(),
                generation: 1,
            }))
        );
        assert_eq!(connection.events.pop_front(), Some(ProtocolEvent::Ready));

        connection.push_data(b"\x1b[32mMaster Road\x1b[0m\r\n".to_vec());

        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
                text: "*#- cRsW>".to_owned(),
                generation: 1,
            }))
        );
        assert_eq!(
            connection.events.pop_front(),
            Some(ProtocolEvent::ServerLine(ServerLine {
                text: "\x1b[32mMaster Road\x1b[0m".to_owned(),
                generation: 2,
            }))
        );
    }

    #[tokio::test]
    async fn idle_partial_output_emits_prompt_and_ready_without_ga() {
        use tokio::net::TcpListener;
        use tokio::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket
                .write_all(b"By what name do you wish to be known? ")
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
        });

        let mut connection = TelnetConnection::new();
        connection.connect(&address).await.unwrap();
        let prompt = timeout(Duration::from_secs(1), connection.next_event())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            prompt,
            ProtocolEvent::ServerPrompt(ServerPrompt { text, .. })
                if text == "By what name do you wish to be known? "
        ));
        let ready = timeout(Duration::from_secs(1), connection.next_event())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ready, ProtocolEvent::Ready);
        server.abort();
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

            socket.write_all(&[255, 252, 87]).await.unwrap(); // IAC WONT MCCP3
            loop {
                if !raw.is_empty() {
                    decoder.feed(&raw, &mut decoded).unwrap();
                    raw.clear();
                }
                if decoder.is_finished() {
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
                Some(ProtocolEvent::Compression {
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

        let mut disabled = false;
        for _ in 0..10 {
            match connection.next_event().await {
                Some(ProtocolEvent::Compression {
                    enabled: false,
                    option: TelnetOption::Mccp3,
                }) => {
                    disabled = true;
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        assert!(disabled);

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
mod journal_tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use halbarad_protocol::{ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart};
    use halbarad_telnet::CharacterEncoding;

    type EndedSession = (String, SessionEndDetail);

    #[derive(Clone, Default)]
    struct JournalSink {
        events: Arc<Mutex<Vec<(String, ProtocolObservation)>>>,
        ended: Arc<Mutex<Vec<EndedSession>>>,
    }

    impl ProtocolJournal for JournalSink {
        fn start_session(&self, _start: SessionStart) -> Option<String> {
            Some("session".to_owned())
        }

        fn record(&self, session_id: &str, event: ProtocolObservation) {
            self.events
                .lock()
                .unwrap()
                .push((session_id.to_owned(), event));
        }

        fn end_session(&self, session_id: &str, detail: SessionEndDetail) {
            self.ended
                .lock()
                .unwrap()
                .push((session_id.to_owned(), detail));
        }
    }

    #[test]
    fn disabled_journal_does_not_build_observations() {
        let connection = TelnetConnection::new();
        connection.record(|| panic!("observation built without a journal"));
    }

    #[test]
    fn emits_inbound_application_data() {
        let journal = JournalSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(journal.clone())));
        connection.session_id = Some("session".to_owned());

        connection.push_data(b"\x1b[31mred\x1b[0m\n".to_vec());

        let events = journal.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].1,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: Bytes::from_static(b"\x1b[31mred\x1b[0m\n"),
            }
        );
    }

    #[tokio::test]
    async fn emits_outbound_frames_as_logical_observations_before_write() {
        let journal = JournalSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(journal.clone())));
        connection.session_id = Some("session".to_owned());

        let _ = connection
            .handle_events(vec![TelnetEvent::Send {
                frames: vec![
                    OutboundFrame::Negotiation {
                        command: halbarad_telnet::Negotiation::Will,
                        option: TelnetOption::Gmcp,
                    },
                    OutboundFrame::Subnegotiation {
                        option: TelnetOption::Gmcp,
                        payload: b"Core.Hello".to_vec(),
                    },
                    OutboundFrame::Command(TelnetCommand::NoOperation),
                ],
                bytes: vec![255, 251, 201],
            }])
            .await;

        let events = journal.events.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[0].1,
            ProtocolObservation::Negotiation {
                origin: Origin::Client,
                command: halbarad_telnet::Negotiation::Will,
                option: TelnetOption::Gmcp,
            }
        );
        assert_eq!(
            events[1].1,
            ProtocolObservation::Subnegotiation {
                origin: Origin::Client,
                option: TelnetOption::Gmcp,
                payload: Bytes::from_static(b"Core.Hello"),
            }
        );
        assert_eq!(
            events[2].1,
            ProtocolObservation::Command {
                origin: Origin::Client,
                command: TelnetCommand::NoOperation,
            }
        );
    }

    #[tokio::test]
    async fn secret_send_emits_redacted_marker() {
        let journal = JournalSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(journal.clone())));
        connection.session_id = Some("session".to_owned());

        let _ = connection.send_wire("hunter2", true).await;

        let events = journal.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].1,
            ProtocolObservation::Secret {
                origin: Origin::Client,
                bytes: 7,
                channel: "line",
            }
        );
    }

    #[tokio::test]
    async fn close_preserves_error_end_detail() {
        let journal = JournalSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(journal.clone())));
        connection.session_id = Some("session".to_owned());
        connection.session_end_detail = Some(SessionEndDetail::WriteError);

        connection.close().await.unwrap();

        let ended = journal.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [("session".to_owned(), SessionEndDetail::WriteError)]
        );
    }

    #[tokio::test]
    async fn close_ends_journal_session() {
        let journal = JournalSink::default();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(journal.clone())));
        connection.session_id = Some("session".to_owned());

        connection.close().await.unwrap();

        let ended = journal.ended.lock().unwrap();
        assert_eq!(
            ended.as_slice(),
            [("session".to_owned(), SessionEndDetail::Closed)]
        );
        assert!(connection.session_id.is_none());
    }
}
