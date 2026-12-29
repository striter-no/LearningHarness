//! Standalone scripted OpenAI-compatible server for demos and manual testing.
//! `cargo run --example mock_server` → base URL http://127.0.0.1:8080/v1
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let server = learningharness::mock::MockServer::start_at("127.0.0.1:8080").await.expect("bind");
    eprintln!("mock OpenAI server on {}", server.base_url());
    tokio::signal::ctrl_c().await.ok();
}
