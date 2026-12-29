use crate::model::Rect;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::process::Command;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LogicalOutput {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub logical: LogicalOutput,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WindowLayout {
    pub window_size: [i32; 2],
    #[serde(default)]
    pub tile_pos_in_workspace_view: Option<[f64; 2]>,
    #[serde(default)]
    pub window_offset_in_tile: [f64; 2],
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NiriWindow {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<u64>,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub is_floating: bool,
    pub layout: WindowLayout,
}

impl NiriWindow {
    pub fn title_or_untitled(&self) -> &str {
        self.title.as_deref().unwrap_or("(untitled)")
    }

    pub fn app_id_or_unknown(&self) -> &str {
        self.app_id.as_deref().unwrap_or("unknown")
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Workspace {
    pub id: u64,
    #[serde(default)]
    pub output: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct NiriSnapshot {
    pub windows: Vec<NiriWindow>,
    pub outputs: Vec<OutputInfo>,
    pub workspaces: Vec<Workspace>,
}

impl NiriSnapshot {
    pub fn load() -> Result<Self, String> {
        let windows_json = run_niri(&["windows"])?;
        let workspaces_json = run_niri(&["workspaces"])?;
        let outputs_json = run_niri(&["outputs"])?;
        Self::from_json(&windows_json, &workspaces_json, &outputs_json)
    }

    fn from_json(
        windows_json: &str,
        workspaces_json: &str,
        outputs_json: &str,
    ) -> Result<Self, String> {
        let windows: Vec<NiriWindow> = serde_json::from_str(windows_json)
            .map_err(|err| format!("Could not parse `niri msg -j windows`: {err}"))?;
        let workspaces: Vec<Workspace> = serde_json::from_str(workspaces_json)
            .map_err(|err| format!("Could not parse `niri msg -j workspaces`: {err}"))?;
        let outputs_map: BTreeMap<String, OutputInfo> = serde_json::from_str(outputs_json)
            .map_err(|err| format!("Could not parse `niri msg -j outputs`: {err}"))?;

        let mut outputs: Vec<OutputInfo> = outputs_map.into_values().collect();
        outputs.sort_by(|a, b| {
            a.logical
                .x
                .cmp(&b.logical.x)
                .then(a.logical.y.cmp(&b.logical.y))
                .then(a.name.cmp(&b.name))
        });

        Ok(Self {
            windows,
            outputs,
            workspaces,
        })
    }

    pub fn find_window(&self, id: u64) -> Option<&NiriWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    pub fn upsert_window(&mut self, window: NiriWindow) {
        if let Some(existing) = self
            .windows
            .iter_mut()
            .find(|existing| existing.id == window.id)
        {
            *existing = window;
        } else {
            self.windows.push(window);
        }
    }

    pub fn focused_window(&self) -> Option<&NiriWindow> {
        self.windows.iter().find(|window| window.is_focused)
    }

    pub fn output_for_workspace(&self, workspace_id: u64) -> Option<&OutputInfo> {
        let workspace = self
            .workspaces
            .iter()
            .find(|workspace| workspace.id == workspace_id)?;
        let output_name = workspace.output.as_deref()?;
        self.outputs
            .iter()
            .find(|output| output.name == output_name)
    }

    pub fn output_for_window(&self, window: &NiriWindow) -> Option<&OutputInfo> {
        self.output_for_workspace(window.workspace_id?)
    }

    pub fn output_rect(output: &OutputInfo) -> Rect {
        Rect::new(
            output.logical.x,
            output.logical.y,
            output.logical.width.max(0) as u32,
            output.logical.height.max(0) as u32,
        )
    }

    /// Converts niri's workspace-view-relative layout into a global logical
    /// rectangle that gpu-screen-recorder can crop out of the output.
    pub fn window_rect(&self, window: &NiriWindow) -> Result<Rect, String> {
        let tile_pos = window.layout.tile_pos_in_workspace_view.ok_or_else(|| {
            "This window's workspace is not visible right now, so niri has not assigned it a rectangle. Switch to its workspace and refresh."
                .to_owned()
        })?;
        let output = self.output_for_window(window).ok_or_else(|| {
            "Could not find the niri output that owns this window's workspace.".to_owned()
        })?;

        let offset = window.layout.window_offset_in_tile;
        let x = output.logical.x as f64 + tile_pos[0] + offset[0];
        let y = output.logical.y as f64 + tile_pos[1] + offset[1];
        let width = window.layout.window_size[0];
        let height = window.layout.window_size[1];

        if width <= 0 || height <= 0 {
            return Err("niri reported an empty window size.".to_owned());
        }

        let rect = Rect::new(
            x.round() as i32,
            y.round() as i32,
            width as u32,
            height as u32,
        );
        rect.validate()?;
        Ok(rect)
    }

    pub fn rect_for_window_id(&self, id: u64) -> Result<(Rect, &NiriWindow), String> {
        let window = self
            .find_window(id)
            .ok_or_else(|| "The selected window is no longer open.".to_owned())?;
        let rect = self.window_rect(window)?;
        Ok((rect, window))
    }

    pub fn output_for_region(&self, region: &Rect) -> Option<&OutputInfo> {
        self.outputs.iter().find(|output| {
            output.logical.width > 0
                && output.logical.height > 0
                && Self::output_rect(output).contains(region)
        })
    }

    /// gpu-screen-recorder crops regions out of one monitor, so a rectangle
    /// spanning monitors (or hanging off an edge) cannot be recorded reliably.
    pub fn validate_region(&self, region: &Rect) -> Result<&OutputInfo, String> {
        region.validate()?;
        self.output_for_region(region).ok_or_else(|| {
            format!(
                "Rectangle {} is not fully inside one connected niri output. gpu-screen-recorder records one monitor at a time, so adjust the rectangle or move it onto a single output.",
                region.gsr_arg()
            )
        })
    }

    pub fn default_region(&self) -> Option<Rect> {
        let output = self
            .focused_window()
            .and_then(|window| self.output_for_window(window))
            .or_else(|| self.outputs.first())?;

        if output.logical.width < 2 || output.logical.height < 2 {
            return None;
        }

        let width = 1280u32.min(output.logical.width as u32) & !1;
        let height = 720u32.min(output.logical.height as u32) & !1;
        if width == 0 || height == 0 {
            return None;
        }

        let x = output.logical.x + (output.logical.width - width as i32) / 2;
        let y = output.logical.y + (output.logical.height - height as i32) / 2;
        Some(Rect::new(x, y, width, height))
    }
}

fn run_niri(args: &[&str]) -> Result<String, String> {
    let output = Command::new("niri")
        .args(["msg", "-j"])
        .args(args)
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                "The `niri` executable was not found in PATH. Window selection needs a running niri session."
                    .to_owned()
            } else {
                format!("Could not run niri: {err}")
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit status {}", output.status)
        };
        return Err(format!("`niri msg -j {}` failed: {detail}", args.join(" ")));
    }

    String::from_utf8(output.stdout).map_err(|_| "niri returned non-UTF-8 output.".to_owned())
}

/// Lets the user click a window directly on the niri desktop.
///
/// Returns `Ok(None)` when the user cancels the picker.
pub fn pick_window() -> Result<Option<NiriWindow>, String> {
    let output = Command::new("niri")
        .args(["msg", "-j", "pick-window"])
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                "The `niri` executable was not found in PATH.".to_owned()
            } else {
                format!("Could not run niri: {err}")
            }
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        let detail = stderr.trim();
        if detail.is_empty() || detail.to_ascii_lowercase().contains("cancel") {
            return Ok(None);
        }
        return Err(format!("niri pick-window failed: {detail}"));
    }

    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    serde_json::from_str(trimmed)
        .map(Some)
        .map_err(|err| format!("Could not parse the window returned by niri: {err}"))
}

/// Opens slurp and returns the selected region, or `Ok(None)` if cancelled.
pub fn slurp_region() -> Result<Option<Rect>, String> {
    let output = Command::new("slurp")
        .args(["-f", "%wx%h+%x+%y"])
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                "`slurp` was not found in PATH. Install slurp, or type the rectangle coordinates manually."
                    .to_owned()
            } else {
                format!("Could not run slurp: {err}")
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        if detail.is_empty() || detail.to_ascii_lowercase().contains("cancel") {
            return Ok(None);
        }
        return Err(format!("slurp failed: {detail}"));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    Rect::parse_gsr(trimmed).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = r#"[
        {
            "id": 108,
            "title": "RuneLite - UIM Stjopka",
            "app_id": "net-runelite-client-RuneLite",
            "pid": 17884,
            "workspace_id": 1,
            "is_focused": true,
            "is_floating": true,
            "is_urgent": false,
            "layout": {
                "pos_in_scrolling_layout": null,
                "tile_size": [1693.0, 953.0],
                "window_size": [1693, 953],
                "tile_pos_in_workspace_view": [56.0, 66.0],
                "window_offset_in_tile": [0.0, 0.0]
            }
        },
        {
            "id": 200,
            "title": "Off-screen tile",
            "app_id": "blender",
            "workspace_id": 2,
            "is_focused": false,
            "is_floating": false,
            "layout": {
                "tile_size": [3440.0, 1386.0],
                "window_size": [3440, 1386],
                "tile_pos_in_workspace_view": null,
                "window_offset_in_tile": [0.0, 0.0]
            }
        },
        {
            "id": 201,
            "title": "Left monitor window",
            "app_id": "kitty",
            "workspace_id": 3,
            "is_focused": false,
            "is_floating": true,
            "layout": {
                "tile_size": [800.0, 600.0],
                "window_size": [800, 600],
                "tile_pos_in_workspace_view": [100.0, 40.0],
                "window_offset_in_tile": [5.0, 7.0]
            }
        }
    ]"#;

    const WORKSPACES: &str = r#"[
        {"id": 1, "idx": 1, "name": null, "output": "DP-2", "is_urgent": false, "is_active": true, "is_focused": true},
        {"id": 2, "idx": 2, "name": null, "output": "DP-2", "is_urgent": false, "is_active": false, "is_focused": false},
        {"id": 3, "idx": 3, "name": null, "output": "HDMI-A-1", "is_urgent": false, "is_active": false, "is_focused": false}
    ]"#;

    const OUTPUTS: &str = r#"{
        "DP-2": {
            "name": "DP-2",
            "make": "Microstep",
            "model": "MSI MAG345CQR",
            "logical": {"x": 0, "y": 0, "width": 3440, "height": 1440, "scale": 1.0, "transform": "Normal"}
        },
        "HDMI-A-1": {
            "name": "HDMI-A-1",
            "logical": {"x": -1920, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}
        }
    }"#;

    fn snapshot() -> NiriSnapshot {
        NiriSnapshot::from_json(WINDOWS, WORKSPACES, OUTPUTS).unwrap()
    }

    #[test]
    fn deserializes_niri_json() {
        let snapshot = snapshot();
        assert_eq!(snapshot.windows.len(), 3);
        assert_eq!(snapshot.outputs.len(), 2);
        assert_eq!(snapshot.outputs[0].name, "HDMI-A-1");
        assert_eq!(snapshot.outputs[1].name, "DP-2");
        assert_eq!(snapshot.focused_window().unwrap().id, 108);
        assert_eq!(snapshot.workspaces.len(), 3);
    }

    #[test]
    fn computes_floating_window_rectangle_on_primary_output() {
        let snapshot = snapshot();
        let window = snapshot.find_window(108).unwrap();
        let rect = snapshot.window_rect(window).unwrap();
        assert_eq!(rect, Rect::new(56, 66, 1693, 953));
        let output = snapshot.validate_region(&rect).unwrap();
        assert_eq!(output.name, "DP-2");
    }

    #[test]
    fn adds_output_offset_and_window_offset_for_secondary_output() {
        let snapshot = snapshot();
        let window = snapshot.find_window(201).unwrap();
        let rect = snapshot.window_rect(window).unwrap();
        assert_eq!(rect, Rect::new(-1815, 47, 800, 600));
        let output = snapshot.validate_region(&rect).unwrap();
        assert_eq!(output.name, "HDMI-A-1");
    }

    #[test]
    fn reports_windows_without_a_layout_rectangle() {
        let snapshot = snapshot();
        let window = snapshot.find_window(200).unwrap();
        let err = snapshot.window_rect(window).unwrap_err();
        assert!(err.contains("not visible"), "unexpected error: {err}");
    }

    #[test]
    fn reports_missing_window_ids() {
        let snapshot = snapshot();
        let err = snapshot.rect_for_window_id(999).unwrap_err();
        assert!(err.contains("no longer open"));
    }

    #[test]
    fn validates_rectangles_against_single_outputs() {
        let snapshot = snapshot();
        assert!(snapshot
            .validate_region(&Rect::new(0, 0, 3440, 1440))
            .is_ok());
        assert!(snapshot
            .validate_region(&Rect::new(-1920, 0, 1920, 1080))
            .is_ok());

        let spanning = Rect::new(-100, 0, 500, 500);
        let err = snapshot.validate_region(&spanning).unwrap_err();
        assert!(err.contains("not fully inside one connected niri output"));

        let hanging_off = Rect::new(3000, 100, 500, 500);
        assert!(snapshot.output_for_region(&hanging_off).is_none());

        let zero = Rect::new(0, 0, 0, 500);
        assert!(snapshot.validate_region(&zero).is_err());
    }

    #[test]
    fn default_region_is_centered_on_the_focused_windows_output() {
        let snapshot = snapshot();
        assert_eq!(
            snapshot.default_region(),
            Some(Rect::new(1080, 360, 1280, 720))
        );
    }

    #[test]
    fn upsert_window_updates_existing_and_adds_new() {
        let mut snapshot = snapshot();
        let mut window = snapshot.find_window(108).unwrap().clone();
        window.title = Some("Renamed".to_owned());
        window.layout.tile_pos_in_workspace_view = Some([10.0, 20.0]);
        snapshot.upsert_window(window);
        assert_eq!(snapshot.windows.len(), 3);
        assert_eq!(
            snapshot.find_window(108).unwrap().title.as_deref(),
            Some("Renamed")
        );
        assert_eq!(
            snapshot
                .window_rect(snapshot.find_window(108).unwrap())
                .unwrap(),
            Rect::new(10, 20, 1693, 953)
        );

        let mut new_window = snapshot.find_window(201).unwrap().clone();
        new_window.id = 555;
        snapshot.upsert_window(new_window);
        assert_eq!(snapshot.windows.len(), 4);
        assert!(snapshot.find_window(555).is_some());
    }

    #[test]
    fn parses_pick_window_json_shape() {
        let window: NiriWindow = serde_json::from_str(
            r#"{
                "id": 7,
                "title": "RuneLite - O D Essa",
                "app_id": "net-runelite-launcher-Launcher",
                "workspace_id": 1,
                "is_focused": true,
                "is_floating": true,
                "is_urgent": false,
                "layout": {
                    "pos_in_scrolling_layout": null,
                    "tile_size": [1402.0, 709.0],
                    "window_size": [1402, 709],
                    "tile_pos_in_workspace_view": [1611.0, 62.0],
                    "window_offset_in_tile": [0.0, 0.0]
                }
            }"#,
        )
        .unwrap();
        assert_eq!(window.id, 7);
        assert_eq!(window.layout.window_size, [1402, 709]);
    }
}
