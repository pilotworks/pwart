//! Shows test scenes in a window, or writes them to a PNG.

mod export;
mod scrolling;
mod system_text;
mod window;

use std::{error::Error, path::PathBuf, process::ExitCode, time::Duration};

use pwart::{Affine, Picture, backend::wgpu::WgpuContext};
use pwart_host::surface;
use pwart_testing::scenes;

const USAGE: &str = "usage: pwart_viewer [scene | --text <text>] [--png <path> [--cpu] | --wide]
       pwart_viewer page [--scroll-test <seconds>] [--backend <name>]\n\
                     backends: metal, wgpu";

/// What to show.
pub enum Content {
    /// Index into `scenes::ALL`.
    Scene(usize),
    /// Text in system fonts.
    Text(system_text::Paragraph),
    /// A long page. Only for windows.
    Page(Box<scrolling::ScrollingPage>),
}

impl Content {
    pub fn picture(&self, root: Affine) -> Picture {
        match self {
            Self::Scene(index) => scenes::ALL[*index].picture(root),
            Self::Text(paragraph) => paragraph.picture(root),
            Self::Page(_) => pwart::Canvas::new(Default::default()).finish(),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Scene(index) => scenes::ALL[*index].name,
            Self::Text(_) => "text",
            Self::Page(_) => "page",
        }
    }
}

struct Args {
    content: Content,
    png: Option<PathBuf>,
    cpu: bool,
    /// Colors outside of sRGB, in a window.
    wide: bool,
    backend: BackendName,
}

#[derive(Clone, Copy, PartialEq)]
enum BackendName {
    #[cfg(target_os = "macos")]
    Metal,
    Wgpu,
}

impl Default for BackendName {
    /// Metal where it exists.
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        return Self::Metal;
        #[cfg(not(target_os = "macos"))]
        return Self::Wgpu;
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        content: Content::Scene(0),
        png: None,
        cpu: false,
        wide: false,
        backend: BackendName::default(),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--png" => parsed.png = Some(args.next().ok_or("--png needs a path")?.into()),
            "--cpu" => parsed.cpu = true,
            "--wide" => parsed.wide = true,
            "--backend" => {
                parsed.backend = match args.next().as_deref() {
                    #[cfg(target_os = "macos")]
                    Some("metal") => BackendName::Metal,
                    Some("wgpu") => BackendName::Wgpu,
                    _ => return Err("--backend needs the name of a backend".into()),
                }
            }
            "--text" => {
                let text = args.next().ok_or("--text needs a text")?;
                parsed.content = Content::Text(system_text::Paragraph::new(&text));
            }
            "page" => {
                parsed.content = Content::Page(Box::new(scrolling::ScrollingPage::new(None)));
            }
            "--scroll-test" => {
                let seconds = args.next().and_then(|v| v.parse::<u32>().ok());
                let seconds = seconds.ok_or("--scroll-test needs a number of seconds")?;
                let length = Duration::from_secs(seconds.into());
                let page = scrolling::ScrollingPage::new(Some(length));
                parsed.content = Content::Page(Box::new(page));
            }
            name => {
                let index = scenes::ALL.iter().position(|scene| scene.name == name);
                let index = index.ok_or_else(|| format!("unknown scene: {name}"))?;
                parsed.content = Content::Scene(index);
            }
        }
    }
    if parsed.cpu && parsed.png.is_none() {
        return Err("--cpu only works with --png".into());
    }
    if parsed.png.is_some() && matches!(parsed.content, Content::Page(_)) {
        return Err("the page only works in a window".into());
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
    let result = run(args);
    if let Err(e) = result {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let Args {
        content,
        png,
        cpu,
        wide,
        backend,
    } = args;
    let Some(path) = png else {
        return match backend {
            #[cfg(target_os = "macos")]
            BackendName::Metal => window::run::<surface::metal::MetalSurface>(content, wide),
            BackendName::Wgpu => window::run::<surface::wgpu::WgpuSurface>(content, wide),
        };
    };
    let pixmap = match backend {
        _ if cpu => export::on_cpu(&content),
        #[cfg(target_os = "macos")]
        BackendName::Metal => export::on_gpu(&surface::metal::backend()?, &content)?,
        BackendName::Wgpu => export::on_gpu(&WgpuContext::headless()?.backend(), &content)?,
    };
    export::write(&pixmap, &path)
}
