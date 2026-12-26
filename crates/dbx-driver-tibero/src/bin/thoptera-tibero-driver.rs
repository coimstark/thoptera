//! See `dbx_driver_tibero::driver`. Started by Thoptera, usually over SSH.

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("--check") {
        let status = dbx_driver_tibero::detect_runtime_status(None, None);
        println!("thoptera-tibero-driver {}\n{} {}", env!("CARGO_PKG_VERSION"), status.summary, status.guidance);
        std::process::exit(i32::from(!status.is_ready()));
    }
    dbx_driver_tibero::driver::serve(tokio::io::BufReader::new(tokio::io::stdin()), tokio::io::stdout()).await;
    // The vendor client's threads must not keep the process alive.
    std::process::exit(0);
}
