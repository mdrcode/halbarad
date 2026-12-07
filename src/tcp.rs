use std::io;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::component_traits::{MudConnection, TerminalSize};
use halbarad_engine::ConnectionEvent;

/// Plain-text TCP line connection.
///
/// Sends CRLF-terminated input lines and emits CRLF/LF-terminated output lines.
/// Telnet negotiation is intentionally not handled here yet.
#[derive(Debug, Default)]
pub struct TcpConnection {
    stream: Option<BufReader<TcpStream>>,
    pending: Vec<u8>,
}

impl TcpConnection {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MudConnection for TcpConnection {
    type Event = ConnectionEvent;
    type Error = io::Error;

    async fn connect(&mut self, endpoint: &str) -> Result<(), Self::Error> {
        let stream = TcpStream::connect(endpoint).await?;
        self.stream = Some(BufReader::new(stream));
        self.pending.clear();
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        let Some(reader) = self.stream.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "TCP connection is not open",
            ));
        };

        let stream = reader.get_mut();
        stream.write_all(line.as_bytes()).await?;
        stream.write_all(b"\r\n").await?;
        stream.flush().await?;
        Ok(())
    }

    async fn send_secret(&mut self, line: &str) -> Result<(), Self::Error> {
        self.send_line(line).await
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let Some(reader) = self.stream.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "TCP connection is not open",
            ));
        };
        let stream = reader.get_mut();
        stream.write_all(bytes).await?;
        stream.flush().await?;
        Ok(())
    }

    async fn next_event(&mut self) -> Option<Self::Event> {
        if let Some(line) = take_line(&mut self.pending) {
            return Some(ConnectionEvent::Line(line));
        }

        let Self { stream, pending } = self;
        let reader = stream.as_mut()?;

        match reader.read_until(b'\n', pending).await {
            Ok(0) => None,
            Ok(_) => take_line(pending).map(ConnectionEvent::Line),
            Err(_) => None,
        }
    }

    async fn resize(&mut self, _size: TerminalSize) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        if let Some(mut reader) = self.stream.take() {
            let _ = reader.get_mut().shutdown().await;
        }
        self.pending.clear();
        Ok(())
    }
}

fn take_line(pending: &mut Vec<u8>) -> Option<String> {
    let newline = pending.iter().position(|byte| *byte == b'\n')?;
    let line = pending.drain(..=newline).collect::<Vec<_>>();
    let text = String::from_utf8_lossy(&line);
    Some(text.trim_end_matches(['\r', '\n']).to_owned())
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn reads_and_writes_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut request = String::new();
            reader.read_line(&mut request).await.unwrap();
            assert_eq!(request, "hello\r\n");

            let stream = reader.get_mut();
            stream.write_all(b"world\r\n").await.unwrap();
            stream.shutdown().await.unwrap();
        });

        let mut connection = TcpConnection::new();
        connection.connect(&address.to_string()).await.unwrap();
        connection.send_line("hello").await.unwrap();
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Line("world".to_owned()))
        );
        assert_eq!(connection.next_event().await, None);
        connection.close().await.unwrap();
        server.await.unwrap();
    }

    #[test]
    fn extracts_complete_lines_from_persistent_buffer() {
        let mut pending = b"partial".to_vec();
        assert_eq!(take_line(&mut pending), None);
        assert_eq!(pending, b"partial");

        pending.extend_from_slice(b"\r\nnext");
        assert_eq!(take_line(&mut pending).as_deref(), Some("partial"));
        assert_eq!(pending, b"next");
    }
}
