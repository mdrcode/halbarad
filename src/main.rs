use std::error::Error;

use halbarad::component_traits::UserInterface;
use halbarad::demo::{DemoEngine, InMemoryConnection};
use halbarad::engine::SessionEngine;
use halbarad::shell::TerminalShell;
use halbarad::tcp::TcpConnection;
use halbarad::telnet::TelnetConnection;

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1) {
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, DemoEngine>::new("in-memory");
            shell.run(DemoEngine::new(), InMemoryConnection::new())
        }
        Some(endpoint) => {
            if let Some(endpoint) = endpoint.strip_prefix("tcp://") {
                let mut shell = TerminalShell::<TcpConnection, SessionEngine>::new(endpoint);
                shell.run(SessionEngine::new(), TcpConnection::new())
            } else {
                let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(&endpoint);
                let mut shell = TerminalShell::<TelnetConnection, SessionEngine>::new(endpoint);
                shell.run(SessionEngine::new(), TelnetConnection::new())
            }
        }
    }
}
