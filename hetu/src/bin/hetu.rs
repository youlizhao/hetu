use clap::Parser;
use hetu::config::CommonArgs;
use mimalloc::MiMalloc;
use std::process::ExitCode;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

/// HeTu: NP-BDD encoding + NP-Net verification.
#[derive(Parser)]
#[command(name = "hetu", version)]
struct Cli {
    #[command(flatten)]
    common: CommonArgs,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    hetu::runner::run(hetu::runner::HETU, &cli.common)
}
