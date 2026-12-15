//! TopoNet baseline (Rust): rule encoding with plain BDD operations and one backward
//! counting flood per destination edge device.

// The baseline is kept as ported from TopoNet, including helpers it does not call.
#![allow(dead_code)]

mod topo_runner;
mod util;
mod verifier;

use crate::topo_runner::TopoRunner;
use mimalloc::MiMalloc;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[macro_use]
extern crate lazy_static;

lazy_static! {
    pub static ref EXIST_COUNT: AtomicUsize = AtomicUsize::new(0);
    pub static ref NONEXIST_COUNT: AtomicUsize = AtomicUsize::new(0);
}

fn usage() -> ! {
    eprintln!(
        "usage: toponet-rust [--data-dir DIR] [--dataset NAME[,NAME...]] [--threads N] [--output DIR]\n\
         Environment fallbacks: DATA_DIR, K_LIST (datasets fattree<k>), RAYON_NUM_THREADS, OUTPUT_DIR."
    );
    std::process::exit(2);
}

struct Options {
    data_dir: String,
    datasets: Vec<(String, String)>,
    output: String,
}

fn parse_options() -> Options {
    let mut data_dir = std::env::var("DATA_DIR").ok();
    let mut dataset: Option<String> = None;
    let mut threads: Option<usize> = None;
    let mut output = std::env::var("OUTPUT_DIR").unwrap_or_else(|_| "results".to_string());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--data-dir" => data_dir = Some(value()),
            "--dataset" => dataset = Some(value()),
            "--threads" => threads = Some(value().parse().unwrap_or_else(|_| usage())),
            "--output" => output = value(),
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }
    if let Some(threads) = threads {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .expect("cannot set the thread count");
    }
    let data_dir = data_dir.unwrap_or_else(|| usage());
    let data_dir = data_dir.trim_end_matches('/').to_string();
    let names: Vec<String> = match (dataset, std::env::var("K_LIST").ok()) {
        (Some(list), _) => list.split(',').map(|s| s.trim().to_string()).collect(),
        (None, Some(ks)) => ks
            .split(',')
            .map(|k| format!("fattree{}", k.trim()))
            .collect(),
        (None, None) => Vec::new(),
    };
    let datasets = if names.is_empty() {
        let name = data_dir.rsplit('/').next().unwrap_or("dataset").to_string();
        vec![(name, data_dir.clone())]
    } else {
        names
            .into_iter()
            .filter(|n| !n.is_empty())
            .map(|name| {
                let nested = format!("{}/fattree/{}", data_dir, name);
                let dir = if std::path::Path::new(&format!("{nested}/routes")).is_dir() {
                    nested
                } else {
                    format!("{}/{}", data_dir, name)
                };
                (name, dir)
            })
            .collect()
    };
    Options {
        data_dir,
        datasets,
        output,
    }
}

fn main() -> std::io::Result<()> {
    let options = parse_options();
    let out_path = format!("{}/toponet-rust.csv", options.output.trim_end_matches('/'));
    std::fs::create_dir_all(&options.output)?;
    let need_header = std::fs::metadata(&out_path).map_or(true, |m| m.len() == 0);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&out_path)?;
    if need_header {
        writeln!(
            file,
            "dataset, reachable, unreachable, total"
        )?;
    }
    println!("Data: {}", options.data_dir);
    println!("Output: {}", out_path);

    for (name, dir) in options.datasets {
        EXIST_COUNT.store(0, Ordering::SeqCst);
        NONEXIST_COUNT.store(0, Ordering::SeqCst);
        println!("Running {} ({})", name, dir);

        let mut topo_runner = TopoRunner::new(128);
        topo_runner.set_file_dir(&dir);
        topo_runner.build();
        topo_runner.verify();

        let reachable = EXIST_COUNT.load(Ordering::SeqCst);
        let unreachable = NONEXIST_COUNT.load(Ordering::SeqCst);
        writeln!(
            file,
            "{}, {}, {}, {}",
            name,
            reachable,
            unreachable,
            reachable + unreachable
        )?;
        file.flush()?;

        println!(
            "Reachable: {}, Unreachable: {}, Total: {}",
            reachable,
            unreachable,
            reachable + unreachable
        );
    }
    Ok(())
}
