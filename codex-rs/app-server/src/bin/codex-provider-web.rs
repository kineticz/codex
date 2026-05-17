use anyhow::Result;
use clap::Parser;
use codex_arg0::Arg0DispatchPaths;
use codex_arg0::arg0_dispatch_or_else;
use std::net::SocketAddr;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
struct ProviderWebArgs {
    /// HTTP bind address for the provider web interface.
    #[arg(long = "bind", default_value = "127.0.0.1:7788")]
    bind: SocketAddr,

    /// Optional override for CODEX_HOME.
    #[arg(long = "codex-home")]
    codex_home: Option<PathBuf>,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    arg0_dispatch_or_else(|arg0_paths: Arg0DispatchPaths| async move {
        let args = ProviderWebArgs::parse();
        codex_app_server::run_provider_web_ui(arg0_paths, args.bind, args.codex_home).await
    })
}
