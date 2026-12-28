//! Offline, local-file-only FFmpeg jobs. A job owns every temporary
//! output, including two-pass analysis logs, until validation succeeds.
use crate::{
    error::{AppError, ResultOf},
    tools::{self, Tools},
};
use serde::Deserialize;
use std::{path::Path, process::Command};
use tokio_util::sync::CancellationToken;

const INPUTS:&str="mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,flv,asf,ogg,flac,mp3,wav,aiff,aac,ac3,eac3,gif,apng,image2,image2pipe,jpeg_pipe,png_pipe,webp_pipe,bmp_pipe,heif,avif,ivf,m4v,h264,hevc,opus";
const LIMIT: u64 = 10_000_000;

fn bad() -> AppError {
    AppError::Unsupported(
        "FFmpeg couldn’t process this file. Check the source format and available disk space."
            .into(),
    )
}
fn too_long() -> AppError {
    AppError::Unsupported("This clip can’t fit under 10 MB at a usable bitrate. Trim the original or use regular MP4.".into())
}
fn execute(
    cmd: Command,
    cancel: &CancellationToken,
    output: impl FnMut(&[u8]) -> ResultOf<()>,
) -> ResultOf<()> {
    tools::stream(cmd, None, cancel, output).map_err(|err| match err {
        AppError::Cancelled(_) => err,
        _ => bad(),
    })
}
fn source(cmd: &mut Command, input: &Path) {
    cmd.args([
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        INPUTS,
        "-threads",
        "2",
        "-i",
    ])
    .arg(input);
}
#[derive(Deserialize)]
struct Info {
    streams: Vec<Stream>,
    format: Format,
}
#[derive(Deserialize)]
struct Stream {
    codec_type: String,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    channels: Option<u32>,
    profile: Option<String>,
    level: Option<i32>,
    disposition: Option<Disposition>,
}
#[derive(Deserialize)]
struct Disposition {
    attached_pic: Option<u8>,
}
#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
}
struct Media {
    duration: f64,
    video: bool,
    audio: bool,
    copy_edge: Option<u32>,
}

fn compatible_edge(video: &Stream, audio: Option<&Stream>) -> Option<u32> {
    let (width, height) = (video.width?, video.height?);
    let edge = width.max(height);
    (video.codec_name.as_deref() == Some("h264")
        && matches!(
            video.profile.as_deref(),
            Some("Baseline" | "Constrained Baseline" | "Main" | "High")
        )
        && matches!(video.level, Some(1..=42))
        && video.pix_fmt.as_deref() == Some("yuv420p")
        && width.min(height) > 0
        && edge <= 1920
        && audio.is_none_or(|stream| {
            stream.codec_name.as_deref() == Some("aac")
                && stream.profile.as_deref() == Some("LC")
                && matches!(stream.channels, Some(1..=2))
        }))
    .then_some(edge)
}
fn probe(tools: &Tools, path: &Path, cancel: &CancellationToken) -> ResultOf<Media> {
    let mut cmd = tools.command("ffprobe")?;
    cmd.args([
        "-v",
        "error",
        "-of",
        "json",
        "-show_entries",
        "format=duration:stream=codec_type,codec_name,pix_fmt,width,height,channels,profile,level:stream_disposition=attached_pic",
    ]);
    source(&mut cmd, path);
    let mut output = Vec::new();
    execute(cmd, cancel, |bytes| {
        if output.len() + bytes.len() > 512 * 1024 {
            return Err(bad());
        }
        output.extend_from_slice(bytes);
        Ok(())
    })?;
    let info: Info = serde_json::from_slice(&output).map_err(|_| bad())?;
    let duration = info
        .format
        .duration
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.)
        .unwrap_or(0.);
    let video = info.streams.iter().find(|s| {
        s.codec_type == "video"
            && s.disposition
                .as_ref()
                .is_none_or(|d| d.attached_pic != Some(1))
    });
    let audio = info.streams.iter().find(|s| s.codec_type == "audio");
    Ok(Media {
        duration,
        video: video.is_some(),
        audio: audio.is_some(),
        copy_edge: video.and_then(|stream| compatible_edge(stream, audio)),
    })
}
fn encoder(tools: &Tools, input: &Path) -> ResultOf<Command> {
    let mut cmd = tools.command("ffmpeg")?;
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-y",
        "-nostats",
        "-progress",
        "pipe:1",
        "-filter_threads",
        "2",
        "-filter_complex_threads",
        "2",
    ]);
    source(&mut cmd, input);
    cmd.args([
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-threads",
        "2",
        "-sn",
        "-dn",
    ]);
    Ok(cmd)
}
fn scale(edge: u32) -> String {
    let size = edge.clamp(2, 32768);
    format!("scale=w='min(iw,{size})':h='min(ih,{size})':force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos,setsar=1")
}
fn run(
    cmd: Command,
    duration: f64,
    cancel: &CancellationToken,
    mut tick: impl FnMut(f64),
) -> ResultOf<()> {
    let mut line = Vec::new();
    execute(cmd, cancel, |bytes| {
        for &byte in bytes {
            if byte == b'\n' {
                if let Some(us) = std::str::from_utf8(&line)
                    .ok()
                    .and_then(|s| s.trim().strip_prefix("out_time_us="))
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    if duration > 0.0 {
                        tick((us / 1_000_000. / duration).clamp(0., 1.));
                    }
                }
                line.clear();
            } else if line.len() < 2048 {
                line.push(byte);
            }
        }
        Ok(())
    })
}

pub(crate) struct MediaJob<'a> {
    pub tools: &'a Tools,
    pub input: &'a Path,
    pub output: &'a Path,
    pub format: &'a str,
    pub quality: u8,
    pub edge: Option<u32>,
    pub cancel: &'a CancellationToken,
}
impl MediaJob<'_> {
    pub(crate) fn convert(&self, mut progress: impl FnMut(f64)) -> ResultOf<()> {
        let info = probe(self.tools, self.input, self.cancel)?;
        if matches!(self.format, "mp3" | "wav" | "flac") {
            if !info.audio {
                return Err(AppError::Unsupported(
                    "The source has no audio track.".into(),
                ));
            }
            let mut cmd = encoder(self.tools, self.input)?;
            cmd.args(["-vn", "-map", "0:a:0"]);
            match self.format {
                "mp3" => {
                    let kbps = match self.quality {
                        0..=40 => 96,
                        41..=60 => 128,
                        61..=80 => 192,
                        81..=94 => 256,
                        _ => 320,
                    };
                    cmd.args(["-c:a", "libmp3lame", "-b:a", &format!("{kbps}k")]);
                }
                "flac" => {
                    cmd.args(["-c:a", "flac", "-compression_level", "5"]);
                }
                _ => {
                    cmd.args(["-c:a", "pcm_s16le"]);
                }
            }
            cmd.args(["-f", self.format]).arg(self.output);
            run(cmd, info.duration, self.cancel, &mut progress)?;
        } else if !info.video {
            return Err(AppError::Unsupported(
                "The source has no video track.".into(),
            ));
        } else if self.format == "gif" {
            let mut cmd = encoder(self.tools, self.input)?;
            let size = self.edge.unwrap_or(720).min(1600);
            let filters=format!("[0:V:0]fps=15,{},split[p][s];[p]palettegen=stats_mode=single[pal];[s][pal]paletteuse=new=1:dither=sierra2_4a[out]",scale(size));
            cmd.args([
                "-an",
                "-filter_complex",
                &filters,
                "-map",
                "[out]",
                "-loop",
                "0",
                "-f",
                "gif",
            ])
            .arg(self.output);
            run(cmd, info.duration, self.cancel, &mut progress)?;
        } else if self.format == "discord" {
            self.discord(&info, &mut progress)?;
        } else {
            self.video(&info, None, &mut progress)?;
        }
        let size = std::fs::metadata(self.output)?.len();
        if size == 0 {
            return Err(bad());
        }
        if self.format == "discord" && size >= LIMIT {
            return Err(too_long());
        }
        Ok(())
    }

    fn discord(&self, info: &Media, mut progress: impl FnMut(f64)) -> ResultOf<()> {
        // A small compatible clip already meets the preset's target. Rewrap
        // only the intended tracks, still stripping container metadata and
        // checking the actual MP4 size. Keep the normal encode as a fallback.
        if info
            .copy_edge
            .is_some_and(|edge| self.edge.is_none_or(|max| edge <= max))
            && std::fs::metadata(self.input)?.len() < LIMIT
        {
            let mut cmd = encoder(self.tools, self.input)?;
            cmd.args([
                "-map",
                "0:V:0",
                "-map",
                "0:a:0?",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ])
            .arg(self.output);
            match run(cmd, info.duration, self.cancel, &mut progress) {
                Ok(()) if (1..LIMIT).contains(&std::fs::metadata(self.output)?.len()) => {
                    return Ok(())
                }
                Err(e @ AppError::Cancelled(_)) => return Err(e),
                _ => {}
            }
        }
        if info.duration <= 0. {
            return Err(too_long());
        }
        let total = (9_300_000. * 8. / info.duration / 1000.).floor() as u32;
        let sound = if !info.audio {
            0
        } else if total > 600 {
            96
        } else if total > 200 {
            64
        } else {
            32
        };
        let mut kbps = total.saturating_sub(sound).min(10_000);
        for _ in 0..3 {
            if kbps < 42 {
                return Err(too_long());
            }
            self.video(info, Some((kbps, sound)), &mut progress)?;
            let size = std::fs::metadata(self.output)?.len();
            if size < LIMIT {
                return Ok(());
            }
            kbps = (f64::from(kbps) * 8_900_000. / size as f64) as u32;
        }
        Err(too_long())
    }

    fn video(
        &self,
        info: &Media,
        rates: Option<(u32, u32)>,
        mut progress: impl FnMut(f64),
    ) -> ResultOf<()> {
        let format = match self.format {
            "mp4" | "discord" => "mp4",
            "mkv" => "matroska",
            "mov" => "mov",
            _ => return Err(bad()),
        };
        let max = rates.map_or(32768, |(kbps, _)| match kbps {
            0..=149 => 320,
            150..=399 => 480,
            400..=749 => 640,
            750..=1299 => 854,
            1300..=2699 => 1280,
            _ => 1920,
        });
        let filter = scale(self.edge.unwrap_or(max).min(max));
        let passes = if cfg!(windows) && rates.is_some() {
            2
        } else {
            1
        };
        let scratch = tempfile::tempdir()?;
        for pass in 1..=passes {
            let mut cmd = encoder(self.tools, self.input)?;
            cmd.args(["-map", "0:V:0", "-vf", &filter, "-pix_fmt", "yuv420p"]);
            #[cfg(target_os = "macos")]
            {
                let bitrate = rates.map_or(800 + u32::from(self.quality).pow(2), |(v, _)| v);
                cmd.args([
                    "-c:v",
                    "h264_videotoolbox",
                    "-allow_sw",
                    "1",
                    "-b:v",
                    &format!("{bitrate}k"),
                ]);
            }
            #[cfg(not(target_os = "macos"))]
            {
                cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-threads:v", "2"]);
                if let Some((kbps, _)) = rates {
                    cmd.args(["-b:v", &format!("{kbps}k")]);
                } else {
                    let crf = 38 - u32::from(self.quality) * 23 / 100;
                    cmd.args(["-crf", &crf.to_string()]);
                }
            }
            if passes > 1 {
                cmd.args(["-pass", &pass.to_string(), "-passlogfile"])
                    .arg(scratch.path().join("video-pass"));
            }
            if pass != passes {
                cmd.args(["-an", "-f", "null", "-"]);
            } else {
                let bitrate = rates.map_or(160, |(_, a)| a);
                if info.audio {
                    cmd.args([
                        "-map",
                        "0:a:0?",
                        "-c:a",
                        "aac",
                        "-b:a",
                        &format!("{bitrate}k"),
                    ]);
                    if rates.is_some() {
                        cmd.args(["-ac", if bitrate <= 32 { "1" } else { "2" }]);
                    }
                } else {
                    cmd.arg("-an");
                }
                if format != "matroska" {
                    cmd.args(["-movflags", "+faststart"]);
                }
                cmd.args(["-f", format]).arg(self.output);
            }
            run(cmd, info.duration, self.cancel, |p| {
                progress((f64::from(pass - 1) + p) / f64::from(passes))
            })?;
        }
        Ok(())
    }
}

/// Extract exactly one frame, never a remote URL or a playlist. The helper
/// also supplies stills for formats the platform WebView cannot decode.
pub(crate) fn still(
    tools: &Tools,
    input: &Path,
    edge: u32,
    cancel: &CancellationToken,
) -> ResultOf<Vec<u8>> {
    let mut cmd = tools.command("ffmpeg")?;
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-filter_threads",
        "1",
    ]);
    source(&mut cmd, input);
    cmd.args([
        "-map",
        "0:v:0",
        "-an",
        "-frames:v",
        "1",
        "-vf",
        &scale(edge),
        "-threads",
        "1",
        "-f",
        "image2pipe",
        "-vcodec",
        "png",
        "pipe:1",
    ]);
    let mut out = Vec::new();
    execute(cmd, cancel, |bytes| {
        if out.len() + bytes.len() > 96 * 1024 * 1024 {
            return Err(bad());
        }
        out.extend_from_slice(bytes);
        Ok(())
    })?;
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_streams_require_standard_video_and_optional_stereo_aac() {
        let mut video:Stream=serde_json::from_str(r#"{"codec_type":"video","codec_name":"h264","profile":"Main","level":41,"width":1280,"height":720,"pix_fmt":"yuv420p"}"#).unwrap();
        let mut audio: Stream = serde_json::from_str(
            r#"{"codec_type":"audio","codec_name":"aac","profile":"LC","channels":2}"#,
        )
        .unwrap();
        assert_eq!(compatible_edge(&video, None), Some(1280));
        assert_eq!(compatible_edge(&video, Some(&audio)), Some(1280));
        audio.channels = Some(6);
        assert_eq!(compatible_edge(&video, Some(&audio)), None);
        video.pix_fmt = Some("yuv444p".into());
        assert_eq!(compatible_edge(&video, None), None);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the staged Windows FFmpeg build"]
    fn small_discord_clips_preserve_packets_unless_resizing() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("Silent pattern.mp4");
        let output = temp.path().join("out.mp4");
        let tools = Tools::fixtures();
        assert!(tools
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
                "testsrc2=size=480x270:rate=24:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-threads",
                "1",
                "-metadata",
                "title=test clip"
            ])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let packet_hashes = |file: &Path| {
            let result = tools
                .command("ffprobe")
                .unwrap()
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "packet=data_hash",
                    "-show_data_hash",
                    "sha256",
                    "-of",
                    "csv=p=0",
                ])
                .arg(file)
                .output()
                .unwrap();
            assert!(result.status.success() && result.stdout.len() >= 64 * 24);
            result.stdout
        };
        let cancel = CancellationToken::new();
        let mut job = MediaJob {
            tools: &tools,
            input: &source,
            output: &output,
            format: "discord",
            quality: 85,
            edge: None,
            cancel: &cancel,
        };
        job.convert(|_| {}).unwrap();
        assert!(std::fs::metadata(&output).unwrap().len() < LIMIT);
        let original = packet_hashes(&source);
        assert_eq!(original, packet_hashes(&output));
        eprintln!(
            "Discord copy: {} input bytes, {} output bytes, identical video packets",
            std::fs::metadata(&source).unwrap().len(),
            std::fs::metadata(&output).unwrap().len()
        );
        job.edge = Some(240);
        job.convert(|_| {}).unwrap();
        assert_ne!(original, packet_hashes(&output));
        assert_eq!(
            probe(&tools, &output, &cancel).unwrap().copy_edge,
            Some(240)
        );
    }
}
