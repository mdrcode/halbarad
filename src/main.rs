use std::error::Error;

use halbarad::component_traits::UserInterface;
use halbarad::shell::{EchoEngine, InMemoryConnection, TerminalShell};
use halbarad::tcp::TcpConnection;

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1) {
        Some(endpoint) => {
            let mut shell = TerminalShell::<TcpConnection, EchoEngine>::new(endpoint);
            shell.run(EchoEngine, TcpConnection::new())
        }
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, EchoEngine>::new("in-memory");
            shell.run(EchoEngine, InMemoryConnection::new())
        }
    }
}
