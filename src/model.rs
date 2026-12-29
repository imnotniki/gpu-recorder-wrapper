use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const MAX_DIMENSION: u32 = 16_384;

    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err("Rectangle width and height must be greater than zero.".to_owned());
        }
        if self.width > Self::MAX_DIMENSION || self.height > Self::MAX_DIMENSION {
            return Err(format!(
                "Rectangle is too large (maximum {0}x{0}).",
                Self::MAX_DIMENSION
            ));
        }
        Ok(())
    }

    /// The syntax accepted by gpu-screen-recorder's `-w` option.
    pub fn gsr_arg(&self) -> String {
        format!("{}x{}+{}+{}", self.width, self.height, self.x, self.y)
    }

    /// Parses slurp's `%wx%h+%x+%y` output, including negative offsets.
    pub fn parse_gsr(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let invalid = || {
            format!("Invalid rectangle '{text}': expected WxH+X+Y (for example 1280x720+100+50).")
        };

        let (width, rest) = text.split_once('x').ok_or_else(invalid)?;
        let (height, rest) = rest.split_once('+').ok_or_else(invalid)?;
        let (x, y) = rest.split_once('+').ok_or_else(invalid)?;

        let width: u32 = width.parse().map_err(|_| invalid())?;
        let height: u32 = height.parse().map_err(|_| invalid())?;
        let x: i32 = x.parse().map_err(|_| invalid())?;
        let y: i32 = y.parse().map_err(|_| invalid())?;

        let rect = Self {
            x,
            y,
            width,
            height,
        };
        if width == 0 || height == 0 {
            return Err("Rectangle width and height must be greater than zero.".to_owned());
        }
        Ok(rect)
    }

    pub fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    pub fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    pub fn contains(&self, inner: &Rect) -> bool {
        inner.x as i64 >= self.x as i64
            && inner.y as i64 >= self.y as i64
            && inner.right() <= self.right()
            && inner.bottom() <= self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    Region,
    Window,
}

impl CaptureMode {
    pub const ALL: [Self; 2] = [Self::Region, Self::Window];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Region => "Rectangle",
            Self::Window => "Niri window",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Mp4,
    Mkv,
    Webm,
    Flv,
}

impl Container {
    pub const ALL: [Self; 4] = [Self::Mp4, Self::Mkv, Self::Webm, Self::Flv];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
            Self::Flv => "flv",
        }
    }

    pub const fn cli_name(self) -> &'static str {
        self.extension()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Webm => "WebM",
            Self::Flv => "FLV",
        }
    }

    pub const fn default_codec(self) -> Codec {
        match self {
            Self::Webm => Codec::Vp9,
            _ => Codec::H264,
        }
    }

    pub const fn codecs(self) -> &'static [Codec] {
        match self {
            Self::Mp4 => &[Codec::H264, Codec::Hevc, Codec::Av1],
            Self::Mkv => &[Codec::H264, Codec::Hevc, Codec::Av1, Codec::Vp8, Codec::Vp9],
            Self::Webm => &[Codec::Av1, Codec::Vp8, Codec::Vp9],
            Self::Flv => &[Codec::H264],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    Vp8,
    Vp9,
}

impl Codec {
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
            Self::Vp8 => "vp8",
            Self::Vp9 => "vp9",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "H.265 / HEVC",
            Self::Av1 => "AV1",
            Self::Vp8 => "VP8",
            Self::Vp9 => "VP9",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Medium,
    High,
    VeryHigh,
    Ultra,
}

impl Quality {
    pub const ALL: [Self; 4] = [Self::Medium, Self::High, Self::VeryHigh, Self::Ultra];

    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::Medium => "medium",
            Self::High => "high",
            Self::VeryHigh => "very_high",
            Self::Ultra => "ultra",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Medium => "Medium",
            Self::High => "High",
            Self::VeryHigh => "Very high",
            Self::Ultra => "Ultra",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRateMode {
    Variable,
    Constant,
}

impl FrameRateMode {
    pub const ALL: [Self; 2] = [Self::Variable, Self::Constant];

    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::Variable => "vfr",
            Self::Constant => "cfr",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Variable => "Variable (VFR)",
            Self::Constant => "Constant (CFR)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: CaptureMode,
    pub region: Rect,
    pub selected_window: Option<u64>,
    pub container: Container,
    pub codec: Codec,
    pub fps: u32,
    pub quality: Quality,
    pub frame_rate_mode: FrameRateMode,
    pub record_cursor: bool,
    pub audio_desktop: bool,
    pub audio_microphone: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: CaptureMode::Region,
            region: Rect::new(100, 100, 1280, 720),
            selected_window: None,
            container: Container::Mp4,
            codec: Codec::H264,
            fps: 60,
            quality: Quality::VeryHigh,
            frame_rate_mode: FrameRateMode::Variable,
            record_cursor: true,
            audio_desktop: false,
            audio_microphone: false,
        }
    }
}

impl Settings {
    pub const MIN_FPS: u32 = 1;
    pub const MAX_FPS: u32 = 240;

    pub fn normalize(&mut self) {
        self.fps = self.fps.clamp(Self::MIN_FPS, Self::MAX_FPS);
        if !self.container.codecs().contains(&self.codec) {
            self.codec = self.container.default_codec();
        }
    }

    pub fn set_container(&mut self, container: Container) {
        if self.container != container {
            self.container = container;
            self.normalize();
        }
    }

    pub fn audio_sources(&self) -> Vec<&'static str> {
        let mut sources = Vec::new();
        if self.audio_desktop {
            sources.push("default_output");
        }
        if self.audio_microphone {
            sources.push("default_input");
        }
        sources
    }

    pub fn recorder_args(&self, region: &Rect, destination: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "-w".into(),
            region.gsr_arg().into(),
            "-c".into(),
            self.container.cli_name().into(),
            "-k".into(),
            self.codec.cli_name().into(),
            "-f".into(),
            self.fps.to_string().into(),
            "-q".into(),
            self.quality.cli_name().into(),
            "-fm".into(),
            self.frame_rate_mode.cli_name().into(),
            "-cursor".into(),
            if self.record_cursor { "yes" } else { "no" }.into(),
        ];

        for source in self.audio_sources() {
            args.push("-a".into());
            args.push(source.into());
        }

        args.push("-o".into());
        args.push(destination.as_os_str().to_owned());
        args
    }
}

pub fn is_known_video_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "mkv" | "webm" | "flv" | "mov" | "m4v" | "avi" | "ts"
    )
}

/// Updates a destination's video extension after a container change.
///
/// Paths without an extension get one. Custom, non-video extensions are left
/// untouched, and directory-like paths are ignored.
pub fn sync_extension(destination: &str, extension: &str) -> String {
    let trimmed = destination.trim_end();
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return destination.to_owned();
    }

    let path = Path::new(trimmed);
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if is_known_video_extension(ext) => {
            let dot = trimmed
                .rfind('.')
                .expect("a path with an extension always has a dot");
            format!("{}.{extension}", &trimmed[..dot])
        }
        Some(_) => destination.to_owned(),
        None => format!("{trimmed}.{extension}"),
    }
}

pub fn ensure_extension(path: &Path, extension: &str) -> PathBuf {
    if path.extension().is_some() {
        return path.to_owned();
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".");
    name.push(extension);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_formats_like_gpu_screen_recorder() {
        assert_eq!(Rect::new(100, 50, 1280, 720).gsr_arg(), "1280x720+100+50");
        assert_eq!(Rect::new(-100, 0, 800, 600).gsr_arg(), "800x600+-100+0");
        assert_eq!(Rect::new(0, -50, 800, 600).gsr_arg(), "800x600+0+-50");
    }

    #[test]
    fn rect_parses_slurp_output() {
        assert_eq!(
            Rect::parse_gsr("1280x720+100+50\n").unwrap(),
            Rect::new(100, 50, 1280, 720)
        );
        assert_eq!(
            Rect::parse_gsr("800x600+-1920+0").unwrap(),
            Rect::new(-1920, 0, 800, 600)
        );
        assert_eq!(
            Rect::parse_gsr(" 640x360+0+-50 ").unwrap(),
            Rect::new(0, -50, 640, 360)
        );
    }

    #[test]
    fn rect_rejects_garbage_and_zero_sizes() {
        assert!(Rect::parse_gsr("").is_err());
        assert!(Rect::parse_gsr("1280x720").is_err());
        assert!(Rect::parse_gsr("hello").is_err());
        assert!(Rect::parse_gsr("0x720+0+0").is_err());
        assert!(Rect::parse_gsr("1280x720+0+0+9").is_err());
        assert!(Rect::parse_gsr("-10x720+0+0").is_err());
        assert!(Rect::new(0, 0, 0, 10).validate().is_err());
        assert!(Rect::new(0, 0, 1280, 720).validate().is_ok());
    }

    #[test]
    fn rect_roundtrip_preserves_negative_offsets() {
        let rect = Rect::new(-1920, -30, 1280, 720);
        assert_eq!(Rect::parse_gsr(&rect.gsr_arg()).unwrap(), rect);
    }

    #[test]
    fn rect_containment() {
        let output = Rect::new(0, 0, 3440, 1440);
        assert!(output.contains(&Rect::new(0, 0, 3440, 1440)));
        assert!(output.contains(&Rect::new(56, 66, 1693, 953)));
        assert!(!output.contains(&Rect::new(3000, 100, 500, 500)));
        assert!(!output.contains(&Rect::new(-1, 0, 10, 10)));

        let left = Rect::new(-1920, 0, 1920, 1080);
        assert!(left.contains(&Rect::new(-100, 20, 100, 100)));
        assert!(!left.contains(&Rect::new(0, 20, 100, 100)));
    }

    #[test]
    fn container_codec_compatibility_is_enforced() {
        let mut settings = Settings::default();
        assert_eq!(settings.codec, Codec::H264);

        settings.set_container(Container::Webm);
        assert!(Container::Webm.codecs().contains(&settings.codec));
        assert_eq!(settings.codec, Codec::Vp9);

        settings.codec = Codec::Av1;
        settings.set_container(Container::Flv);
        assert_eq!(settings.codec, Codec::H264);

        settings.fps = 0;
        settings.normalize();
        assert_eq!(settings.fps, Settings::MIN_FPS);
        settings.fps = 9999;
        settings.normalize();
        assert_eq!(settings.fps, Settings::MAX_FPS);
    }

    #[test]
    fn recorder_args_cover_requested_settings() {
        let mut settings = Settings {
            container: Container::Mkv,
            codec: Codec::Hevc,
            fps: 144,
            quality: Quality::Ultra,
            frame_rate_mode: FrameRateMode::Constant,
            record_cursor: false,
            audio_desktop: true,
            audio_microphone: true,
            ..Settings::default()
        };
        settings.normalize();
        let region = Rect::new(-10, 20, 1920, 1080);
        let dest = Path::new("/tmp/out.mkv");

        let args: Vec<String> = settings
            .recorder_args(&region, dest)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();

        assert_eq!(
            args,
            vec![
                "-w",
                "1920x1080+-10+20",
                "-c",
                "mkv",
                "-k",
                "hevc",
                "-f",
                "144",
                "-q",
                "ultra",
                "-fm",
                "cfr",
                "-cursor",
                "no",
                "-a",
                "default_output",
                "-a",
                "default_input",
                "-o",
                "/tmp/out.mkv",
            ]
        );
    }

    #[test]
    fn recorder_args_omit_audio_by_default() {
        let settings = Settings::default();
        let args = settings.recorder_args(&Rect::new(0, 0, 640, 360), Path::new("clip.mp4"));
        assert!(!args.iter().any(|arg| arg == "-a"));
        assert!(args.iter().any(|arg| arg == "-o"));
    }

    #[test]
    fn container_change_syncs_video_extension() {
        assert_eq!(
            sync_extension("~/Videos/gpuscreen-2026-01-01_12-00-00.mp4", "mkv"),
            "~/Videos/gpuscreen-2026-01-01_12-00-00.mkv"
        );
        assert_eq!(sync_extension("recording", "webm"), "recording.webm");
        assert_eq!(sync_extension("recording.final", "webm"), "recording.final");
        assert_eq!(sync_extension("~/Videos/", "webm"), "~/Videos/");
        assert_eq!(sync_extension("", "webm"), "");
        assert_eq!(sync_extension("archive.mov", "mp4"), "archive.mp4");
    }

    #[test]
    fn ensure_extension_only_adds_when_missing() {
        assert_eq!(
            ensure_extension(Path::new("/tmp/clip"), "mp4"),
            PathBuf::from("/tmp/clip.mp4")
        );
        assert_eq!(
            ensure_extension(Path::new("/tmp/clip.webm"), "mp4"),
            PathBuf::from("/tmp/clip.webm")
        );
    }

    #[test]
    fn settings_roundtrip_and_missing_fields_use_defaults() {
        let mut settings = Settings {
            mode: CaptureMode::Window,
            selected_window: Some(42),
            audio_microphone: true,
            ..Settings::default()
        };
        settings.set_container(Container::Webm);
        let json = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, settings);

        let partial: Settings = serde_json::from_str(r#"{"fps": 30}"#).unwrap();
        assert_eq!(partial.fps, 30);
        assert_eq!(partial.container, Container::Mp4);
        assert_eq!(partial.mode, CaptureMode::Region);
    }
}
