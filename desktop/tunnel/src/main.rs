use std::process::ExitCode;
use tokio::signal::unix::{signal, SignalKind};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty()
        || args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        print!("{}", pack_tunnel::USAGE);
        return ExitCode::SUCCESS;
    }
    let config = match pack_tunnel::parse_args(&args) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("pack-tunnel: {err}");
            return ExitCode::from(2);
        }
    };
    let shutdown = async {
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sigint = signal(SignalKind::interrupt()).ok();
        tokio::select! {
            _ = async {
                if let Some(s) = sigterm.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(s) = sigint.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    };
    match pack_tunnel::run_tunnel(config, shutdown).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pack-tunnel: {err}");
            ExitCode::FAILURE
        }
    }
}
