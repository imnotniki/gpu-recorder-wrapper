use crate::model::{Container, Settings};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return home_dir();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(input)
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("gpuscreen");
        }
    }
    home_dir().join(".config").join("gpuscreen")
}

pub fn load_settings() -> Option<Settings> {
    load_settings_from(&config_dir())
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    save_settings_to(&config_dir(), settings)
}

fn load_settings_from(config_dir: &Path) -> Option<Settings> {
    let path = config_dir.join("settings.json");
    let contents = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Settings>(&contents) {
        Ok(mut settings) => {
            settings.normalize();
            Some(settings)
        }
        Err(err) => {
            eprintln!("Ignoring invalid settings file: {err}");
            None
        }
    }
}

pub(crate) fn save_settings_to(config_dir: &Path, settings: &Settings) -> Result<(), String> {
    fs::create_dir_all(config_dir)
        .map_err(|err| format!("Could not create {}: {err}", config_dir.display()))?;

    let json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("Could not serialize settings: {err}"))?;
    let path = config_dir.join("settings.json");
    let tmp_path = config_dir.join("settings.json.tmp");
    fs::write(&tmp_path, json).map_err(|err| format!("Could not write settings: {err}"))?;
    fs::rename(&tmp_path, &path).map_err(|err| format!("Could not save settings: {err}"))
}

pub fn default_destination(container: Container) -> String {
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
    let directory = home_dir().join("Videos");
    let extension = container.extension();

    let mut candidate = directory.join(format!("gpuscreen-{stamp}.{extension}"));
    let mut suffix = 2;
    while candidate.exists() {
        candidate = directory.join(format!("gpuscreen-{stamp}-{suffix}.{extension}"));
        suffix += 1;
    }
    candidate.display().to_string()
}

/// Renders a command line for display in the recorder log.
pub fn shell_join(program: &OsStr, args: &[OsString]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(shell_quote(program.to_string_lossy().as_ref()));
    for arg in args {
        parts.push(shell_quote(arg.to_string_lossy().as_ref()));
    }
    parts.join(" ")
}

fn shell_quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "_-./:+%=@".contains(ch));
    if safe {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_dir(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "gpuscreen-test-{label}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn tilde_expansion() {
        let home = home_dir();
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(
            expand_tilde("~/Videos/clip.mp4"),
            home.join("Videos/clip.mp4")
        );
        assert_eq!(
            expand_tilde("/tmp/clip.mp4"),
            PathBuf::from("/tmp/clip.mp4")
        );
        assert_eq!(expand_tilde("clip.mp4"), PathBuf::from("clip.mp4"));
    }

    #[test]
    fn settings_save_and_load_roundtrip() {
        let dir = temp_config_dir("roundtrip");
        let mut settings = Settings {
            mode: crate::model::CaptureMode::Window,
            selected_window: Some(77),
            audio_desktop: true,
            fps: 120,
            ..Settings::default()
        };
        settings.set_container(Container::Webm);

        save_settings_to(&dir, &settings).unwrap();
        let loaded = load_settings_from(&dir).unwrap();
        assert_eq!(loaded, settings);

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn invalid_settings_file_is_ignored() {
        let dir = temp_config_dir("invalid");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert!(load_settings_from(&dir).is_none());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn default_destination_uses_container_extension() {
        let dest = default_destination(Container::Mkv);
        assert!(dest.ends_with(".mkv"));
        assert!(dest.contains("gpuscreen-"));
        assert!(dest.contains("Videos"));
    }

    #[test]
    fn shell_join_quotes_unsafe_arguments() {
        let args = vec![
            "-w".into(),
            "1280x720+100+50".into(),
            "-o".into(),
            "/tmp/my clip's.mp4".into(),
        ];
        assert_eq!(
            shell_join(OsStr::new("gpu-screen-recorder"), &args),
            "gpu-screen-recorder -w 1280x720+100+50 -o '/tmp/my clip'\\''s.mp4'"
        );
    }
}
