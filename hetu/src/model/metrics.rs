//! Allocator purging and the result CSV.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

/// Returns freed memory to the OS (forced mimalloc collection).
pub fn purge_allocator() {
    extern "C" {
        fn mi_collect(force: bool);
    }
    // SAFETY: mimalloc is linked in (the binaries use it as the global allocator) and
    // `mi_collect` may be called from any thread. Broadcast clears worker-thread free
    // lists before returning pages to the OS so subsequent RSS deltas exclude stale pages.
    rayon::broadcast(|_| unsafe { mi_collect(true) });
    unsafe { mi_collect(true) };
}

/// One row of the result CSV. All four programs write the same columns.
#[derive(Debug, Clone, Default)]
pub struct ResultRow {
    pub dataset: String,
    pub reachable: usize,
    pub unreachable: usize,
}

pub const RESULT_COLUMNS: &str = "dataset, reachable, unreachable, total";

impl ResultRow {
    fn line(&self) -> String {
        format!(
            "{}, {}, {}, {}",
            self.dataset,
            self.reachable,
            self.unreachable,
            self.reachable + self.unreachable
        )
    }

    /// Appends the row to `path`, writing the header first if the file is new or empty.
    pub fn append_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let need_header = std::fs::metadata(path).map_or(true, |m| m.len() == 0);
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        if need_header {
            writeln!(file, "{RESULT_COLUMNS}")?;
        }
        writeln!(file, "{}", self.line())
    }

    /// Human-readable summary on stdout.
    pub fn print(&self) {
        println!(
            "Reachable: {}, Unreachable: {}, Total: {}",
            self.reachable,
            self.unreachable,
            self.reachable + self.unreachable
        );
    }
}
