use clap::Parser;
use mimalloc::MiMalloc;
use pdfs_pbfs::run::{run, Cli};
use pdfs_pbfs::Algo;
use std::process::ExitCode;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

/// PBFS: one BFS per source, sources in parallel.
#[derive(Parser)]
#[command(name = "pbfs", version)]
struct Args {
    #[command(flatten)]
    cli: Cli,
}

fn main() -> ExitCode {
    run(Algo::Bfs, &Args::parse().cli)
}
