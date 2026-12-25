//! ```bash
//! cargo run -p pwart_fuzz                     # every target for a minute
//! cargo run -p pwart_fuzz -- canvas 600       # one target for ten minutes
//! cargo run -p pwart_fuzz -- canvas 600 7     # with other random numbers
//! cargo run -p pwart_fuzz -- canvas some_file # a single input
//! ```
//!
//! Failures are saved in `crates/pwart_fuzz/failures`, where a test finds them.

use std::{env, process::Command, time::Duration};

use pwart_fuzz::{coverage, engine, memory, targets};

#[global_allocator]
static ALLOCATOR: memory::Counting = memory::Counting;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    // The counters have to be compiled in, so this program compiles itself again.
    if coverage::Coverage::new().is_none() {
        return run_with_counters(&arguments);
    }
    let name = arguments.first().map_or("all", String::as_str);
    let chosen: Vec<_> = targets::ALL
        .iter()
        .filter(|target| name == "all" || target.name == name)
        .collect();
    if chosen.is_empty() {
        let names: Vec<_> = targets::ALL.iter().map(|target| target.name).collect();
        return Err(format!("no target {name}, only {}", names.join(", ")).into());
    }
    // One input instead of a search, to look into it.
    if let Some(path) = arguments.get(1).filter(|a| a.parse::<u64>().is_err()) {
        let input = std::fs::read(path)?;
        let started = std::time::Instant::now();
        for target in chosen {
            println!("{}: {:?}", target.name, engine::run(target, &input));
        }
        println!("{:?}", started.elapsed());
        return Ok(());
    }
    // Panics are what we are looking for. They are reported once, at the end.
    std::panic::set_hook(Box::new(|_| ()));
    let seconds = arguments.get(1).map_or(Ok(60), |s| s.parse())?;
    let seed = arguments.get(2).map_or(Ok(1), |s| s.parse())?;
    let mut has_failed = false;
    for target in chosen {
        if let Some(failure) = engine::search(target, Duration::from_secs(seconds), seed) {
            has_failed = true;
            let path = engine::save(target.name, &failure.input)?;
            eprintln!("{}: {}", target.name, failure.reason);
            eprintln!("saved as {}", path.display());
        }
    }
    if has_failed {
        return Err("run `cargo test -p pwart_fuzz` to see where".into());
    }
    Ok(())
}

fn run_with_counters(arguments: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let version = Command::new("rustc").arg("-vV").output()?;
    let version = String::from_utf8(version.stdout)?;
    // Naming the platform keeps the flags away from build scripts.
    let host = version.lines().find_map(|line| line.strip_prefix("host: "));
    let status = Command::new("cargo")
        .args([
            "run",
            "--quiet",
            "--package",
            "pwart_fuzz",
            "--profile",
            "fuzz",
        ])
        .args(["--target", host.ok_or("rustc does not name its host")?])
        .args(["--target-dir", "target/fuzz", "--"])
        .args(arguments)
        .env("RUSTFLAGS", coverage::RUSTFLAGS)
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .status()?;
    std::process::exit(status.code().unwrap_or(1));
}
