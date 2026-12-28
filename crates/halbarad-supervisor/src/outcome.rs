use std::io;
use std::path::PathBuf;

use halbarad_protocol::SessionEndDetail;

use super::config_commands::PreparedConfigLoadCommand;
use super::connection::ConnectionSlot;

pub(super) enum ShellOutcome {
    Quit,
    ShowConfig,
    LoadConfig(PathBuf),
    ConfigLoaded(PreparedConfigLoadCommand),
    Connect(String),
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
