use clap::Parser;
use hetu::config::CommonArgs;
use mimalloc::MiMalloc;
use std::process::ExitCode;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

/// HeTu ablation without NP-Net (NP-BDD encoding + TopoNet-style verification).
#[derive(Parser)]
#[command(name = "hetu-wo-npnet", version)]
struct Cli {
    #[command(flatten)]
    common: CommonArgs,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    hetu::runner::run(hetu::runner::HETU_WO_NPNET, &cli.common)
}
