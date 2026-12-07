use std::error::Error;

use halbarad::component_traits::UserInterface;
use halbarad::shell::{EchoEngine, InMemoryConnection, TerminalShell};
use halbarad::tcp::TcpConnection;
use halbarad::telnet::TelnetConnection;

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1) {
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, EchoEngine>::new("in-memory");
            shell.run(EchoEngine, InMemoryConnection::new())
        }
        Some(endpoint) => {
            if let Some(endpoint) = endpoint.strip_prefix("tcp://") {
                let mut shell = TerminalShell::<TcpConnection, EchoEngine>::new(endpoint);
                shell.run(EchoEngine, TcpConnection::new())
            } else {
                let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(&endpoint);
                let mut shell = TerminalShell::<TelnetConnection, EchoEngine>::new(endpoint);
                shell.run(EchoEngine, TelnetConnection::new())
            }
        }
    }
}
