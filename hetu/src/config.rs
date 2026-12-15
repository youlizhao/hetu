//! Command-line options and tuning parameters.
//!
//! Every tuning parameter can be overridden with an environment variable.

use clap::Args;
use crate::detect::graph::DeliveryMode;
use crate::np_bdd::TableConfig;
use std::path::{Path, PathBuf};

/// Options shared by all HeTu programs.
#[derive(Args, Debug, Clone)]
pub struct CommonArgs {
    /// Dataset directory, or the directory that holds `fattree/<name>/` when --dataset or
    /// K_LIST is given.
    #[arg(long, env = "DATA_DIR", value_name = "DIR")]
    pub data_dir: PathBuf,

    /// Dataset name(s), comma separated, looked up as DIR/fattree/<name> or DIR/<name>
    /// (e.g. fattree40).
    #[arg(long, value_name = "NAME[,NAME...]")]
    pub dataset: Option<String>,

    /// FatTree sizes, comma separated: runs datasets fattree<k> (ignored with --dataset).
    #[arg(long = "k-list", env = "K_LIST", value_name = "K[,K...]")]
    pub k_list: Option<String>,

    /// Worker threads (default: all cores).
    #[arg(long, env = "RAYON_NUM_THREADS", value_name = "N")]
    pub threads: Option<usize>,

    /// Directory for the result CSV.
    #[arg(
        long,
        env = "OUTPUT_DIR",
        value_name = "DIR",
        default_value = "results"
    )]
    pub output: PathBuf,

    /// Stop after encoding (no verification).
    #[arg(long)]
    pub encode_only: bool,

    /// Print encoding progress every 30 s.
    #[arg(long)]
    pub progress: bool,

    /// Stage 1: all-pair reachability.
    #[arg(long, env = "HETU_REACH", value_name = "0|1", default_value = "1", value_parser = parse_switch, action = clap::ArgAction::Set)]
    pub reach: bool,

    /// Stage 2: full-space blackhole / loop detection (Algorithm S5).
    #[arg(long, env = "HETU_DETECT", value_name = "0|1", default_value = "0", value_parser = parse_switch, action = clap::ArgAction::Set)]
    pub detect: bool,

    /// Stage 3: path tracing and rule localization (requires stage 2).
    #[arg(long, env = "HETU_LOCATE", value_name = "0|1", default_value = "0", value_parser = parse_switch, action = clap::ArgAction::Set)]
    pub locate: bool,
}

fn parse_switch(raw: &str) -> Result<bool, String> {
    match raw.trim() {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        other => Err(format!("expected 0 or 1, got {other:?}")),
    }
}

/// Which stages run. Stages 1 and 2 need only the encoding; stage 3 traces reachable pairs
/// (if stage 1 ran) and explains S5 failures (from stage 2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stages {
    /// Stage 1: all-pair reachability (`<output>/<program>.csv`).
    pub reach: bool,
    /// Stage 2: full-space blackhole and loop detection (`<output>/detect.csv`).
    pub detect: bool,
    /// Stage 3: path tracing and rule localization (`<output>/locate.txt`).
    pub locate: bool,
}

impl CommonArgs {
    /// The stages selected by `HETU_REACH` / `HETU_DETECT` / `HETU_LOCATE`.
    pub fn stages(&self) -> Result<Stages, String> {
        let stages = Stages {
            reach: self.reach,
            detect: self.detect,
            locate: self.locate,
        };
        if stages == Stages::default() {
            return Err("no stage selected: set HETU_REACH, HETU_DETECT or HETU_LOCATE".to_string());
        }
        if stages.locate && !stages.detect {
            return Err("HETU_LOCATE requires HETU_DETECT=1".to_string());
        }
        if stages.locate && self.encode_only {
            return Err("HETU_LOCATE cannot be combined with --encode-only".to_string());
        }
        Ok(stages)
    }
}

/// Stage 2 (Algorithm S5) options from environment variables.
#[derive(Debug, Clone, Copy)]
pub struct DetectOptions {
    /// `HETU_FULL_SPACE`: override full-space FIB encoding (`None` = enabled whenever stage 2 runs).
    pub full_space: Option<bool>,
    /// `HETU_DELIVERY_FROM_PS`: how local delivery `T_v` is built (`auto`, `0`, `1`).
    pub delivery: DeliveryMode,
    /// `HETU_STOP_AT_EDGE` (default 0): stop backward propagation upon hitting an edge
    /// source (enable only if edge devices never carry transit traffic).
    pub stop_at_edge: bool,
}

impl DetectOptions {
    pub fn from_env() -> Result<Self, String> {
        let full_space = match std::env::var("HETU_FULL_SPACE") {
            Ok(v) if !v.trim().is_empty() => Some(parse_switch(&v)?),
            _ => None,
        };
        let delivery = match std::env::var("HETU_DELIVERY_FROM_PS") {
            Ok(v) if !v.trim().is_empty() => match v.trim().to_ascii_lowercase().as_str() {
                "auto" => DeliveryMode::Auto,
                "1" | "true" | "on" | "yes" => DeliveryMode::PacketSpace,
                "0" | "false" | "off" | "no" => DeliveryMode::SelfRulesOnly,
                other => {
                    return Err(format!(
                        "invalid HETU_DELIVERY_FROM_PS={other:?} (expected auto, 0, or 1)"
                    ));
                }
            },
            _ => DeliveryMode::Auto,
        };
        Ok(DetectOptions {
            full_space,
            delivery,
            stop_at_edge: env_flag("HETU_STOP_AT_EDGE", false),
        })
    }
}

/// Source / pair selection of stages 2 and 3 and threads of stage 3 (environment variables).
#[derive(Debug, Clone)]
pub struct PairOptions {
    /// `HETU_TRACE_SRC`: only this source (default: every edge device).
    pub src: Option<String>,
    /// `HETU_TRACE_DST`: only this destination for stage 3 REACH tracing, `*` = every
    /// destination (default: the first destination by name).
    pub dst: Option<String>,
    /// `HETU_TRACE_PAIRS`: explicit `src:dst` pairs, comma separated, or `@FILE` with one
    /// `src,dst` or `src:dst` per line. Overrides `HETU_TRACE_SRC` / `HETU_TRACE_DST`.
    pub pairs: Option<Vec<(String, String)>>,
    /// `HETU_LOCATE_THREADS`: threads of stage 3 (default: the rayon pool size).
    pub locate_threads: Option<usize>,
}

impl PairOptions {
    pub fn from_env() -> Result<Self, String> {
        let non_empty = |name: &str| std::env::var(name).ok().filter(|s| !s.trim().is_empty());
        let pairs = match non_empty("HETU_TRACE_PAIRS") {
            None => None,
            Some(raw) => Some(parse_pairs(&raw)?),
        };
        Ok(PairOptions {
            src: non_empty("HETU_TRACE_SRC"),
            dst: non_empty("HETU_TRACE_DST"),
            pairs,
            locate_threads: env_parse("HETU_LOCATE_THREADS"),
        })
    }
}

fn parse_pairs(raw: &str) -> Result<Vec<(String, String)>, String> {
    let text = match raw.trim().strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read HETU_TRACE_PAIRS file {path}: {e}"))?,
        None => raw.replace(',', "\n"),
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (s, d) = l
                .split_once(|c| c == ':' || c == ',')
                .ok_or_else(|| format!("bad pair {l:?} (expected src:dst)"))?;
            Ok((s.trim().to_string(), d.trim().to_string()))
        })
        .collect()
}

/// A dataset to run: display name and directory.
#[derive(Debug, Clone)]
pub struct DatasetSpec {
    pub name: String,
    pub dir: PathBuf,
}

impl CommonArgs {
    /// The datasets selected by --dataset / K_LIST, or DATA_DIR itself.
    pub fn datasets(&self) -> Result<Vec<DatasetSpec>, String> {
        let names: Vec<String> = match (&self.dataset, &self.k_list) {
            (Some(list), _) => split_list(list),
            (None, Some(ks)) => split_list(ks)
                .into_iter()
                .map(|k| format!("fattree{k}"))
                .collect(),
            (None, None) => {
                let name = self.data_dir.file_name().map_or_else(
                    || "dataset".to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                return check_dataset(name, self.data_dir.clone()).map(|d| vec![d]);
            }
        };
        if names.is_empty() {
            return Err("no dataset given".to_string());
        }
        names
            .into_iter()
            .map(|name| {
                let candidates = [
                    self.data_dir.join("fattree").join(&name),
                    self.data_dir.join(&name),
                ];
                let dir = candidates
                    .iter()
                    .find(|d| d.join("routes").is_dir())
                    .cloned()
                    .unwrap_or_else(|| candidates[0].clone());
                check_dataset(name, dir)
            })
            .collect()
    }
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn check_dataset(name: String, dir: PathBuf) -> Result<DatasetSpec, String> {
    if !dir.join("routes").is_dir() {
        return Err(format!(
            "dataset {name}: {} has no routes/ directory",
            dir.display()
        ));
    }
    Ok(DatasetSpec { name, dir })
}

fn env_flag(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => !matches!(v.trim(), "0" | "false" | "off" | "no"),
        Err(_) => default,
    }
}

fn env_parse<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

/// Fraction of the route files' size that the NP-BDD table may use by default.
pub const TABLE_CAP_FRACTION_PERCENT: u64 = 20;

/// Tuning parameters (environment variables).
#[derive(Debug, Clone)]
pub struct Tuning {
    /// `HETU_TABLE_MB`: byte budget of the NP-BDD table in MB (default: 20% of the route
    /// files' size; 0 = bound by entry count instead).
    pub table_mb: Option<f64>,
    /// `HETU_TABLE_EPHEMERAL` (default 1): evicted table ids are dropped, not rebuilt.
    pub ephemeral: bool,
    /// `HETU_TABLE_REVIVE` (default 1): a recomputed result takes back its evicted id.
    pub revive: bool,
}

impl Tuning {
    pub fn from_env() -> Self {
        Tuning {
            table_mb: env_parse("HETU_TABLE_MB"),
            ephemeral: env_flag("HETU_TABLE_EPHEMERAL", true),
            revive: env_flag("HETU_TABLE_REVIVE", true),
        }
    }

    /// Table budget in MB for route files of `route_bytes` bytes.
    pub fn table_mb_for(&self, route_bytes: u64) -> f64 {
        self.table_mb.unwrap_or_else(|| {
            (route_bytes * TABLE_CAP_FRACTION_PERCENT / 100 / (1024 * 1024)).max(1) as f64
        })
    }

    pub fn table_config(&self, route_bytes: u64) -> TableConfig {
        TableConfig {
            table_bytes: (self.table_mb_for(route_bytes) * 1024.0 * 1024.0) as usize,
            ephemeral: self.ephemeral,
            revive: self.revive,
        }
    }
}

/// `<output>/<program>.csv`.
pub fn result_path(output: &Path, program: &str) -> PathBuf {
    output.join(format!("{program}.csv"))
}
