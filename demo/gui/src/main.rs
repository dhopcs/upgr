//! Records scripted demos of the upgr window. Run it through demo/render-gui.sh,
//! which sets up the fake system first.
//!
//!   upgr-demo-gui <scene> [--out DIR] [--preset NAME] [--scale N] [--fps N]
//!   upgr-demo-gui --list

mod cursor;
mod director;
mod scenes;

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use egui::Vec2;
use egui_kittest::Harness;
use upgr::config::Config;
use upgr::engine::{Engine, Frontend};
use upgr::gui::{App, EngineFactory};

use crate::cursor::Cursor;
use crate::director::Director;

/// The upgr window with a demo pointer painted on top.
pub struct Demo {
    pub app: App,
    pub cursor: Cursor,
}

impl eframe::App for Demo {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.show(ui);
        self.cursor.paint(ui.ctx());
    }
}

struct Args {
    scene: String,
    out: PathBuf,
    preset: Option<String>,
    scale: f32,
    fps: f64,
    size: Vec2,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        scene: String::new(),
        out: PathBuf::from("demo/out/gui"),
        preset: None,
        scale: 2.0,
        fps: 30.0,
        size: Vec2::new(1280.0, 720.0),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--list" => {
                for (name, about, _) in scenes::ALL {
                    println!("{name:<16} {about}");
                }
                std::process::exit(0);
            }
            "--out" => args.out = value()?.into(),
            "--preset" => args.preset = Some(value()?),
            "--scale" => args.scale = value()?.parse()?,
            "--fps" => args.fps = value()?.parse()?,
            "--size" => {
                let v = value()?;
                let (w, h) = v.split_once('x').context("--size is WIDTHxHEIGHT")?;
                args.size = Vec2::new(w.parse()?, h.parse()?);
            }
            scene if !scene.starts_with('-') && args.scene.is_empty() => args.scene = scene.into(),
            other => bail!("unexpected argument {other}"),
        }
    }
    if args.scene.is_empty() {
        bail!("name a scene (see --list)");
    }
    Ok(args)
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let (_, _, scene) = scenes::ALL
        .iter()
        .find(|(name, _, _)| *name == args.scene)
        .with_context(|| format!("no scene named {} (see --list)", args.scene))?;

    // Work on a copy of the demo config, so scenes that save settings change nothing.
    let source = std::env::var_os("UPGR_CONFIG")
        .context("UPGR_CONFIG is not set: run through demo/render-gui.sh")?;
    let mut text = std::fs::read_to_string(&source)?;
    if let Some(preset) = &args.preset {
        text = text.replace("preset = \"midnight\"", &format!("preset = \"{preset}\""));
    }
    // Where a real install keeps it ($HOME is a scratch dir in the demo environment),
    // since the Settings page shows this path.
    let config_path = Config::default_path();
    std::fs::create_dir_all(config_path.parent().context("config path has a parent")?)?;
    std::fs::write(&config_path, &text)?;
    let config = Config::load(&config_path)?;

    std::fs::create_dir_all(&args.out)?;
    let suffix = args
        .preset
        .as_deref()
        .map(|p| format!("-{p}"))
        .unwrap_or_default();
    let stem = format!("{}{suffix}", args.scene);
    let video = args.out.join(format!("{stem}.mp4"));
    let stills = args.out.join(&stem);

    let factory: EngineFactory = Box::new(|config| Engine::detect(config, Frontend::Graphical));
    let harness = Harness::builder()
        .with_size(args.size)
        .with_pixels_per_point(args.scale)
        .with_step_dt(1.0 / args.fps as f32)
        .with_render_cursor(false)
        .wgpu()
        .build_eframe(move |cc| Demo {
            app: App::new(cc.egui_ctx.clone(), config, config_path, factory),
            cursor: Cursor::default(),
        });
    // The harness turns animations off for stable snapshots; a demo wants them.
    harness.ctx.all_styles_mut(|style| {
        style.animation_time = 1.0 / 12.0;
        style.scroll_animation = egui::style::ScrollAnimation::default();
    });

    let mut director = Director::new(harness, args.fps, &video, &stills);
    eprintln!("==> {} -> {}", args.scene, video.display());
    scene(&mut director)?;
    let secs = director.finish()?;
    eprintln!("    {secs:.1}s");
    Ok(())
}
