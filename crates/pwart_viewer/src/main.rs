//! Opens demo scenes in a window, or writes them to a PNG.

mod export;
mod window;

use std::{error::Error, path::PathBuf, process::ExitCode};

use pwart::{Color, Rect, gpu::DemoScene};

const USAGE: &str = "usage: pwart_viewer [clear|triangle|rect] [--png <path>]";

const SCENES: [(&str, DemoScene); 3] = [
    ("clear", DemoScene::Clear),
    ("triangle", DemoScene::Triangle),
    (
        "rect",
        DemoScene::Rect {
            rect: Rect::from_xywh(40.0, 40.0, 320.0, 160.0),
            color: Color::new(0.2, 0.4, 1.0, 1.0),
        },
    ),
];
const BACKGROUND: Color = Color::new(0.95, 0.95, 0.97, 1.0);

struct Args {
    scene: usize,
    png: Option<PathBuf>,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        scene: 0,
        png: None,
    };
    while let Some(arg) = args.next() {
        if arg == "--png" {
            let path = args.next().ok_or("--png needs a path")?;
            parsed.png = Some(path.into());
        } else {
            parsed.scene = SCENES
                .iter()
                .position(|(name, _)| *name == arg)
                .ok_or_else(|| format!("unknown argument: {arg}"))?;
        }
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let result: Result<(), Box<dyn Error>> = match &args.png {
        Some(path) => export::write_png(SCENES[args.scene].1, path),
        None => window::run(args.scene),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
