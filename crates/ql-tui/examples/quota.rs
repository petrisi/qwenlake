//! Print the status-bar quota label: `cargo run -p ql-tui --example quota`
#[tokio::main]
async fn main() {
    match ql_tui::quota::fetch().await {
        Some(q) => println!("{}", q.label()),
        None => println!("(no quota: qwencloud CLI missing, not logged in, or no active Token Plan)"),
    }
}
