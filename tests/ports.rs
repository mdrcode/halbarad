use halbarad_engine::{Engine, EngineAction, EngineEvent};

struct MockEngine;

impl Engine for MockEngine {
    fn apply(&mut self, _event: EngineEvent) -> Vec<EngineAction> {
        Vec::new()
    }
}

#[test]
fn engine_port_is_implementable() {
    let mut engine = MockEngine;
    assert!(engine.apply(EngineEvent::SecretInput).is_empty());
}
