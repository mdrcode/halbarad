use std::error::Error;

use halbarad::component_traits::UserInterface;
use halbarad::shell::{EchoEngine, InMemoryConnection, TerminalShell};

fn main() -> Result<(), Box<dyn Error>> {
    let mut shell = TerminalShell::new();
    shell.run(EchoEngine, InMemoryConnection::new())
}
