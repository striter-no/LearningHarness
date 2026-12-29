use learningharness::config::{Config, Role};

#[test]
fn loads_sandbox_config() {
    let path = std::env::var("LH_CONFIG_TEST").unwrap_or_default();
    if path.is_empty() { return; }
    let cfg = Config::load_from(&path).expect("parse");
    eprintln!("providers={} configured={} default={:?}", cfg.providers.len(), cfg.is_configured(), cfg.models.default);
    assert!(cfg.is_configured());
    let _ = Role::Tutor;
}
