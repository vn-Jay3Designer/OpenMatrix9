// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Render commands that make many pictures: Batch Render, Animation Builder, Movie Maker.
//!
//! Each has the same named settings in its window and on the command line (`Name=Value …`), so a
//! client without a window runs them too. Files already there are never written over.
use super::{Options, V, camera, film::Film, trace::Model};
use crate::{session::Controller, viewport_capture};
use eframe::egui;
use om9_core::{Error, Result, transaction::Cancellation};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tool {
    Batch,
    Animation,
    Movie,
}

/// A setting: its name, its value at the start and what it may be (nothing: any text).
type Field = (&'static str, &'static str, &'static [&'static str]);
const FORMATS: &[&str] = &["png", "jpg", "bmp"];
const QUALITY: &[&str] = &["Studio", "Draft"];

impl Tool {
    pub const ALL: [Self; 3] = [Self::Batch, Self::Animation, Self::Movie];
    pub fn feature(self) -> &'static str {
        match self {
            Self::Batch => "BuilderBatchRender",
            Self::Animation => "BuilderAnimationBuilder",
            Self::Movie => "MatrixMovieMaker",
        }
    }
    pub fn of(feature: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.feature() == feature)
    }
    /// The names Matrix takes on the command line.
    pub fn named(s: &str) -> Option<Self> {
        Self::ALL.into_iter().zip(["gvBatchRender", "gvAnimationBuilder", "gvMovieMaker"])
            .find(|(_, name)| name.eq_ignore_ascii_case(s)).map(|(tool, _)| tool)
    }
    fn title(self) -> &'static str {
        match self {
            Self::Batch => "Batch Render",
            Self::Animation => "Animation Builder",
            Self::Movie => "Matrix Movie Maker",
        }
    }
    pub fn usage(self) -> &'static str {
        match self {
            Self::Batch => "send: BuilderBatchRender Folder=<folder> [Name=Render Size=800x800 Format=png|jpg|bmp Metals=White,Gold,Rose Layers=Metal 01:Gold,White;Metal 02:Rose Views=Perspective,Looking Down|All Quality=Studio|Draft]; one picture for every mix of metal and view",
            Self::Animation => "send: BuilderAnimationBuilder Folder=<folder> [Name=Animation Size=800x800 Format=png|jpg|bmp Metal=White|Gold|Rose Path=Circle|Curve Direction=Clockwise|CounterClockwise Angle=20 Frames=60 FPS=30 Output=Movie|Images|Both Quality=Studio|Draft]; Path=Curve moves the camera along the selected curve",
            Self::Movie => "send: MatrixMovieMaker Folder=<folder with the pictures> [Movie=<new .avi file> Size=800x800 FPS=30 Compression=1 (best) to 10 Order=Forward|Reverse FadeIn=0 FadeOut=0 (seconds) FadeColor=000000 Watermark=<picture> Position=LowerRight|LowerLeft WatermarkSize=Small|Medium|Large Transparency=50]",
        }
    }
    fn fields(self) -> &'static [Field] {
        match self {
            Self::Batch => &[
                ("Folder", "", &[]),
                ("Name", "Render", &[]),
                ("Size", "800x800", &[]),
                ("Format", "png", FORMATS),
                ("Metals", "White", &[]),
                ("Layers", "", &[]),
                ("Views", "Perspective", &[]),
                ("Quality", "Studio", QUALITY),
            ],
            Self::Animation => &[
                ("Folder", "", &[]),
                ("Name", "Animation", &[]),
                ("Size", "800x800", &[]),
                ("Format", "png", FORMATS),
                ("Metal", "White", &["White", "Gold", "Rose"]),
                ("Path", "Circle", &["Circle", "Curve"]),
                ("Direction", "Clockwise", &["Clockwise", "CounterClockwise"]),
                ("Angle", "20", &[]),
                ("Frames", "60", &[]),
                ("FPS", "30", &[]),
                ("Output", "Movie", &["Movie", "Images", "Both"]),
                ("Quality", "Studio", QUALITY),
            ],
            Self::Movie => &[
                ("Folder", "", &[]),
                ("Movie", "", &[]),
                ("Size", "", &[]),
                ("FPS", "30", &[]),
                ("Compression", "2", &["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"]),
                ("Order", "Forward", &["Forward", "Reverse"]),
                ("FadeIn", "0", &[]),
                ("FadeOut", "0", &[]),
                ("FadeColor", "000000", &[]),
                ("Watermark", "", &[]),
                ("Position", "LowerRight", &["LowerRight", "LowerLeft"]),
                ("WatermarkSize", "Small", &["Small", "Medium", "Large"]),
                ("Transparency", "50", &[]),
            ],
        }
    }
}

/// The values of a tool's settings, in the order of its fields.
#[derive(Clone)]
struct Settings {
    tool: Tool,
    values: Vec<String>,
}

fn bad(text: String) -> Error {
    Error::Io(text)
}

impl Settings {
    fn new(tool: Tool) -> Self {
        Self { tool, values: tool.fields().iter().map(|f| f.1.to_owned()).collect() }
    }
    fn set(&mut self, name: &str, value: &str) -> Result<()> {
        let fields = self.tool.fields();
        let at = fields.iter().position(|f| f.0.eq_ignore_ascii_case(name)).ok_or_else(|| {
            bad(format!("{name} is not a setting here; use {}", fields.iter().map(|f| f.0).collect::<Vec<_>>().join(", ")))
        })?;
        let value = value.trim().trim_matches('"');
        self.values[at] = if fields[at].2.is_empty() {
            value.to_owned()
        } else {
            fields[at].2.iter().find(|c| c.eq_ignore_ascii_case(value))
                .ok_or_else(|| bad(format!("{} is one of {}", fields[at].0, fields[at].2.join(", "))))?
                .to_string()
        };
        Ok(())
    }
    /// `Name=Value` pairs; a value runs on to the next name, so it may have spaces.
    fn read(&mut self, text: &str) -> Result<()> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        for word in text.split(' ') {
            let name = word.split_once('=').filter(|(name, _)| !name.is_empty() && name.chars().all(char::is_alphanumeric));
            match (name, pairs.last_mut()) {
                (Some((name, value)), _) => pairs.push((name.to_owned(), value.to_owned())),
                (None, Some((_, value))) => { value.push(' '); value.push_str(word); }
                (None, None) if word.is_empty() => {}
                (None, None) => return Err(bad(format!("give settings as Name=Value; {}", self.tool.usage()))),
            }
        }
        pairs.iter().try_for_each(|(name, value)| self.set(name, value))
    }
    fn get(&self, name: &str) -> &str {
        self.tool.fields().iter().position(|f| f.0 == name).map_or("", |at| &self.values[at])
    }
    fn number(&self, name: &str, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
        self.get(name).trim().parse::<f64>().ok().filter(|v| range.contains(v))
            .ok_or_else(|| bad(format!("{name} is a number from {} to {}", range.start(), range.end())))
    }
    fn folder(&self) -> Result<PathBuf> {
        let folder = PathBuf::from(self.get("Folder"));
        if folder.as_os_str().is_empty() { return Err(bad(format!("choose a folder; {}", self.tool.usage()))); }
        if !folder.is_dir() { return Err(bad(format!("there is no folder {}", folder.display()))); }
        Ok(folder)
    }
    fn size(&self) -> Result<[u32; 2]> {
        let text = self.get("Size").to_ascii_lowercase();
        let (w, h) = text.split_once(['x', ',']).unwrap_or((&text, &text));
        let side = |s: &str| s.trim().parse::<u32>().ok().filter(|v| (64..=4096).contains(v));
        match (side(w), side(h)) {
            (Some(w), Some(h)) => Ok([w, h]),
            _ => Err(bad("Size is width x height in pixels, 64 to 4096, such as 800x800".into())),
        }
    }
    fn options(&self) -> Result<Options> {
        Ok(Options { size: self.size()?, draft: self.get("Quality") == "Draft", ..Default::default() })
    }
}

fn metal(name: &str) -> Result<V> {
    match name.trim().to_ascii_lowercase().as_str() {
        "white" => Ok(V::splat(0.96)),
        "gold" | "yellow" => Ok(V::new(1., 0.69, 0.24)),
        "rose" => Ok(V::new(1., 0.55, 0.41)),
        other => Err(bad(format!("no metal \"{other}\"; use White, Gold or Rose"))),
    }
}

fn list(text: &str, by: char) -> impl Iterator<Item = &str> {
    text.split(by).map(str::trim).filter(|s| !s.is_empty())
}

fn free(path: PathBuf) -> Result<PathBuf> {
    if path.try_exists().map_err(|e| Error::Io(e.to_string()))? {
        return Err(bad(format!("{} is there already; choose another Name or Folder", path.display())));
    }
    Ok(path)
}

/// Work that needs the document no more: done here or on a worker.
type Task = Box<dyn FnOnce(&Cancellation, &AtomicUsize) -> Result<String> + Send>;

fn batch(c: &Controller, s: &Settings) -> Result<(usize, Task)> {
    let (folder, base) = (s.folder()?, s.options()?);
    let mut model = Model::capture(c)?;
    // The metals of each group of layers; the first group is every layer without its own list.
    let names = |text: &str| -> Result<Vec<(String, V)>> {
        let out = list(text, ',').map(|n| Ok((n.to_owned(), metal(n)?))).collect::<Result<Vec<_>>>()?;
        if out.is_empty() { Err(bad("Metals needs at least one of White, Gold, Rose".into())) } else { Ok(out) }
    };
    let mut groups = vec![(None, names(s.get("Metals"))?)];
    for entry in list(s.get("Layers"), ';') {
        let (layer, metals) = entry.rsplit_once(':').ok_or_else(|| bad("Layers is written as Metal 01:Gold,White;Metal 02:Rose".into()))?;
        let at = model.layers.iter().position(|l| l.eq_ignore_ascii_case(layer.trim())).ok_or_else(|| {
            bad(format!("no visible object on layer \"{}\"; layers here: {}", layer.trim(), model.layers.join(", ")))
        })?;
        groups.push((Some(at), names(metals)?));
    }
    let mut mixes = vec![(String::new(), base)];
    for (layer, metals) in &groups {
        mixes = mixes.iter().flat_map(|(name, options)| metals.iter().map(move |(metal, color)| {
            let mut options = options.clone();
            match layer {
                None => options.metal = *color,
                Some(at) => {
                    options.layer_metals.resize(options.layer_metals.len().max(at + 1), None);
                    options.layer_metals[*at] = Some(*color);
                }
            }
            (format!("{name}-{metal}"), options)
        })).collect();
        if mixes.len() > 500 { return Err(Error::Budget("batch pictures")); }
    }
    let cameras = c.view_cameras();
    let wanted = s.get("Views");
    let mut views = Vec::new();
    for name in list(if wanted.eq_ignore_ascii_case("all") { "" } else { wanted }, ',') {
        views.push(cameras.iter().find(|v| v.0.eq_ignore_ascii_case(name)).ok_or_else(|| {
            bad(format!("no view \"{name}\"; views here: {}", cameras.iter().map(|v| v.0).collect::<Vec<_>>().join(", ")))
        })?);
    }
    if views.is_empty() { views = cameras.iter().collect(); }
    let mut work = Vec::new();
    for (name, options) in &mixes {
        for (title, view, _) in &views {
            let mut options = options.clone();
            options.views[0] = camera(view);
            let file = format!("{}{name}-{}.{}", s.get("Name"), title.replace(' ', ""), s.get("Format"));
            work.push((free(folder.join(file))?, options));
        }
    }
    if work.len() > 500 { return Err(Error::Budget("batch pictures")); }
    Ok((work.len(), Box::new(move |cancel, done| {
        model.prepare()?;
        for (path, options) in &work {
            viewport_capture::save(path, options.size, model.image(options, cancel)?, false, cancel)?;
            done.fetch_add(1, Ordering::Relaxed);
        }
        Ok(format!("{} picture(s) in {}", work.len(), folder.display()))
    })))
}

/// Points spread evenly over the length of the one selected curve.
fn camera_path(c: &Controller, count: usize) -> Result<Vec<V>> {
    use om9_core::geometry::Geometry;
    let mut curves = c.selected_ordered().into_iter().filter_map(|id| c.document().entities.get(&id))
        .filter_map(|e| match &e.geometry { Geometry::Curve(curve) => Some((curve, e.placement)), _ => None });
    let (Some((curve, placement)), None) = (curves.next(), curves.next()) else {
        return Err(bad("Path=Curve: select one curve for the camera first".into()));
    };
    let points = om9_core::surface_kernel::sample_curve(curve, 1000, &om9_core::budget::Limits::default())?.into_iter()
        .map(|p| placement.point(p).map(V::from_array)).collect::<Result<Vec<_>>>()?;
    let mut length = vec![0.0];
    for pair in points.windows(2) { length.push(length[length.len() - 1] + pair[0].distance(pair[1])); }
    let whole = length[length.len() - 1];
    if whole <= 0.0 { return Err(Error::Invalid("camera curve has no length")); }
    // A closed path comes round to the first picture again: leave that one out.
    let closed = points[0].distance(points[points.len() - 1]) < 1e-6 * whole;
    let steps = if closed { count } else { count - 1 };
    Ok((0..count).map(|k| {
        let at = whole * k as f64 / steps as f64;
        let i = length.partition_point(|l| *l < at).clamp(1, length.len() - 1);
        let span = length[i] - length[i - 1];
        points[i - 1].lerp(points[i], if span > 0.0 { (at - length[i - 1]) / span } else { 0.0 })
    }).collect())
}

fn animation(c: &Controller, s: &Settings) -> Result<(usize, Task)> {
    let (folder, mut options) = (s.folder()?, s.options()?);
    options.metal = metal(s.get("Metal"))?;
    let count = s.number("Frames", 2.0..=3600.0)? as usize;
    let fps = s.number("FPS", 1.0..=120.0)? as u32;
    let angle = s.number("Angle", -85.0..=85.0)?.to_radians();
    let turn = if s.get("Direction") == "Clockwise" { 1.0 } else { -1.0 };
    let path = if s.get("Path") == "Curve" { Some(camera_path(c, count)?) } else { None };
    let start = c.view_cameras().iter().find(|v| v.0 == "Perspective").map_or(0.0, |v| {
        let front = camera(&v.1).0;
        (-front.y).atan2(-front.x)
    });
    let (images, movie) = (s.get("Output") != "Movie", s.get("Output") != "Images");
    let film = if movie { Some(free(folder.join(format!("{}.avi", s.get("Name"))))?) } else { None };
    let mut files = Vec::new();
    if images {
        for k in 0..count { files.push(free(folder.join(format!("{}{:04}.{}", s.get("Name"), k + 1, s.get("Format"))))?); }
    }
    let mut model = Model::capture(c)?;
    Ok((count, Box::new(move |cancel, done| {
        model.prepare()?;
        let center = model.center();
        // Each picture: the way it looks, and how much nearer or farther than the mean it is.
        let shots: Vec<(V, f64)> = match &path {
            Some(points) => {
                let far: Vec<f64> = points.iter().map(|p| p.distance(center)).collect();
                let mean = far.iter().sum::<f64>() / far.len() as f64;
                if far.iter().any(|d| *d < 1e-3 * mean.max(1e-9)) {
                    return Err(bad("the camera curve runs through the middle of the model".into()));
                }
                points.iter().zip(&far).map(|(p, d)| ((center - *p).normalize(), d / mean)).collect()
            }
            None => (0..count).map(|k| {
                let (sin, cos) = (start + turn * std::f64::consts::TAU * k as f64 / count as f64).sin_cos();
                (-V::new(angle.cos() * cos, angle.cos() * sin, angle.sin()), 1.0)
            }).collect(),
        };
        let view = |front: V| (front, if front.cross(V::Z).length() < 1e-3 { V::Y } else { V::Z });
        let reach = shots.iter().step_by((count / 60).max(1)).map(|shot| { let (f, u) = view(shot.0); model.reach(f, u) })
            .fold([0.0_f64; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])]);
        let mut film = film.as_ref().map(|path| Film::create(path, options.size, fps, 2)).transpose()?;
        for (k, (front, zoom)) in shots.into_iter().enumerate() {
            let mut options = options.clone();
            options.views[0] = view(front);
            options.reach = Some(reach.map(|r| r * zoom));
            let pixels = model.image(&options, cancel)?;
            if let Some(film) = &mut film {
                let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                film.add(&rgb)?;
            }
            if let Some(path) = files.get(k) { viewport_capture::save(path, options.size, pixels, false, cancel)?; }
            done.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(film) = film { film.finish()?; }
        Ok(format!("{count} frame(s), {:.1} s, in {}", count as f64 / f64::from(fps), folder.display()))
    })))
}

/// The pictures of a folder; numbers in their names count as numbers (2 before 10).
fn pictures(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| Error::Io(e.to_string()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "bmp"].iter().any(|k| k.eq_ignore_ascii_case(e))))
        .collect();
    found.sort_by_cached_key(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let mut key: Vec<(u64, String)> = Vec::new();
        for ch in name.chars() {
            if let Some(d) = ch.to_digit(10) {
                match key.last_mut() {
                    Some((n, text)) if text.is_empty() => *n = n.saturating_mul(10).saturating_add(u64::from(d)),
                    _ => key.push((u64::from(d), String::new())),
                }
            } else {
                match key.last_mut() {
                    Some((_, text)) if !text.is_empty() => text.push(ch),
                    _ => key.push((0, ch.to_string())),
                }
            }
        }
        key
    });
    Ok(found)
}

fn open(path: &Path) -> Result<image::DynamicImage> {
    image::open(path).map_err(|e| bad(format!("{}: {e}", path.display())))
}

fn movie(s: &Settings) -> Result<(usize, Task)> {
    let folder = s.folder()?;
    let mut files = pictures(&folder)?;
    let mark = Some(s.get("Watermark")).filter(|w| !w.is_empty()).map(PathBuf::from);
    if let Some(mark) = &mark { files.retain(|f| f != mark); }
    if files.is_empty() { return Err(bad(format!("no PNG, JPG or BMP pictures in {}", folder.display()))); }
    if s.get("Order") == "Reverse" { files.reverse(); }
    let target = match s.get("Movie") {
        "" => folder.join("Movie.avi"),
        name => folder.join(name).with_extension("avi"),
    };
    let target = free(target)?;
    let fps = s.number("FPS", 1.0..=120.0)? as u32;
    let compression = s.number("Compression", 1.0..=10.0)? as u32;
    let fade = [s.number("FadeIn", 0.0..=60.0)?, s.number("FadeOut", 0.0..=60.0)?].map(|t| t * f64::from(fps));
    let color = Some(s.get("FadeColor")).filter(|c| c.len() == 6).and_then(|c| u32::from_str_radix(c, 16).ok())
        .ok_or_else(|| bad("FadeColor is six hex digits such as 000000 or FFFFFF".into()))?;
    let color = [(color >> 16) as u8, (color >> 8) as u8, color as u8].map(f64::from);
    let size = if s.get("Size").is_empty() {
        let first = image::image_dimensions(&files[0]).map_err(|e| Error::Io(e.to_string()))?;
        [first.0, first.1]
    } else {
        s.size()?
    };
    let left = s.get("Position") == "LowerLeft";
    let share = match s.get("WatermarkSize") { "Small" => 0.12, "Medium" => 0.2, _ => 0.33 };
    let strength = 1.0 - s.number("Transparency", 0.0..=100.0)? / 100.0;
    Ok((files.len(), Box::new(move |cancel, done| {
        let [w, h] = size;
        let mark = mark.map(|path| open(&path)).transpose()?.map(|picture| {
            let side = ((f64::from(w.min(h)) * share) as u32).max(8);
            picture.resize(side * 2, side, image::imageops::FilterType::Triangle).to_rgba8()
        });
        let mut film = Film::create(&target, size, fps, compression)?;
        let count = files.len();
        for (k, path) in files.iter().enumerate() {
            if cancel.is_canceled() { return Err(Error::Canceled); }
            let mut picture = open(path)?;
            if [picture.width(), picture.height()] != size {
                // The whole picture, in the middle of the film's frame.
                let fitted = picture.resize(w, h, image::imageops::FilterType::Triangle).to_rgb8();
                let mut frame = image::RgbImage::from_pixel(w, h, *fitted.get_pixel(0, 0));
                image::imageops::overlay(&mut frame, &fitted, i64::from((w - fitted.width()) / 2), i64::from((h - fitted.height()) / 2));
                picture = frame.into();
            }
            let mut rgb = picture.into_rgb8();
            if let Some(mark) = &mark {
                let edge = w.min(h) / 40;
                let x0 = if left { edge } else { w.saturating_sub(mark.width() + edge) };
                let y0 = h.saturating_sub(mark.height() + edge);
                for (x, y, p) in mark.enumerate_pixels() {
                    if x0 + x >= w || y0 + y >= h { continue; }
                    let a = f64::from(p[3]) / 255.0 * strength;
                    let under = rgb.get_pixel_mut(x0 + x, y0 + y);
                    for i in 0..3 { under[i] = (f64::from(under[i]) * (1.0 - a) + f64::from(p[i]) * a).round() as u8; }
                }
            }
            let shown = |left: usize, frames: f64| if frames < 1.0 { 1.0 } else { (left as f64 / frames).min(1.0) };
            let light = shown(k, fade[0]).min(shown(count - 1 - k, fade[1]));
            if light < 1.0 {
                for p in rgb.pixels_mut() {
                    for i in 0..3 { p[i] = (f64::from(p[i]) * light + color[i] * (1.0 - light)).round() as u8; }
                }
            }
            film.add(&rgb)?;
            done.fetch_add(1, Ordering::Relaxed);
        }
        film.finish()?;
        Ok(format!("{} ({count} pictures, {:.1} s)", target.display(), count as f64 / f64::from(fps)))
    })))
}

struct Work {
    rx: mpsc::Receiver<Result<String>>,
    cancel: Cancellation,
    done: Arc<AtomicUsize>,
    total: usize,
}
impl Drop for Work {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub(super) struct Dialog {
    open: Option<Settings>,
    work: Option<Work>,
    status: String,
    pick: bool,
}

impl Controller {
    fn sequence_task(&self, settings: &Settings) -> Result<(usize, Task)> {
        match settings.tool {
            Tool::Batch => batch(self, settings),
            Tool::Animation => animation(self, settings),
            Tool::Movie => movie(settings),
        }
    }
    pub(super) fn start_sequence(&mut self, tool: Tool, args: &str) -> Result<()> {
        if self.offline.sequence.work.is_some() { return Err(Error::Busy); }
        let mut settings = Settings::new(tool);
        if args.trim().is_empty() {
            self.offline.sequence.status.clear();
            self.offline.sequence.open = Some(settings);
            return Ok(());
        }
        settings.read(args)?;
        let (_, task) = self.sequence_task(&settings)?;
        self.offline.sequence.status = task(&Cancellation::default(), &AtomicUsize::new(0))?;
        Ok(())
    }
    fn run_sequence(&mut self, settings: &Settings) -> Result<()> {
        let (total, task) = self.sequence_task(settings)?;
        let (tx, rx) = mpsc::channel();
        let (cancel, done) = (Cancellation::default(), Arc::new(AtomicUsize::new(0)));
        let (token, counter) = (cancel.clone(), done.clone());
        std::thread::Builder::new().name("om9-sequence".into())
            .spawn(move || { let _ = tx.send(task(&token, &counter)); })
            .map_err(|e| Error::Io(e.to_string()))?;
        self.offline.sequence.work = Some(Work { rx, cancel, done, total });
        Ok(())
    }
    /// The folder dialog asked for by the window of one of these tools.
    pub(super) fn sequence_picker(&mut self, frame: &eframe::Frame) {
        if !std::mem::take(&mut self.offline.sequence.pick) { return; }
        match crate::native_picker::pick_project_folder(frame) {
            Ok(Some(path)) => {
                if let Some(settings) = &mut self.offline.sequence.open {
                    settings.values[0] = path.display().to_string();
                }
            }
            Ok(None) => {}
            Err(e) => self.offline.sequence.status = e.to_string(),
        }
    }
}

pub(super) fn show(c: &mut Controller, ctx: &egui::Context) {
    let d = &mut c.offline.sequence;
    let Some(mut settings) = d.open.take() else { return };
    if let Some(work) = &d.work {
        match work.rx.try_recv() {
            Ok(result) => {
                d.status = result.unwrap_or_else(|e| e.to_string());
                d.work = None;
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(_) => {
                d.status = "Render worker stopped".into();
                d.work = None;
            }
        }
    }
    let (mut open, mut start) = (true, false);
    crate::ui::theme::editor_window(ctx, settings.tool.feature(), settings.tool.title())
        .open(&mut open)
        .vscroll(true)
        .show(ctx, |ui| {
            ui.add_enabled_ui(d.work.is_none(), |ui| {
                egui::Grid::new("om9-sequence-settings").num_columns(2).show(ui, |ui| {
                    for ((name, _, choices), value) in settings.tool.fields().iter().zip(&mut settings.values) {
                        ui.label(*name);
                        if choices.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(value).desired_width(260.0));
                                if *name == "Folder" && ui.button("…").clicked() { d.pick = true; }
                            });
                        } else {
                            egui::ComboBox::from_id_salt(*name).selected_text(value.as_str()).show_ui(ui, |ui| {
                                for choice in *choices { ui.selectable_value(value, choice.to_string(), *choice); }
                            });
                        }
                        ui.end_row();
                    }
                });
            });
            ui.horizontal(|ui| match &d.work {
                Some(work) => {
                    let done = work.done.load(Ordering::Relaxed);
                    ui.add(egui::ProgressBar::new(done as f32 / work.total.max(1) as f32).desired_width(260.0).text(format!("{done} / {}", work.total)));
                    if ui.button("Cancel").clicked() { d.work = None; d.status = "Canceled".into(); }
                }
                None => start = ui.button(if settings.tool == Tool::Movie { "Create" } else { "Render" }).clicked(),
            });
            if !d.status.is_empty() { ui.label(&d.status); }
        });
    if start {
        d.status.clear();
        if let Err(e) = c.run_sequence(&settings) { c.offline.sequence.status = e.to_string(); }
    }
    if open { c.offline.sequence.open = Some(settings); } else { c.offline.sequence.work = None; }
}
