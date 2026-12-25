//! Shows test scenes in a window, or writes them to a PNG.

mod export;
mod window;

use std::{error::Error, path::PathBuf, process::ExitCode};

use pwart_testing::scenes;

const USAGE: &str = "usage: pwart_viewer [scene] [--png <path> [--cpu]]";

struct Args {
    /// Index into `scenes::ALL`.
    scene: usize,
    png: Option<PathBuf>,
    cpu: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        scene: 0,
        png: None,
        cpu: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--png" => parsed.png = Some(args.next().ok_or("--png needs a path")?.into()),
            "--cpu" => parsed.cpu = true,
            name => {
                parsed.scene = scenes::ALL
                    .iter()
                    .position(|scene| scene.name == name)
                    .ok_or_else(|| format!("unknown scene: {name}"))?;
            }
        }
    }
    if parsed.cpu && parsed.png.is_none() {
        return Err("--cpu only works with --png".into());
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            let names: Vec<_> = scenes::ALL.iter().map(|scene| scene.name).collect();
            eprintln!("{e}\n{USAGE}\nscenes: {}", names.join(", "));
            return ExitCode::FAILURE;
        }
    };
    let result: Result<(), Box<dyn Error>> = match &args.png {
        Some(path) => export::run(&scenes::ALL[args.scene], path, args.cpu),
        None => window::run(args.scene),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
