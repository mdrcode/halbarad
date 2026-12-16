use std::convert::Infallible;
use std::io;
use std::sync::Arc;

use crate::in_memory::InMemoryConnection;
use halbarad_connection::{
    ConnectionEvent, MudConnection, ProtocolEmitter, TelnetConnection, TerminalSize,
};
use halbarad_shell::Notice;

pub struct AppConnection {
    inner: AppConnectionInner,
}

enum AppConnectionInner {
    InMemory(InMemoryConnection),
    Telnet(Box<TelnetConnection>),
    Disconnected,
}

impl AppConnection {
    pub fn in_memory() -> Self {
        Self {
            inner: AppConnectionInner::InMemory(InMemoryConnection::new()),
        }
    }

    pub fn telnet(connection: TelnetConnection) -> Self {
        Self {
            inner: AppConnectionInner::Telnet(Box::new(connection)),
        }
    }

    pub fn disconnected() -> Self {
        Self {
            inner: AppConnectionInner::Disconnected,
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        !matches!(self.inner, AppConnectionInner::Disconnected)
    }
}

fn infallible_to_io(error: Infallible) -> io::Error {
    match error {}
}

impl MudConnection for AppConnection {
    type Event = ConnectionEvent;
    type Error = io::Error;

    async fn connect(&mut self, endpoint: &str) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.connect(endpoint).await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.connect(endpoint).await,
            AppConnectionInner::Disconnected => Err(io::Error::other("not connected")),
        }
    }

    async fn send_line(&mut self, line: &str) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.send_line(line).await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.send_line(line).await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.send_bytes(bytes).await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.send_bytes(bytes).await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => connection
                .send_gmcp(message)
                .await
                .map_err(infallible_to_io),
            AppConnectionInner::Telnet(connection) => connection.send_gmcp(message).await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.send_secret(line).await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.send_secret(line).await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    async fn next_event(&mut self) -> Option<ConnectionEvent> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => connection.next_event().await,
            AppConnectionInner::Telnet(connection) => connection.next_event().await,
            AppConnectionInner::Disconnected => std::future::pending().await,
        }
    }

    async fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.resize(size).await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.resize(size).await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    async fn close(&mut self) -> io::Result<()> {
        // The supervisor owns the transition to `Disconnected`.
        match &mut self.inner {
            AppConnectionInner::InMemory(connection) => {
                connection.close().await.map_err(infallible_to_io)
            }
            AppConnectionInner::Telnet(connection) => connection.close().await,
            AppConnectionInner::Disconnected => Ok(()),
        }
    }

    fn set_protocol_emitter(&mut self, emitter: Option<Arc<dyn ProtocolEmitter>>) {
        if let AppConnectionInner::Telnet(connection) = &mut self.inner {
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

async fn connect_transport(
    endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> anyhow::Result<AppConnection> {
    let mut connection = TelnetConnection::new();
    if let Some(packages) = gmcp_packages {
        connection = connection.with_gmcp_packages(packages.to_vec());
    }
    if let Some(emitter) = emitter {
        connection.set_protocol_emitter(Some(Arc::clone(emitter)));
    }
    connection.connect(endpoint).await?;
    Ok(AppConnection::telnet(connection))
}

pub(super) async fn switch_transport(
    connection: &mut AppConnection,
    new_endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> Result<Option<Notice>, Notice> {
    let dial_endpoint = normalize_endpoint(new_endpoint);
    match connect_transport(&dial_endpoint, emitter, gmcp_packages).await {
        Ok(new_connection) => {
            let close_error = connection.close().await.err();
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
        assert!(AppConnection::in_memory().is_connected());
        assert!(!AppConnection::disconnected().is_connected());
    }

    #[test]
    fn normalizes_telnet_endpoint() {
        assert_eq!(normalize_endpoint("telnet://host:1"), "host:1");
        assert_eq!(normalize_endpoint(" host:1 "), "host:1");
    }
}
