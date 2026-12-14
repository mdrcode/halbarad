use std::error::Error;

use halbarad::{ScriptedEngine, SessionEngine};

pub(super) type AppEngine = ScriptedEngine<SessionEngine>;

pub(super) fn scripted<E>(engine: E) -> Result<ScriptedEngine<E>, Box<dyn Error>> {
    ScriptedEngine::new(engine)
        .map_err(|error| Box::new(std::io::Error::other(error.to_string())) as Box<dyn Error>)
}
