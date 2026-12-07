//! Drives the real upgr window offscreen, one video frame at a time.
//!
//! Every frame advances egui's clock by exactly 1/fps, is rendered with wgpu
//! and piped to ffmpeg. Wall-clock time is paced to match, so background work
//! (the fake package managers in demo/bin) takes as long on video as it would
//! for a person watching.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use image::RgbaImage;

use crate::Demo;
use crate::cursor::arc;

/// How a widget is found: by its accessible label.
#[derive(Debug, Clone, Copy)]
pub enum Find<'a> {
    /// The only widget with exactly this label.
    Label(&'a str),
    /// The first widget whose label contains this text.
    Contains(&'a str),
    /// The last widget with exactly this label, e.g. a dialog's confirm button.
    Last(&'a str),
    /// The widget with this label that lines up with the widget labelled exactly
    /// with the second text, e.g. a package row's button.
    InRow(&'a str, &'a str),
}

pub struct Director<'a> {
    pub h: Harness<'a, Demo>,
    fps: f64,
    frame: u64,
    started: Instant,
    ffmpeg: Option<(Child, ChildStdin)>,
    video: PathBuf,
    stills: PathBuf,
    last: Option<RgbaImage>,
}

impl<'a> Director<'a> {
    pub fn new(h: Harness<'a, Demo>, fps: f64, video: &Path, stills: &Path) -> Self {
        Self {
            h,
            fps,
            frame: 0,
            started: Instant::now(),
            ffmpeg: None,
            video: video.to_owned(),
            stills: stills.to_owned(),
            last: None,
        }
    }

    /// Seconds of video recorded so far.
    pub fn now(&self) -> f64 {
        self.frame as f64 / self.fps
    }

    /// Records one frame.
    pub fn frame(&mut self) -> Result<()> {
        let t = self.now();
        if let Some(wait) =
            (self.started + Duration::from_secs_f64(t)).checked_duration_since(Instant::now())
        {
            thread::sleep(wait);
        }
        self.h.input_mut().time = Some(t);
        self.h.step();
        let image = self
            .h
            .render()
            .map_err(|err| anyhow!("render failed: {err}"))?;
        let stdin = match &mut self.ffmpeg {
            Some((_, stdin)) => stdin,
            None => {
                let child = spawn_ffmpeg(&self.video, image.width(), image.height(), self.fps)?;
                self.ffmpeg.insert(child).1.by_ref()
            }
        };
        stdin
            .write_all(image.as_raw())
            .context("ffmpeg stopped accepting frames")?;
        self.last = Some(image);
        self.frame += 1;
        Ok(())
    }

    /// Lets the app run untouched for `secs`.
    pub fn hold(&mut self, secs: f64) -> Result<()> {
        for _ in 0..(secs * self.fps).round() as u64 {
            self.frame()?;
        }
        Ok(())
    }

    /// Runs frames until `done` holds, failing after `timeout` seconds.
    pub fn wait_until(
        &mut self,
        what: &str,
        timeout: f64,
        done: impl Fn(&Harness<'a, Demo>) -> bool,
    ) -> Result<()> {
        let deadline = self.now() + timeout;
        while !done(&self.h) {
            if self.now() > deadline {
                bail!("timed out waiting for {what}\n{}", self.tree());
            }
            self.frame()?;
        }
        Ok(())
    }

    /// Waits for a widget to appear.
    pub fn wait_for(&mut self, find: Find<'_>, timeout: f64) -> Result<()> {
        self.wait_until(&format!("{find:?}"), timeout, |h| locate(h, find).is_some())
    }

    /// Where a widget is right now, in points.
    pub fn rect(&self, find: Find<'_>) -> Result<Rect> {
        locate(&self.h, find).ok_or_else(|| anyhow!("no widget matches {find:?}\n{}", self.tree()))
    }

    /// Glides the pointer to `to`.
    pub fn move_to(&mut self, to: Pos2) -> Result<()> {
        let from = self.h.state().cursor.pos.unwrap_or(to);
        let distance = (to - from).length();
        let secs = (0.32 + distance as f64 / 1500.0).min(0.9);
        let frames = ((secs * self.fps).round() as u64).max(1);
        for i in 1..=frames {
            let p = arc(from, to, i as f32 / frames as f32);
            self.pointer(p);
            self.frame()?;
        }
        Ok(())
    }

    /// Glides to a widget, aiming slightly off-center the way people do.
    pub fn move_to_widget(&mut self, find: Find<'_>) -> Result<Pos2> {
        let rect = self.rect(find)?;
        let target = rect.center() + egui::vec2(rect.width().min(60.0) * 0.12, rect.height() * 0.1);
        self.move_to(target)?;
        Ok(target)
    }

    /// Clicks where the pointer is.
    pub fn click(&mut self) -> Result<()> {
        let pos = self.h.state().cursor.pos.context("the pointer is hidden")?;
        self.button(pos, true);
        let now = self.now();
        let cursor = &mut self.h.state_mut().cursor;
        cursor.pressed = true;
        cursor.ripples.push((pos, now));
        self.hold(0.09)?;
        self.button(pos, false);
        self.h.state_mut().cursor.pressed = false;
        self.hold(0.06)
    }

    /// Moves to a widget, pauses briefly, and clicks it.
    pub fn click_on(&mut self, find: Find<'_>) -> Result<()> {
        self.move_to_widget(find)?;
        self.hold(0.12)?;
        self.click()
    }

    /// Types text one character at a time.
    pub fn type_text(&mut self, text: &str, per_char: f64) -> Result<()> {
        for ch in text.chars() {
            self.h.input_mut().events.push(Event::Text(ch.to_string()));
            self.hold(per_char)?;
        }
        Ok(())
    }

    /// Presses and releases a key.
    pub fn key(&mut self, key: Key) -> Result<()> {
        for pressed in [true, false] {
            self.h.input_mut().events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            self.frame()?;
        }
        Ok(())
    }

    /// Saves the latest frame as `<scene>-<name>.png`.
    pub fn still(&mut self, name: &str) -> Result<()> {
        if self.last.is_none() {
            self.frame()?;
        }
        let image = self.last.as_ref().context("no frame yet")?;
        let path = self.stills.with_file_name(format!(
            "{}-{name}.png",
            self.stills
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("still")
        ));
        image
            .save(&path)
            .with_context(|| format!("saving {}", path.display()))?;
        eprintln!("    still: {}", path.display());
        Ok(())
    }

    /// Places the pointer without animating.
    pub fn place_pointer(&mut self, pos: Pos2) {
        self.pointer(pos);
    }

    /// Finishes the video.
    pub fn finish(mut self) -> Result<f64> {
        let secs = self.now();
        if let Some((mut child, stdin)) = self.ffmpeg.take() {
            drop(stdin);
            let status = child.wait()?;
            if !status.success() {
                bail!("ffmpeg failed with {status}");
            }
        }
        Ok(secs)
    }

    /// Every labelled widget on screen, for writing scenes.
    pub fn tree(&self) -> String {
        let dump = format!("{:#?}", self.h.root());
        let mut out = Vec::new();
        let mut role = "";
        for line in dump.lines().map(str::trim) {
            if let Some(r) = line.strip_prefix("role: ") {
                role = r.trim_end_matches(',');
            } else if let Some(label) = line.strip_prefix("label: ") {
                out.push(format!("  {role:<14} {}", label.trim_end_matches(',')));
            }
        }
        out.join("\n")
    }

    fn pointer(&mut self, pos: Pos2) {
        self.h.state_mut().cursor.pos = Some(pos);
        self.h.input_mut().events.push(Event::PointerMoved(pos));
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.h.input_mut().events.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

fn locate(h: &Harness<'_, Demo>, find: Find<'_>) -> Option<Rect> {
    let node = match find {
        Find::Label(label) => h.query_all_by_label(label).next(),
        Find::Contains(text) => h.query_all_by_label_contains(text).next(),
        Find::Last(label) => h.query_all_by_label(label).last(),
        Find::InRow(label, row) => {
            let y = h.query_all_by_label(row).next()?.rect().center().y;
            h.query_all_by_label(label).min_by(|a, b| {
                (a.rect().center().y - y)
                    .abs()
                    .total_cmp(&(b.rect().center().y - y).abs())
            })
        }
    }?;
    let rect = node.rect();
    rect.is_positive().then_some(rect)
}

fn spawn_ffmpeg(path: &Path, width: u32, height: u32, fps: f64) -> Result<(Child, ChildStdin)> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
        ])
        .args([
            "-s",
            &format!("{width}x{height}"),
            "-r",
            &fps.to_string(),
            "-i",
            "-",
        ])
        .args([
            "-c:v", "libx264", "-preset", "slow", "-crf", "16", "-pix_fmt", "yuv420p",
        ])
        .args(["-movflags", "+faststart"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .context("could not start ffmpeg")?;
    let stdin = child.stdin.take().context("ffmpeg has no stdin")?;
    Ok((child, stdin))
}

/// A point inside the window, as fractions of its size.
pub fn at(h: &Harness<'_, Demo>, x: f32, y: f32) -> Pos2 {
    let size = h.ctx.content_rect().size();
    pos2(size.x * x, size.y * y)
}
