//! Local conversions and archives. Publish the result only after the job succeeds.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::Installed;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Mp4,
    CompressedMp4,
    Mp3,
    Jpeg,
    CompressedJpeg,
}

impl Profile {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 | Self::CompressedMp4 => "mp4",
            Self::Mp3 => "mp3",
            Self::Jpeg | Self::CompressedJpeg => "jpg",
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn output_dir(destination: &Path, extension: &str) -> io::Result<tempfile::TempDir> {
    if !destination
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Err(invalid(
            "The output filename does not match the selected format.",
        ));
    }
    if destination.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The output file already exists.",
        ));
    }
    let parent = destination.parent().filter(|p| !p.as_os_str().is_empty());
    tempfile::tempdir_in(parent.unwrap_or_else(|| Path::new(".")))
}

fn publish(source: &Path, destination: &Path) -> io::Result<()> {
    tempfile::TempPath::try_from_path(source.to_path_buf())?
        .persist_noclobber(destination)
        .map_err(|error| error.error)
}

fn input_file(path: &Path) -> io::Result<PathBuf> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("Select a regular file."));
    }
    std::path::absolute(path)
}

pub(crate) fn ffmpeg_input(tool: &Installed, input: &Path) -> io::Result<Command> {
    media_input(&tool.exe, input, false)
}

pub(crate) fn media_input(exe: &Path, input: &Path, probe: bool) -> io::Result<Command> {
    let input = input_file(input)?;
    let mut cmd = Command::new(exe);
    if !probe {
        cmd.arg("-nostdin");
    }
    // Restrict input to standalone formats. A playlist can open other paths on its own.
    cmd.args([
        "-hide_banner", "-loglevel", "error", "-protocol_whitelist", "file",
        "-format_whitelist",
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,mpeg,mpegts,asf,mp3,aac,wav,flac,ogg,aiff,png_pipe,jpeg_pipe,webp_pipe,bmp_pipe,gif,gif_pipe,tiff_pipe",
    ]);
    let extension = input
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let image_format = match extension.to_ascii_lowercase().as_str() {
        "png" => Some("png_pipe"),
        "jpg" | "jpeg" => Some("jpeg_pipe"),
        "webp" => Some("webp_pipe"),
        "bmp" => Some("bmp_pipe"),
        "gif" => Some("gif"),
        "tif" | "tiff" => Some("tiff_pipe"),
        _ => None,
    };
    if let Some(format) = image_format {
        cmd.args(["-f", format]);
    }
    cmd.arg("-i").arg(input);
    Ok(cmd)
}

pub fn thumbnail(tool: &Installed, input: &Path) -> io::Result<Vec<u8>> {
    let mut cmd = ffmpeg_input(tool, input)?;
    cmd.args([
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-vf",
        "scale=144:96:force_original_aspect_ratio=decrease",
        "-c:v",
        "png",
        "-threads",
        "1",
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    crate::proc::output_limited(cmd, "ffmpeg", Duration::from_secs(10), 128 * 1024, || false)
        .map_err(io::Error::other)
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> io::Result<()> {
    if cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Local job cancelled.",
        ));
    }
    Ok(())
}

pub fn convert(
    tool: &Installed,
    input: &Path,
    profile: Profile,
    destination: &Path,
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    check_cancelled(&cancelled)?;
    let dir = output_dir(destination, profile.extension())?;
    let output = std::path::absolute(
        dir.path()
            .join("output")
            .with_extension(profile.extension()),
    )?;
    let mut cmd = ffmpeg_input(tool, input)?;
    match profile {
        Profile::Mp4 | Profile::CompressedMp4 => {
            cmd.args([
                "-map", "0:V:0", "-map", "0:a:0?", "-c:v", "mpeg4", "-pix_fmt", "yuv420p",
            ]);
            let (filter, quality, bitrate) = if profile == Profile::CompressedMp4 {
                (
                    "scale=w='min(iw,1280)':h='min(ih,720)':force_original_aspect_ratio=decrease:force_divisible_by=2",
                    "8",
                    "96k",
                )
            } else {
                ("pad=ceil(iw/2)*2:ceil(ih/2)*2", "3", "160k")
            };
            cmd.args([
                "-vf",
                filter,
                "-q:v",
                quality,
                "-c:a",
                "aac",
                "-b:a",
                bitrate,
                "-movflags",
                "+faststart",
            ]);
        }
        Profile::Mp3 => {
            cmd.args(["-map", "0:a:0", "-c:a", "libmp3lame", "-q:a", "2"]);
        }
        Profile::Jpeg | Profile::CompressedJpeg => {
            let quality = if profile == Profile::CompressedJpeg {
                "9"
            } else {
                "2"
            };
            cmd.args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-c:v",
                "mjpeg",
                "-q:v",
                quality,
                "-f",
                "image2",
                "-update",
                "1",
            ]);
        }
    }
    cmd.arg(&output);
    let result =
        crate::proc::output_limited(cmd, "ffmpeg", Duration::from_hours(12), 1024, &cancelled);
    check_cancelled(&cancelled)?;
    result.map_err(io::Error::other)?;
    if fs::metadata(&output)?.len() == 0 {
        return Err(invalid("FFmpeg produced an empty file."));
    }
    publish(&output, destination)
}

pub fn pack(
    inputs: &[PathBuf],
    destination: &Path,
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    check_cancelled(&cancelled)?;
    if inputs.is_empty() {
        return Err(invalid("Select at least one file."));
    }
    let dir = output_dir(destination, "zip")?;
    let output = dir.path().join("output.zip");
    let mut zip = zip::ZipWriter::new(File::create(&output)?);
    let mut names = HashSet::new();
    for input in inputs {
        let input = input_file(input)?;
        let mut file = File::open(&input)?;
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(file.metadata()?.len() >= u64::from(u32::MAX));
        zip.start_file(archive_name(&input, &mut names), options)?;
        loop {
            check_cancelled(&cancelled)?;
            if io::copy(&mut file.by_ref().take(1024 * 1024), &mut zip)? < 1024 * 1024 {
                break;
            }
        }
    }
    zip.finish()?.sync_all()?;
    check_cancelled(&cancelled)?;
    publish(&output, destination)
}

fn archive_name(path: &Path, used: &mut HashSet<String>) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = sdl_engine::naming::sanitize(&name);
    if used.insert(name.to_lowercase()) {
        return name;
    }
    let (stem, suffix) = name
        .rfind('.')
        .filter(|index| *index > 0)
        .map_or((name.as_str(), ""), |index| name.split_at(index));
    for index in 2.. {
        let candidate = format!("{stem} ({index}){suffix}");
        if used.insert(candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}
