use std::io;
use std::sync::Arc;

use halbarad_connection::{
    ConnectionEvent, ProtocolEmitter, SessionEndDetail, TelnetConnection, TerminalSize,
};
use halbarad_shell::Notice;

pub(crate) struct ConnectionSlot {
    connection: Option<Box<TelnetConnection>>,
}

impl ConnectionSlot {
    pub(crate) fn disconnected() -> Self {
        Self { connection: None }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    pub(crate) async fn connect_initial(
        &mut self,
        endpoint: &str,
        emitter: Option<&Arc<dyn ProtocolEmitter>>,
        gmcp_modules: Option<&[String]>,
    ) -> io::Result<()> {
        *self = connect_transport(endpoint, emitter, gmcp_modules).await?;
        Ok(())
    }

    pub(crate) async fn switch(
        &mut self,
        new_endpoint: &str,
        emitter: Option<&Arc<dyn ProtocolEmitter>>,
        gmcp_modules: Option<&[String]>,
    ) -> Result<Option<Notice>, Notice> {
        match connect_transport(new_endpoint, emitter, gmcp_modules).await {
            Ok(new_connection) => {
                let close_error = self
                    .close_with_detail(SessionEndDetail::Switched)
                    .await
                    .err();
                *self = new_connection;
                Ok(close_error.map(|error| Notice::error(format!("disconnect failed: {error}"))))
            }
            Err(error) => Err(Notice::error(format!("connect failed: {error}"))),
        }
    }
}

impl ConnectionSlot {
    pub(crate) fn set_gmcp_modules(&mut self, modules: Vec<String>) {
        if let Some(connection) = &mut self.connection {
            connection.set_gmcp_modules(modules);
        }
    }

    pub(crate) async fn send_line(&mut self, line: &str) -> io::Result<()> {
        match &mut self.connection {
            Some(connection) => connection.send_line(line).await,
            None => Ok(()),
        }
    }

    pub(crate) async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.connection {
            Some(connection) => connection.send_bytes(bytes).await,
            None => Ok(()),
        }
    }

    pub(crate) async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        match &mut self.connection {
            Some(connection) => connection.send_gmcp(message).await,
            None => Ok(()),
        }
    }

    pub(crate) async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        match &mut self.connection {
            Some(connection) => connection.send_secret(line).await,
            None => Ok(()),
        }
    }

    pub(crate) async fn next_event(&mut self) -> Option<ConnectionEvent> {
        match &mut self.connection {
            Some(connection) => connection.next_event().await,
            None => std::future::pending().await,
        }
    }

    pub(crate) async fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        match &mut self.connection {
            Some(connection) => connection.resize(size).await,
            None => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) async fn close(&mut self) -> io::Result<()> {
        self.close_with_detail(SessionEndDetail::Closed).await
    }

    pub(crate) async fn close_with_detail(&mut self, detail: SessionEndDetail) -> io::Result<()> {
        let Some(mut connection) = self.connection.take() else {
            return Ok(());
        };
        connection.close_with_detail(detail).await
    }
}

pub(crate) fn normalize_endpoint(endpoint: &str) -> String {
    let endpoint = endpoint.trim();
    endpoint
        .strip_prefix("telnet://")
        .unwrap_or(endpoint)
        .trim()
        .to_owned()
}

async fn connect_transport(
    endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_modules: Option<&[String]>,
) -> io::Result<ConnectionSlot> {
    let mut connection = TelnetConnection::new();
    if let Some(modules) = gmcp_modules {
        connection = connection.with_gmcp_modules(modules.to_vec());
    }
    if let Some(emitter) = emitter {
        connection.set_protocol_emitter(Some(Arc::clone(emitter)));
    }
    connection.connect(endpoint).await?;
    Ok(ConnectionSlot {
        connection: Some(Box::new(connection)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_connection_reports_not_connected() {
        assert!(!ConnectionSlot::disconnected().is_connected());
    }

    #[tokio::test]
    async fn close_transitions_to_disconnected() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let accept = tokio::spawn(async move {
            let _ = listener.accept().await;
        });

        let mut slot = ConnectionSlot::disconnected();
        slot.connect_initial(&endpoint, None, None).await.unwrap();
        assert!(slot.is_connected());

        slot.close().await.unwrap();
        assert!(!slot.is_connected());
        let _ = accept.await;
    }

    #[test]
    fn normalizes_telnet_endpoint() {
        assert_eq!(normalize_endpoint("telnet://host:1"), "host:1");
        assert_eq!(normalize_endpoint(" host:1 "), "host:1");
    }
}
