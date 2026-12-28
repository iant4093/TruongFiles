//! Conversion queue boundary. Validate selection and output names on the worker.
//! Write a temporary sibling and publish only when all checks pass.
use crate::{
    commands::AppState,
    error::{blocking, AppError, ResultOf},
    jobs::{
        media::{self, MediaJob},
        Job, Progress,
    },
    tools::Tools,
    vfs::{
        local, ops,
        review::{output_review, Conflicts},
        ConflictPolicy, VfsUri,
    },
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tauri::{ipc::Channel, AppHandle, Manager, State};
use truongfiles_workbench::{
    self as workbench, data, documents, pdf,
    pictures::{self, extension},
    raw,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    sources: Vec<VfsUri>,
    dest: VfsUri,
    target_format: String,
    quality: u8,
    max_dimension: Option<u32>,
    name: Option<String>,
    conflict: ConflictPolicy,
    #[serde(default)]
    reviewed: Vec<String>,
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum Kind {
    Image,
    Media,
    Table,
    Html,
    Document,
    Photos,
}
fn invalid() -> AppError {
    AppError::Unsupported("Choose a compatible output for all selected files.".into())
}
pub(crate) fn error(e: workbench::Error) -> AppError {
    match e {
        workbench::Error::Cancelled => AppError::Cancelled("Cancelled.".into()),
        workbench::Error::Io(io) => io.into(),
        workbench::Error::Invalid(msg) => AppError::Unsupported(msg),
        workbench::Error::Image(_) => AppError::Unsupported(
            "Couldn’t decode or convert this image. Check its format and dimensions.".into(),
        ),
        workbench::Error::Parquet(_) => AppError::Unsupported(
            "Couldn’t process this Parquet table. Check its schema and compression.".into(),
        ),
        workbench::Error::Csv(_) => AppError::InvalidLocation(
            "Check the text encoding, quoted fields and number of columns.".into(),
        ),
        workbench::Error::Json(e) => AppError::InvalidLocation(format!(
            "Invalid JSON at line {}, column {}.",
            e.line(),
            e.column()
        )),
    }
}
pub(crate) fn picture(ext: &str) -> bool {
    raw::supported(ext)
        || matches!(
            ext,
            "png"
                | "jpeg"
                | "jpg"
                | "jfif"
                | "webp"
                | "bmp"
                | "tiff"
                | "tif"
                | "gif"
                | "ico"
                | "tga"
                | "pnm"
                | "ppm"
                | "pgm"
                | "qoi"
                | "avif"
                | "heic"
                | "heif"
        )
}
pub(crate) fn video(ext: &str) -> bool {
    matches!(
        ext,
        "mp4"
            | "mov"
            | "m4v"
            | "webm"
            | "avi"
            | "mkv"
            | "flv"
            | "3gp"
            | "wmv"
            | "mpg"
            | "mpeg"
            | "ts"
            | "mts"
            | "m2ts"
            | "gif"
    )
}
fn kind(src: &str, dst: &str) -> ResultOf<Kind> {
    match dst {
        "pdf" if matches!(src, "md" | "markdown" | "mdown") => Ok(Kind::Document),
        "html" if matches!(src, "md" | "markdown" | "mdown") => Ok(Kind::Html),
        "pdf" if picture(src) => Ok(Kind::Photos),
        "png" | "jpeg" | "webp" | "tiff" | "ico" | "avif" if picture(src) => Ok(Kind::Image),
        "csv" | "tsv" | "json" | "parquet"
            if matches!(src, "csv" | "tsv" | "json" | "jsonl" | "ndjson" | "parquet") =>
        {
            Ok(Kind::Table)
        }
        "mp4" | "mkv" | "mov" | "gif" | "discord" if video(src) => Ok(Kind::Media),
        "mp3" | "flac" | "wav"
            if video(src)
                || matches!(
                    src,
                    "mp3"
                        | "m4a"
                        | "aac"
                        | "flac"
                        | "ogg"
                        | "opus"
                        | "wav"
                        | "aiff"
                        | "aif"
                        | "wma"
                        | "ac3"
                ) =>
        {
            Ok(Kind::Media)
        }
        _ => Err(invalid()),
    }
}
fn suffix(target: &str) -> &str {
    match target {
        "jpeg" => "jpg",
        "discord" => "mp4",
        _ => target,
    }
}
fn select_name(req: &Request, path: &Path, directory: &Path) -> ResultOf<PathBuf> {
    let ext = suffix(&req.target_format);
    let name = if let Some(name) = &req.name {
        if extension(Path::new(name)) != ext {
            return Err(AppError::InvalidLocation(format!(
                "Use the .{ext} extension."
            )));
        }
        name.clone()
    } else {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?;
        if req.target_format == "discord" {
            format!("{stem} - Discord.mp4")
        } else {
            format!("{stem}.{ext}")
        }
    };
    local::safe_name(&name)?;
    Ok(directory.join(name))
}
struct Plan {
    total: u64,
    sizes: Vec<u64>,
    inputs: Vec<PathBuf>,
    revisions: Vec<ops::Stamp>,
    mode: Kind,
    targets: Vec<PathBuf>,
}

fn prepare(req: &Request, mut check: impl FnMut() -> ResultOf<()>) -> ResultOf<Plan> {
    if !(1..=100).contains(&req.quality)
        || req.max_dimension.is_some_and(|d| !(1..=32768).contains(&d))
        || req.sources.is_empty()
        || req.sources.len() > 10000
    {
        return Err(invalid());
    }
    let mut total = 0u64;
    let mut sizes = Vec::new();
    let mut inputs = Vec::new();
    let mut revisions = Vec::new();
    let mut mode = None;
    for uri in &req.sources {
        check()?;
        let file = local::native(uri)?;
        let meta = ops::regular(&file)?;
        let ty = kind(&extension(&file), &req.target_format)?;
        if !meta.is_file() || mode.is_some_and(|m| m != ty) {
            return Err(invalid());
        }
        mode = Some(ty);
        sizes.push(meta.len().max(1));
        total = total.saturating_add(meta.len().max(1));
        revisions.push(ops::Stamp::from(&meta));
        inputs.push(file);
    }
    let mode = mode.ok_or_else(invalid)?;
    let dir = local::native(&req.dest)?;
    if !ops::regular(&dir)?.is_dir() {
        return Err(invalid());
    }
    let outputs = if mode == Kind::Photos {
        1
    } else {
        inputs.len()
    };
    if outputs != 1 && req.name.is_some() {
        return Err(invalid());
    }
    let targets = inputs[..outputs]
        .iter()
        .map(|path| {
            check()?;
            select_name(req, path, &dir)
        })
        .collect::<ResultOf<Vec<_>>>()?;
    Ok(Plan {
        total,
        sizes,
        inputs,
        revisions,
        mode,
        targets,
    })
}

fn inspect(req: &Request, mut check: impl FnMut() -> ResultOf<()>) -> ResultOf<Conflicts> {
    let plan = prepare(req, &mut check)?;
    Ok(output_review(&plan.inputs, &plan.targets, check)?.0)
}

#[tauri::command]
pub async fn convert_conflicts(
    window: tauri::WebviewWindow,
    request: u64,
    plan: Request,
) -> ResultOf<Conflicts> {
    let cancel = window
        .state::<crate::browser::Listings>()
        .begin_paste(window.label(), request)?;
    blocking(move || {
        inspect(&plan, || {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled("Destination check cancelled.".into()));
            }
            Ok(())
        })
    })
    .await
}

fn output(req: &Request, tools: &Tools, job: &mut Job) -> ResultOf<String> {
    let Plan {
        total,
        sizes,
        inputs,
        revisions,
        mode,
        targets,
    } = prepare(req, || job.checkpoint())?;
    let outputs = targets.len();
    let reviewed = if matches!(req.conflict, ConflictPolicy::Overwrite) {
        let (report, stamps) = output_review(&inputs, &targets, || job.checkpoint())?;
        if report.reviewed != req.reviewed {
            return Err(AppError::Conflict(
                "The destination changed. Review replacements again before converting.".into(),
            ));
        }
        stamps
    } else {
        vec![None; outputs]
    };
    job.report(0, Some(total));
    let mut done = 0u64;
    let mut written = HashSet::new();
    for (i, requested) in targets.iter().enumerate() {
        job.checkpoint()?;
        let path = &inputs[i];
        let mut policy = req.conflict;
        if matches!(policy, ConflictPolicy::Overwrite)
            && reviewed[i].is_none()
            && ops::existing(requested)?.is_some()
        {
            if written.contains(&fs::canonicalize(requested)?) {
                policy = ConflictPolicy::AutoRename;
            } else {
                return Err(AppError::Conflict(format!(
                    "“{}” appeared during conversion. Review replacements again.",
                    ops::leaf(requested)?
                )));
            }
        }
        let Some(dest) = ops::destination(requested, policy, false)? else {
            done = done.saturating_add(sizes[i]);
            continue;
        };
        let mut stage = ops::staging(&dest)?;
        let cancel = job.cancel.clone();
        let target = req.target_format.as_str();
        match mode {
            Kind::Image => {
                if matches!(extension(path).as_str(), "heic" | "heif" | "avif") {
                    let bytes =
                        media::still(tools, path, req.max_dimension.unwrap_or(16384), &cancel)?;
                    let image = pictures::decode(&bytes).map_err(error)?;
                    pictures::encode(image, stage.as_file_mut(), target, req.quality)
                        .map_err(error)?;
                } else {
                    pictures::convert(
                        path,
                        stage.as_file_mut(),
                        target,
                        req.quality,
                        req.max_dimension,
                    )
                    .map_err(error)?;
                }
            }
            Kind::Media => {
                MediaJob {
                    tools,
                    input: path,
                    output: stage.path(),
                    format: target,
                    quality: req.quality,
                    edge: req.max_dimension,
                    cancel: &cancel,
                }
                .convert(|part| {
                    job.report(
                        done.saturating_add((part * sizes[i] as f64) as u64),
                        Some(total),
                    )
                })?;
            }
            Kind::Table => {
                data::convert(path, stage.as_file_mut(), target, || cancel.is_cancelled())
                    .map_err(error)?
            }
            Kind::Html | Kind::Document => {
                let source = documents::read(path).map_err(error)?;
                if mode == Kind::Html {
                    stage.write_all(documents::html(&source).as_bytes())?;
                } else {
                    let bytes =
                        pdf::markdown(&source, &tools.0.join("fonts"), || cancel.is_cancelled())
                            .map_err(error)?;
                    stage.write_all(&bytes)?;
                }
            }
            Kind::Photos => {
                let mut next = 0;
                let mut sum = 0u64;
                let mut resolved = Vec::with_capacity(inputs.len());
                let scratch = tempfile::tempdir()?;
                for (index, input) in inputs.iter().enumerate() {
                    job.checkpoint()?;
                    if matches!(extension(input).as_str(), "avif" | "heic" | "heif") {
                        let ready = scratch.path().join(format!("{index}.png"));
                        fs::write(
                            &ready,
                            media::still(
                                tools,
                                input,
                                req.max_dimension.unwrap_or(16384),
                                &cancel,
                            )?,
                        )?;
                        resolved.push(ready)
                    } else {
                        resolved.push(input.clone())
                    }
                }
                let bytes = pdf::photos(&resolved, req.quality, req.max_dimension, |count| {
                    if cancel.is_cancelled() {
                        return Err(workbench::Error::Cancelled);
                    }
                    while next < count {
                        sum = sum.saturating_add(sizes[next]);
                        next += 1;
                    }
                    job.report(sum, Some(total));
                    Ok(())
                })
                .map_err(error)?;
                stage.write_all(&bytes)?;
            }
        }
        job.checkpoint()?;
        let last = if mode == Kind::Photos {
            inputs.len()
        } else {
            i + 1
        };
        for j in i..last {
            if ops::stamp(&inputs[j])? != revisions[j] {
                return Err(AppError::Conflict(
                    "A source changed during conversion. Retry with the latest file.".into(),
                ));
            }
        }
        if stage.as_file().metadata()?.len() == 0 && mode != Kind::Table {
            return Err(invalid());
        }
        ops::commit(stage, &dest, reviewed[i].as_ref())?;
        written.insert(fs::canonicalize(&dest).unwrap_or(dest));
        done = if mode == Kind::Photos {
            total
        } else {
            done.saturating_add(sizes[i])
        };
        job.report(done, Some(total));
    }
    let count = written.len();
    if count == 1 && outputs == 1 {
        let file = written.iter().next().ok_or_else(invalid)?;
        return Ok(format!("Created {}", ops::leaf(file)?));
    }
    Ok(format!("{count} created · {} skipped", outputs - count))
}
#[tauri::command]
pub async fn job_convert(
    app: AppHandle,
    state: State<'_, AppState>,
    request: Request,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let tools = app.state::<Tools>().inner().clone();
    let label = super::Description::files(
        &format!("Convert to {}", request.target_format.to_uppercase()),
        &request.sources,
        Some(&request.dest),
        false,
    );
    state
        .jobs
        .start(app, label, false, on_progress, move |mut job| {
            blocking(move || output(&request, &tools, &mut job))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make(src: &Path, target: &str) -> Request {
        Request {
            sources: vec![local::uri(src).unwrap()],
            dest: local::uri(src.parent().unwrap()).unwrap(),
            target_format: target.into(),
            quality: 82,
            max_dimension: None,
            name: None,
            conflict: ConflictPolicy::AutoRename,
            reviewed: vec![],
        }
    }
    fn run(req: &Request) -> ResultOf<String> {
        output(req, &Tools::fixtures(), &mut Job::for_test())
    }
    #[test]
    fn convert_png_to_webp_and_ordered_photos_pdf() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("Trương 1.png");
        let img = pictures::decode(b"P6\n3 2\n255\n123456789abcdefghi").unwrap();
        pictures::encode(img, &mut fs::File::create(&photo).unwrap(), "png", 80).unwrap();
        let mut req = make(&photo, "webp");
        req.max_dimension = Some(2);
        run(&req).unwrap();
        let webp = photo.with_extension("webp");
        let converted = pictures::load(&webp).unwrap();
        assert_eq!((converted.width(), converted.height()), (2, 1));
        req.target_format = "pdf".into();
        req.sources.push(local::uri(&webp).unwrap());
        req.name = Some("Album.pdf".into());
        run(&req).unwrap();
        let pdf = fs::read(tmp.path().join("Album.pdf")).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 2"));
    }
    #[test]
    fn replacement_requires_the_reviewed_outputs_before_writing_any() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("a.csv");
        let second = tmp.path().join("b.csv");
        let source = "id,city\n1,Paris\n";
        fs::write(&first, source).unwrap();
        fs::write(&second, source).unwrap();
        let a = first.with_extension("json");
        let b = second.with_extension("json");
        fs::write(&a, "first").unwrap();
        let mut req = make(&first, "json");
        req.sources.push(local::uri(&second).unwrap());
        req.conflict = ConflictPolicy::Overwrite;
        assert!(matches!(run(&req), Err(AppError::Conflict(_))));
        let review = inspect(&req, || Ok(())).unwrap();
        assert_eq!(review.collisions, 1);
        req.reviewed = review.reviewed;
        fs::write(&b, "second").unwrap();
        assert!(matches!(run(&req), Err(AppError::Conflict(_))));
        assert_eq!(fs::read_to_string(&a).unwrap(), "first");
        req.reviewed = inspect(&req, || Ok(())).unwrap().reviewed;
        fs::write(&b, "updated").unwrap();
        assert!(matches!(run(&req), Err(AppError::Conflict(_))));
        assert_eq!(fs::read_to_string(&a).unwrap(), "first");
        assert_eq!(fs::read_to_string(&b).unwrap(), "updated");
        req.reviewed = inspect(&req, || Ok(())).unwrap().reviewed;
        run(&req).unwrap();
        let json = fs::read_to_string(a).unwrap();
        assert!(json.contains("Paris"));
        assert_eq!(fs::read_to_string(b).unwrap(), json);
        assert_eq!(fs::read_to_string(first).unwrap(), source);
        assert_eq!(fs::read_to_string(second).unwrap(), source);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
    }
    #[test]
    fn generated_outputs_with_matching_names_only_replace_once() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("report.csv");
        let second = tmp.path().join("report.tsv");
        let target = first.with_extension("json");
        fs::write(&first, "id,city\n1,Paris\n").unwrap();
        fs::write(&second, "id\tcity\n2\tTokyo\n").unwrap();
        fs::write(&target, "original").unwrap();
        let mut req = make(&first, "json");
        req.sources.push(local::uri(&second).unwrap());
        req.conflict = ConflictPolicy::Overwrite;
        let report = inspect(&req, || Ok(())).unwrap();
        assert_eq!((report.collisions, report.duplicates), (1, 1));
        req.reviewed = report.reviewed;
        run(&req).unwrap();
        assert!(fs::read_to_string(target).unwrap().contains("Paris"));
        assert!(fs::read_to_string(tmp.path().join("report (2).json"))
            .unwrap()
            .contains("Tokyo"));
        assert!(matches!(
            inspect(&req, || Err(AppError::Cancelled("Closed".into()))),
            Err(AppError::Cancelled(_))
        ));
    }
    #[test]
    fn convert_table_and_respect_skip_overwrite_and_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("input.csv");
        let csv = "id,city\n003,Paris\n004,Huế\n";
        fs::write(&file, csv).unwrap();
        let mut req = make(&file, "parquet");
        run(&req).unwrap();
        let parquet = file.with_extension("parquet");
        assert!(fs::read(&parquet).unwrap().starts_with(b"PAR1"));
        run(&make(&parquet, "json")).unwrap();
        let json = fs::read(file.with_extension("json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&json).unwrap()[1]["id"],
            "004"
        );
        req.target_format = "json".into();
        run(&req).unwrap();
        let direct = fs::read(tmp.path().join("input (2).json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&direct).unwrap(),
            serde_json::from_slice::<serde_json::Value>(&json).unwrap()
        );
        req.conflict = ConflictPolicy::Skip;
        assert!(run(&req).unwrap().contains("1 skipped"));
        req.conflict = ConflictPolicy::Overwrite;
        req.target_format = "csv".into();
        assert!(matches!(run(&req), Err(AppError::Conflict(_))));
        assert_eq!(fs::read_to_string(&file).unwrap(), csv);
        req.name = Some("../else.csv".into());
        assert!(run(&req).is_err());
        let mut job = Job::for_test();
        job.cancel.cancel();
        assert!(matches!(
            output(&req, &Tools::fixtures(), &mut job),
            Err(AppError::Cancelled(_))
        ));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
    }
    #[test]
    #[ignore = "requires the staged FFmpeg tools and fonts"]
    fn convert_discord_mp4_gif_audio_and_markdown() {
        let tmp = tempfile::tempdir().unwrap();
        let movie = tmp.path().join("silent clip.mp4");
        let tools = Tools::fixtures();
        let generated = tools
            .command("ffmpeg")
            .unwrap()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-filter_threads",
                "1",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x96:rate=8:duration=1",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo",
                "-shortest",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-threads",
                "1",
            ])
            .arg(&movie)
            .output()
            .unwrap();
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        for format in ["mp4", "gif", "discord", "mkv", "mov", "mp3", "flac", "wav"] {
            let mut req = make(&movie, format);
            let name = format!("converted-{format}.{}", suffix(format));
            req.name = Some(name.clone());
            req.max_dimension = Some(120);
            run(&req).unwrap_or_else(|e| panic!("{format}: {e:?}"));
            let dst = tmp.path().join(name);
            assert!(fs::metadata(&dst).unwrap().len() > 50);
            if format == "discord" {
                assert!(fs::metadata(&dst).unwrap().len() < 10_000_000)
            }
            if matches!(format, "gif" | "mp4" | "discord" | "mov" | "mkv") {
                let bytes = media::still(&tools, &dst, 128, &Job::for_test().cancel).unwrap();
                assert_eq!(pictures::decode(&bytes).unwrap().width(), 120);
            }
        }
        let text = tmp.path().join("example.md");
        fs::write(&text, "# Chào Trương\n\nA **document**.").unwrap();
        for format in ["html", "pdf"] {
            run(&make(&text, format)).unwrap();
        }
        assert!(fs::read(text.with_extension("pdf"))
            .unwrap()
            .starts_with(b"%PDF"));
        assert!(fs::read_to_string(text.with_extension("html"))
            .unwrap()
            .contains("<strong>document</strong>"));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 12);
    }
}
