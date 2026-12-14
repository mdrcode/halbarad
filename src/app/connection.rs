use std::convert::Infallible;
use std::io;
use std::sync::Arc;

use halbarad::demo::InMemoryConnection;
use halbarad_connection::{
    ConnectionEvent, MudConnection, ProtocolEmitter, TelnetConnection, TerminalSize,
};
use halbarad_shell::Notice;

pub(super) enum AppConnection {
    InMemory(InMemoryConnection),
    Telnet(Box<TelnetConnection>),
    Disconnected,
}

impl AppConnection {
    pub(super) fn is_connected(&self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

fn infallible_to_io(error: Infallible) -> io::Error {
    match error {}
}

impl MudConnection for AppConnection {
    type Event = ConnectionEvent;
    type Error = io::Error;

    async fn connect(&mut self, endpoint: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.connect(endpoint).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.connect(endpoint).await,
            Self::Disconnected => Err(io::Error::other("not connected")),
        }
    }

    async fn send_line(&mut self, line: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_line(line).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_line(line).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_bytes(bytes).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_bytes(bytes).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => connection
                .send_gmcp(message)
                .await
                .map_err(infallible_to_io),
            Self::Telnet(connection) => connection.send_gmcp(message).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_secret(line).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_secret(line).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn next_event(&mut self) -> Option<ConnectionEvent> {
        match self {
            Self::InMemory(connection) => connection.next_event().await,
            Self::Telnet(connection) => connection.next_event().await,
            Self::Disconnected => std::future::pending().await,
        }
    }

    async fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => connection.resize(size).await.map_err(infallible_to_io),
            Self::Telnet(connection) => connection.resize(size).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn close(&mut self) -> io::Result<()> {
        // The supervisor owns the transition to `Disconnected`.
        match self {
            Self::InMemory(connection) => connection.close().await.map_err(infallible_to_io),
            Self::Telnet(connection) => connection.close().await,
            Self::Disconnected => Ok(()),
        }
    }

    fn set_protocol_emitter(&mut self, emitter: Option<Arc<dyn ProtocolEmitter>>) {
        if let Self::Telnet(connection) = self {
            connection.set_protocol_emitter(emitter);
        }
    }
}

pub(super) fn normalize_endpoint(endpoint: &str) -> String {
    endpoint
        .strip_prefix("telnet://")
        .unwrap_or(endpoint)
        .trim()
        .to_owned()
}

fn connect_transport(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> Result<AppConnection, Box<dyn std::error::Error>> {
    let mut connection = TelnetConnection::new();
    if let Some(packages) = gmcp_packages {
        connection = connection.with_gmcp_packages(packages.to_vec());
    }
    if let Some(emitter) = emitter {
        connection.set_protocol_emitter(Some(Arc::clone(emitter)));
    }
    runtime.block_on(connection.connect(endpoint))?;
    Ok(AppConnection::Telnet(Box::new(connection)))
}

pub(super) fn switch_transport(
    runtime: &tokio::runtime::Runtime,
    connection: &mut AppConnection,
    new_endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> Result<Option<Notice>, Notice> {
    let dial_endpoint = normalize_endpoint(new_endpoint);
    match connect_transport(runtime, &dial_endpoint, emitter, gmcp_packages) {
        Ok(new_connection) => {
            let close_error = runtime.block_on(connection.close()).err();
            *connection = new_connection;
            Ok(close_error.map(|error| Notice::error(format!("disconnect failed: {error}"))))
        }
        Err(error) => Err(Notice::error(format!("connect failed: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_connection_reports_not_connected() {
        assert!(AppConnection::InMemory(InMemoryConnection::new()).is_connected());
        assert!(!AppConnection::Disconnected.is_connected());
    }

    #[test]
    fn normalizes_telnet_endpoint() {
        assert_eq!(normalize_endpoint("telnet://host:1"), "host:1");
        assert_eq!(normalize_endpoint(" host:1 "), "host:1");
    }
}
