use std::io;

use halbarad_protocol::SessionEndDetail;

use super::connection::ConnectionSlot;

pub(super) enum ShellOutcome {
    Quit,
    Connect(Option<String>),
    Disconnect,
    ConnectionLost,
    ConnectFinished {
        endpoint: String,
        result: io::Result<ConnectionSlot>,
    },
    DisconnectFinished {
        detail: SessionEndDetail,
        result: io::Result<()>,
    },
}
