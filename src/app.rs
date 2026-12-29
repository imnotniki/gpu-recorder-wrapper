use crate::config;
use crate::model::{
    ensure_extension, sync_extension, CaptureMode, Container, FrameRateMode, Quality, Rect,
    Settings,
};
use crate::niri::{self, NiriSnapshot, NiriWindow};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, ComboBox, CursorIcon, FontId, Frame, Label, Layout, Margin,
    Response, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const BG: Color32 = rgb(11, 14, 20);
const BOTTOM_BG: Color32 = rgb(15, 19, 28);
const CARD: Color32 = rgb(19, 24, 35);
const CARD_BORDER: Color32 = rgb(36, 45, 63);
const FIELD_BG: Color32 = rgb(12, 16, 24);
const FIELD_BORDER: Color32 = rgb(44, 56, 78);
const TEXT: Color32 = rgb(226, 232, 242);
const TEXT_BRIGHT: Color32 = rgb(245, 247, 252);
const MUTED: Color32 = rgb(140, 151, 171);
const FAINT: Color32 = rgb(94, 105, 127);
const ACCENT: Color32 = rgb(109, 124, 255);
const ACCENT_HOVER: Color32 = rgb(132, 146, 255);
const GREEN: Color32 = rgb(31, 157, 107);
const GREEN_HOVER: Color32 = rgb(40, 181, 126);
const RED: Color32 = rgb(214, 68, 68);
const RED_HOVER: Color32 = rgb(234, 86, 86);
const RED_SOFT: Color32 = rgb(252, 165, 165);
const AMBER: Color32 = rgb(245, 185, 66);
const AMBER_BG: Color32 = rgb(43, 34, 18);
const AMBER_BORDER: Color32 = rgb(124, 86, 28);
const SUCCESS_TEXT: Color32 = rgb(110, 231, 183);
const SUCCESS_BG: Color32 = rgb(16, 41, 33);
const SUCCESS_BORDER: Color32 = rgb(31, 111, 84);
const ERROR_BG: Color32 = rgb(43, 22, 26);
const ERROR_BORDER: Color32 = rgb(127, 29, 29);
const INFO_TEXT: Color32 = rgb(147, 197, 253);
const INFO_BG: Color32 = rgb(20, 32, 54);
const INFO_BORDER: Color32 = rgb(43, 74, 122);

const MAX_LOG_LINES: usize = 500;
const KMS_FIX_HINT: &str = "sudo setcap cap_sys_admin+ep /usr/bin/gsr-kms-server";

pub fn run() -> eframe::Result<()> {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GPUScreen")
            .with_app_id("gpuscreen")
            .with_inner_size([960.0, 840.0])
            .with_min_inner_size([800.0, 640.0])
            .with_icon(app_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "GPUScreen",
        native_options,
        Box::new(|cc| Ok(Box::new(GpuscreenApp::new(cc)))),
    )
}

fn app_icon() -> egui::IconData {
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) / 2.0;
    let corner = 10.0f32;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let rounded = (dx.abs() - (center - corner - 6.0)).max(0.0).powi(2)
                + (dy.abs() - (center - corner - 6.0)).max(0.0).powi(2);
            let pixel = if dist <= 13.0 {
                [239, 68, 68, 255]
            } else if dist <= 19.0 {
                [255, 255, 255, 255]
            } else if rounded <= 36.0 {
                [23, 30, 48, 255]
            } else {
                [0, 0, 0, 0]
            };
            let index = ((y * size + x) * 4) as usize;
            rgba[index..index + 4].copy_from_slice(&pixel);
        }
    }

    egui::IconData {
        rgba,
        width: size,
        height: size,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoticeKind {
    Info,
    Success,
    Error,
}

#[derive(Clone, Debug)]
struct Notice {
    kind: NoticeKind,
    title: String,
    body: String,
    hint: Option<String>,
}

impl Notice {
    fn info(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Info,
            title: title.into(),
            body: body.into(),
            hint: None,
        }
    }

    fn success(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Success,
            title: title.into(),
            body: body.into(),
            hint: None,
        }
    }

    fn error(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            title: title.into(),
            body: body.into(),
            hint: None,
        }
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

enum AppEvent {
    Snapshot(Result<NiriSnapshot, String>),
    RegionPicked(Result<Option<Rect>, String>),
    WindowPicked(Result<Option<NiriWindow>, String>),
    DestinationChosen(Result<Option<String>, String>),
    RecorderLine { run_id: u64, line: String },
}

struct StopState {
    requested_at: Instant,
    term_sent: bool,
    kill_sent: bool,
}

struct ActiveRecording {
    child: Child,
    started_at: Instant,
    output_path: PathBuf,
    region: Rect,
    stopping: Option<StopState>,
}

struct GpuscreenApp {
    settings: Settings,
    destination: String,
    destination_custom: bool,
    snapshot: Option<NiriSnapshot>,
    snapshot_error: Option<String>,
    snapshot_received: bool,
    settings_had_file: bool,
    window_selection_stale: bool,
    region_task_running: bool,
    pick_task_running: bool,
    window_task_running: bool,
    browse_task_running: bool,
    notice: Option<Notice>,
    sender: Sender<AppEvent>,
    receiver: Receiver<AppEvent>,
    active: Option<ActiveRecording>,
    run_id: u64,
    logs: VecDeque<String>,
    logs_open: bool,
    recorder_bin: Option<PathBuf>,
    settings_dir: Option<PathBuf>,
}

impl GpuscreenApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);

        let loaded = config::load_settings();
        let settings_had_file = loaded.is_some();
        let mut settings = loaded.unwrap_or_default();
        settings.normalize();
        let destination = config::default_destination(settings.container);
        let recorder_bin = std::env::var_os("GPUSCREEN_RECORDER_BIN").map(PathBuf::from);
        let (sender, receiver) = mpsc::channel();

        let mut app = Self {
            settings,
            destination,
            destination_custom: false,
            snapshot: None,
            snapshot_error: None,
            snapshot_received: false,
            settings_had_file,
            window_selection_stale: false,
            region_task_running: false,
            pick_task_running: false,
            window_task_running: false,
            browse_task_running: false,
            notice: None,
            sender,
            receiver,
            active: None,
            run_id: 0,
            logs: VecDeque::new(),
            logs_open: false,
            recorder_bin,
            settings_dir: None,
        };
        app.refresh_windows(&cc.egui_ctx);
        app
    }

    fn any_task_running(&self) -> bool {
        self.region_task_running
            || self.pick_task_running
            || self.window_task_running
            || self.browse_task_running
    }

    fn controls_locked(&self) -> bool {
        self.active.is_some() || self.any_task_running()
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                AppEvent::Snapshot(result) => self.handle_snapshot(result),
                AppEvent::RegionPicked(result) => {
                    self.region_task_running = false;
                    match result {
                        Ok(Some(rect)) => {
                            self.settings.mode = CaptureMode::Region;
                            self.settings.region = rect;
                            self.notice = None;
                        }
                        Ok(None) => {
                            self.notice = Some(Notice::info(
                                "Rectangle selection cancelled",
                                "Nothing was changed. You can also edit the coordinates directly.",
                            ));
                        }
                        Err(err) => {
                            self.notice = Some(Notice::error("Could not select a rectangle", err));
                        }
                    }
                }
                AppEvent::WindowPicked(result) => {
                    self.pick_task_running = false;
                    match result {
                        Ok(Some(window)) => {
                            let picked_id = window.id;
                            self.settings.mode = CaptureMode::Window;
                            self.settings.selected_window = Some(picked_id);
                            self.window_selection_stale = false;
                            self.notice = None;
                            if let Some(snapshot) = &mut self.snapshot {
                                snapshot.upsert_window(window);
                            }
                            self.refresh_windows(ctx);
                        }
                        Ok(None) => {
                            self.notice = Some(Notice::info(
                                "Window picking cancelled",
                                "No window was selected.",
                            ));
                        }
                        Err(err) => {
                            self.notice = Some(Notice::error("Could not pick a window", err));
                        }
                    }
                }
                AppEvent::DestinationChosen(result) => {
                    self.browse_task_running = false;
                    match result {
                        Ok(Some(path)) => {
                            self.destination =
                                sync_extension(&path, self.settings.container.extension());
                            self.destination_custom = true;
                            self.notice = None;
                        }
                        Ok(None) => {}
                        Err(err) => {
                            self.notice = Some(Notice::error("Could not open a file dialog", err));
                        }
                    }
                }
                AppEvent::RecorderLine { run_id, line } => {
                    if run_id == self.run_id {
                        let line = line.trim_end().to_owned();
                        if self.logs.len() >= MAX_LOG_LINES {
                            self.logs.pop_front();
                        }
                        self.enrich_error_notice(&line);
                        self.logs.push_back(line);
                    }
                }
            }
        }
    }

    fn handle_snapshot(&mut self, result: Result<NiriSnapshot, String>) {
        self.window_task_running = false;
        match result {
            Ok(snapshot) => {
                self.snapshot_error = None;
                let first_snapshot = !self.snapshot_received;
                self.snapshot_received = true;

                if first_snapshot
                    && !self.settings_had_file
                    && self.settings.mode == CaptureMode::Region
                    && self.settings.region == Settings::default().region
                {
                    if let Some(region) = snapshot.default_region() {
                        self.settings.region = region;
                    }
                }

                if let Some(id) = self.settings.selected_window {
                    if snapshot.find_window(id).is_none() {
                        self.settings.selected_window = None;
                        self.window_selection_stale = true;
                    }
                } else if first_snapshot && !self.window_selection_stale {
                    if let Some(focused) = snapshot.focused_window() {
                        self.settings.selected_window = Some(focused.id);
                    }
                }

                self.snapshot = Some(snapshot);
            }
            Err(err) => {
                self.snapshot_error = Some(err);
            }
        }
    }

    fn refresh_windows(&mut self, ctx: &egui::Context) {
        if self.window_task_running {
            return;
        }
        self.window_task_running = true;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = NiriSnapshot::load();
            let _ = sender.send(AppEvent::Snapshot(result));
            ctx.request_repaint();
        });
    }

    fn select_region(&mut self, ctx: &egui::Context) {
        if self.region_task_running || self.controls_locked() {
            return;
        }
        self.region_task_running = true;
        self.notice = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = niri::slurp_region();
            let _ = sender.send(AppEvent::RegionPicked(result));
            ctx.request_repaint();
        });
    }

    fn pick_window(&mut self, ctx: &egui::Context) {
        if self.pick_task_running || self.controls_locked() {
            return;
        }
        self.pick_task_running = true;
        self.notice = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = niri::pick_window();
            let _ = sender.send(AppEvent::WindowPicked(result));
            ctx.request_repaint();
        });
    }

    fn browse_destination(&mut self, ctx: &egui::Context) {
        if self.browse_task_running || self.controls_locked() {
            return;
        }
        self.browse_task_running = true;
        self.notice = None;

        let expanded = config::expand_tilde(self.destination.trim());
        let initial = if expanded
            .parent()
            .map(|parent| parent.is_dir())
            .unwrap_or(false)
        {
            expanded
        } else {
            config::home_dir()
        };

        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = run_save_dialog(&initial);
            let _ = sender.send(AppEvent::DestinationChosen(result));
            ctx.request_repaint();
        });
    }

    fn resolve_region_for_start(&mut self) -> Result<Rect, Notice> {
        match self.settings.mode {
            CaptureMode::Region => {
                let region = self.settings.region;
                if let Err(err) = region.validate() {
                    return Err(Notice::error("Invalid rectangle", err));
                }
                if let Some(snapshot) = &self.snapshot {
                    if let Err(err) = snapshot.validate_region(&region) {
                        return Err(Notice::error("Rectangle is outside the capture area", err));
                    }
                }
                Ok(region)
            }
            CaptureMode::Window => {
                let Some(id) = self.settings.selected_window else {
                    return Err(Notice::error(
                        "No niri window selected",
                        "Pick a window or choose one from the list before starting.",
                    ));
                };

                match NiriSnapshot::load() {
                    Ok(snapshot) => {
                        let result = snapshot
                            .rect_for_window_id(id)
                            .and_then(|(rect, _)| snapshot.validate_region(&rect).map(|_| rect));
                        self.snapshot = Some(snapshot);
                        self.snapshot_error = None;
                        self.snapshot_received = true;

                        match result {
                            Ok(rect) => {
                                self.settings.selected_window = Some(id);
                                self.window_selection_stale = false;
                                Ok(rect)
                            }
                            Err(err) => {
                                if self
                                    .snapshot
                                    .as_ref()
                                    .and_then(|snapshot| snapshot.find_window(id))
                                    .is_none()
                                {
                                    self.settings.selected_window = None;
                                    self.window_selection_stale = true;
                                }
                                Err(Notice::error(
                                    "The selected window has no usable rectangle",
                                    err,
                                ))
                            }
                        }
                    }
                    Err(err) => {
                        self.snapshot_error = Some(err.clone());
                        Err(Notice::error("Could not read the niri window list", err))
                    }
                }
            }
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context) {
        if self.controls_locked() {
            return;
        }
        self.notice = None;
        self.settings.normalize();

        let region = match self.resolve_region_for_start() {
            Ok(region) => region,
            Err(notice) => {
                self.notice = Some(notice);
                return;
            }
        };

        let dest_text = self.destination.trim().to_owned();
        if dest_text.is_empty() {
            self.notice = Some(Notice::error(
                "No destination set",
                "Enter a destination filename before starting the recording.",
            ));
            return;
        }

        let expanded = config::expand_tilde(&dest_text);
        if dest_text.ends_with('/') || expanded.is_dir() {
            self.notice = Some(Notice::error(
                "Invalid destination",
                "The destination must be a file path, not a directory.",
            ));
            return;
        }

        let dest_path = ensure_extension(&expanded, self.settings.container.extension());
        if dest_path.exists() {
            self.notice = Some(Notice::error(
                "Destination already exists",
                format!(
                    "{} already exists. Choose a different filename so the previous recording is not overwritten.",
                    dest_path.display()
                ),
            ));
            return;
        }
        if let Some(parent) = dest_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(err) = std::fs::create_dir_all(parent) {
                    self.notice = Some(Notice::error(
                        "Could not create the destination folder",
                        format!("{}: {err}", parent.display()),
                    ));
                    return;
                }
            }
        }

        let args = self.settings.recorder_args(&region, &dest_path);
        let program = self
            .recorder_bin
            .clone()
            .or_else(|| std::env::var_os("GPUSCREEN_RECORDER_BIN").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("gpu-screen-recorder"));

        let mut command = Command::new(&program);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let next_run_id = self.run_id.wrapping_add(1);
        match command.spawn() {
            Ok(mut child) => {
                self.run_id = next_run_id;
                if let Some(stdout) = child.stdout.take() {
                    spawn_log_reader(stdout, next_run_id, self.sender.clone(), ctx.clone());
                }
                if let Some(stderr) = child.stderr.take() {
                    spawn_log_reader(stderr, next_run_id, self.sender.clone(), ctx.clone());
                }

                self.logs.clear();
                self.logs.push_back(format!(
                    "$ {}",
                    config::shell_join(program.as_os_str(), &args)
                ));
                self.logs_open = false;
                self.destination = dest_path.to_string_lossy().into_owned();
                self.active = Some(ActiveRecording {
                    child,
                    started_at: Instant::now(),
                    output_path: dest_path,
                    region,
                    stopping: None,
                });
                self.persist_settings();
                ctx.request_repaint();
            }
            Err(err) => {
                let body = if err.kind() == std::io::ErrorKind::NotFound {
                    format!(
                        "`{}` was not found. Install gpu-screen-recorder or make sure it is on PATH.",
                        program.display()
                    )
                } else {
                    format!("Could not start `{}`: {err}", program.display())
                };
                self.notice = Some(Notice::error("Could not start gpu-screen-recorder", body));
            }
        }
    }

    fn request_stop(&mut self) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.stopping.is_some() {
            return;
        }

        let pid = active.child.id() as i32;
        let result = unsafe { libc::kill(pid, libc::SIGINT) };
        active.stopping = Some(StopState {
            requested_at: Instant::now(),
            term_sent: false,
            kill_sent: false,
        });

        if result != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                self.notice = Some(Notice::error(
                    "Could not signal gpu-screen-recorder",
                    format!("Sending SIGINT failed: {err}"),
                ));
            }
        }
    }

    fn poll_recorder(&mut self) {
        let wait_result = {
            let Some(active) = self.active.as_mut() else {
                return;
            };

            let pid = active.child.id() as i32;
            let mut send_term = false;
            let mut send_kill = false;

            if let Some(stop) = active.stopping.as_mut() {
                let elapsed = stop.requested_at.elapsed();
                if !stop.term_sent && elapsed >= Duration::from_secs(6) {
                    stop.term_sent = true;
                    send_term = true;
                }
                if !stop.kill_sent && elapsed >= Duration::from_secs(9) {
                    stop.kill_sent = true;
                    send_kill = true;
                }
            }

            if send_term {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            if send_kill {
                let _ = active.child.kill();
            }

            active.child.try_wait()
        };

        match wait_result {
            Ok(Some(status)) => {
                if let Some(active) = self.active.take() {
                    self.finish_recording(active, status);
                }
            }
            Ok(None) => {}
            Err(err) => {
                if let Some(mut active) = self.active.take() {
                    let _ = active.child.kill();
                    let _ = active.child.wait();
                }
                self.notice = Some(Notice::error(
                    "Lost track of gpu-screen-recorder",
                    format!("Waiting for the recorder failed: {err}"),
                ));
                self.logs_open = true;
            }
        }
    }

    fn finish_recording(&mut self, active: ActiveRecording, status: ExitStatus) {
        let elapsed = active.started_at.elapsed();
        let path = active.output_path;
        let stopping = active.stopping.is_some();
        let size = std::fs::metadata(&path)
            .ok()
            .filter(|meta| meta.is_file() && meta.len() > 0)
            .map(|meta| meta.len());

        if status.success() && size.is_some() {
            let size = size.unwrap_or(0);
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            self.notice = Some(Notice::success(
                format!("Saved {file_name}"),
                format!(
                    "{}  ·  {}  ·  {}",
                    format_duration(elapsed),
                    format_bytes(size),
                    path.display()
                ),
            ));
            self.reset_destination_after_finish();
            return;
        }

        let code = match status.code() {
            Some(code) => format!("exit code {code}"),
            None => "terminated by signal".to_owned(),
        };
        let last_error = self
            .logs
            .iter()
            .rev()
            .find(|line| !line.starts_with('$') && line.to_ascii_lowercase().contains("error"))
            .cloned();
        let kms_issue = self.logs.iter().any(|line| line_reports_kms_issue(line));

        let (title, body) = if status.success() {
            (
                "Recorder exited without writing a file".to_owned(),
                "The output file is missing or empty. See the recorder output below for details."
                    .to_owned(),
            )
        } else if stopping {
            (
                format!("Recording ended without a saved file ({code})"),
                last_error.unwrap_or_else(|| {
                    "The recorder exited before finalizing the file. See the recorder output below for details."
                        .to_owned()
                }),
            )
        } else {
            (
                format!("gpu-screen-recorder stopped unexpectedly ({code})"),
                last_error.unwrap_or_else(|| {
                    "The recorder exited before a recording was written. See the recorder output below for details."
                        .to_owned()
                }),
            )
        };

        let mut notice = Notice::error(title, body);
        if kms_issue {
            notice = notice.with_hint(KMS_FIX_HINT);
        }
        self.notice = Some(notice);
        self.logs_open = true;
        self.reset_destination_after_finish();
    }

    fn reset_destination_after_finish(&mut self) {
        if !self.destination_custom {
            self.destination = config::default_destination(self.settings.container);
        }
    }

    /// Recorder output is read on background threads, so the lines explaining a
    /// failure can arrive just after the process exits. Fill in the hint (and a
    /// more useful error line) once they show up.
    fn enrich_error_notice(&mut self, line: &str) {
        let Some(notice) = self.notice.as_mut() else {
            return;
        };
        if notice.kind != NoticeKind::Error {
            return;
        }

        if notice.hint.is_none() && line_reports_kms_issue(line) {
            notice.hint = Some(KMS_FIX_HINT.to_owned());
        }

        let generic_body = notice.body.starts_with("The recorder exited before")
            || notice.body.starts_with("The output file is missing");
        let is_error_line = !line.starts_with('$') && line.to_ascii_lowercase().contains("error");
        if generic_body && is_error_line {
            notice.body = line.trim().to_owned();
        }
    }

    fn persist_settings(&self) {
        let result = match &self.settings_dir {
            Some(dir) => config::save_settings_to(dir, &self.settings),
            None => config::save_settings(&self.settings),
        };
        let _ = result;
    }

    fn stop_and_wait_for_recorder(&mut self) {
        let Some(mut active) = self.active.take() else {
            return;
        };

        let pid = active.child.id() as i32;
        if active.stopping.is_none() {
            unsafe {
                libc::kill(pid, libc::SIGINT);
            }
        }

        let deadline = Instant::now() + Duration::from_secs(7);
        loop {
            match active.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(30));
                }
            }
        }

        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        let term_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match active.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => {
                    if Instant::now() >= term_deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(30));
                }
            }
        }

        let _ = active.child.kill();
        let _ = active.child.wait();
    }

    fn shutdown(&mut self) {
        self.stop_and_wait_for_recorder();
        self.persist_settings();
    }

    fn scroll_content(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        self.header_ui(ui);
        ui.add_space(16.0);
        self.source_card(ui, ctx);
        ui.add_space(12.0);
        self.output_card(ui, ctx);
        ui.add_space(12.0);
        self.options_card(ui);
        if !self.logs.is_empty() {
            ui.add_space(12.0);
            self.logs_ui(ui);
        }
        ui.add_space(6.0);
    }

    fn header_ui(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, Rounding::same(12.0), rgb(24, 31, 49));
            painter.rect_stroke(
                rect,
                Rounding::same(12.0),
                Stroke::new(1.0_f32, rgb(65, 79, 118)),
            );
            painter.circle_filled(rect.center(), 13.0, rgb(239, 68, 68));
            painter.circle_filled(rect.center(), 4.5, rgb(255, 238, 240));

            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(
                    Label::new(
                        RichText::new("GPUScreen")
                            .size(24.0)
                            .strong()
                            .color(TEXT_BRIGHT),
                    )
                    .selectable(false),
                );
                ui.add(
                    Label::new(
                        RichText::new("GPU-accelerated recording for niri")
                            .size(13.0)
                            .color(MUTED),
                    )
                    .selectable(false),
                );
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                tag(ui, "Ctrl+Enter", MUTED, FIELD_BG);
                ui.add_space(4.0);
                let (text, fg, bg) = if self.window_task_running && self.snapshot.is_none() {
                    ("niri · reading", MUTED, FIELD_BG)
                } else if self.snapshot_error.is_some() {
                    ("niri · unavailable", AMBER, AMBER_BG)
                } else if self.snapshot.is_some() {
                    ("niri · connected", SUCCESS_TEXT, SUCCESS_BG)
                } else {
                    ("niri · waiting", MUTED, FIELD_BG)
                };
                tag(ui, text, fg, bg);
            });
        });
    }

    fn source_card(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        card(
            ui,
            "Capture source",
            Some("What gpu-screen-recorder should record"),
            |ui| {
                let locked = self.controls_locked();
                ui.add_enabled_ui(!locked, |ui| {
                    let gap = 8.0;
                    let segment_width = ((ui.available_width() - gap) / 2.0).max(100.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for mode in CaptureMode::ALL {
                            let selected = self.settings.mode == mode;
                            let response = segment_button(
                                ui,
                                mode.label(),
                                selected,
                                true,
                                vec2(segment_width, 36.0),
                            );
                            if response.clicked() && !selected {
                                self.settings.mode = mode;
                                self.notice = None;
                            }
                        }
                    });
                    ui.add_space(12.0);

                    match self.settings.mode {
                        CaptureMode::Region => self.region_controls(ui, ctx),
                        CaptureMode::Window => self.window_controls(ui, ctx),
                    }
                });
            },
        );
    }

    fn region_controls(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let select = ui.add_sized(
                [156.0, 34.0],
                egui::Button::new(RichText::new("Select with mouse").strong()),
            );
            if select
                .on_hover_text("Opens slurp so you can drag a rectangle on the desktop.")
                .clicked()
            {
                self.select_region(ctx);
            }

            if self.region_task_running {
                ui.spinner();
                ui.add(
                    Label::new(
                        RichText::new("Drag a rectangle on the desktop…")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .selectable(false),
                );
            } else {
                ui.add(
                    Label::new(
                        RichText::new("Click and drag on the niri desktop, or fine-tune below.")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .wrap(),
                );
            }
        });

        ui.add_space(12.0);
        let gap = 10.0;
        let field_width = ((ui.available_width() - gap * 3.0) / 4.0).max(70.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            numeric_field(
                ui,
                "X",
                &mut self.settings.region.x,
                -1_000_000..=1_000_000,
                field_width,
            );
            numeric_field(
                ui,
                "Y",
                &mut self.settings.region.y,
                -1_000_000..=1_000_000,
                field_width,
            );
            numeric_field(
                ui,
                "Width",
                &mut self.settings.region.width,
                1..=Rect::MAX_DIMENSION,
                field_width,
            );
            numeric_field(
                ui,
                "Height",
                &mut self.settings.region.height,
                1..=Rect::MAX_DIMENSION,
                field_width,
            );
        });

        ui.add_space(6.0);
        let region = self.settings.region;
        match region.validate() {
            Err(err) => {
                ui.add(Label::new(RichText::new(err).size(12.0).color(RED_SOFT)).wrap());
            }
            Ok(()) => {
                if let Some(snapshot) = &self.snapshot {
                    match snapshot.output_for_region(&region) {
                        Some(output) => {
                            ui.horizontal_wrapped(|ui| {
                                tag(ui, format!("ON {}", output.name), SUCCESS_TEXT, SUCCESS_BG);
                                ui.add(
                                    Label::new(
                                        RichText::new(format!(
                                            "Fully inside the {}×{} output",
                                            output.logical.width, output.logical.height
                                        ))
                                        .size(12.0)
                                        .color(MUTED),
                                    )
                                    .selectable(false),
                                );
                            });
                        }
                        None => {
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Not fully inside one connected output — gpu-screen-recorder records one monitor at a time.",
                                    )
                                    .size(12.0)
                                    .color(AMBER),
                                )
                                .wrap(),
                            );
                        }
                    }
                } else {
                    ui.add(
                        Label::new(
                            RichText::new(
                                "Rectangle is valid. Output bounds will be checked once niri reports its displays.",
                            )
                            .size(12.0)
                            .color(MUTED),
                        )
                        .wrap(),
                    );
                }
            }
        }
    }

    fn window_controls(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if let Some(err) = self.snapshot_error.clone() {
            inline_warning(ui, "Could not read niri windows", &err);
            ui.add_space(10.0);
        }

        ui.horizontal(|ui| {
            let pick = ui.add_sized(
                [178.0, 34.0],
                egui::Button::new(RichText::new("Pick window with mouse").strong()),
            );
            if pick
                .on_hover_text(
                    "Highlights windows on the niri desktop; click one to use its rectangle.",
                )
                .clicked()
            {
                self.pick_window(ctx);
            }

            let refresh = ui.add_sized([110.0, 34.0], egui::Button::new("Refresh list"));
            if refresh
                .on_hover_text("Re-reads windows, workspaces and outputs from niri.")
                .clicked()
            {
                self.refresh_windows(ctx);
            }

            if self.pick_task_running {
                ui.spinner();
                ui.add(
                    Label::new(
                        RichText::new("Click a window on the desktop…")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .selectable(false),
                );
            } else if self.window_task_running {
                ui.spinner();
                ui.add(
                    Label::new(RichText::new("Reading niri…").size(12.0).color(MUTED))
                        .selectable(false),
                );
            }
        });

        ui.add_space(10.0);
        field_label(ui, "Window");
        let selected_text = self.selected_window_text();
        let mut picked_from_list = None;
        let snapshot = self.snapshot.as_ref();
        ComboBox::from_id_salt("niri_window_combo")
            .width(ui.available_width())
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                ui.set_min_width(ui.available_width().max(280.0));
                if let Some(snapshot) = snapshot {
                    let mut windows: Vec<&NiriWindow> = snapshot.windows.iter().collect();
                    windows.sort_by(|a, b| {
                        b.is_focused
                            .cmp(&a.is_focused)
                            .then_with(|| a.app_id.cmp(&b.app_id))
                            .then_with(|| a.title.cmp(&b.title))
                            .then_with(|| a.id.cmp(&b.id))
                    });
                    if windows.is_empty() {
                        ui.add(
                            Label::new(RichText::new("No open windows").color(MUTED))
                                .selectable(false),
                        );
                    }
                    for window in windows {
                        let label = window_combo_label(window);
                        let response = ui.selectable_label(
                            self.settings.selected_window == Some(window.id),
                            label,
                        );
                        let response = response.on_hover_text(format!(
                            "{}\n{}  ·  window #{}",
                            window.title_or_untitled(),
                            window.app_id_or_unknown(),
                            window.id
                        ));
                        if response.clicked() {
                            picked_from_list = Some(window.id);
                        }
                    }
                } else {
                    ui.add(
                        Label::new(RichText::new("Window list is not available yet.").color(MUTED))
                            .selectable(false),
                    );
                }
            });

        if let Some(id) = picked_from_list {
            self.settings.selected_window = Some(id);
            self.window_selection_stale = false;
            self.notice = None;
        }

        ui.add_space(8.0);
        self.selected_window_details(ui);
    }

    fn selected_window_text(&self) -> String {
        if let Some(id) = self.settings.selected_window {
            if let Some(window) = self
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.find_window(id))
            {
                return window_combo_label(window);
            }
            return if self.window_selection_stale {
                "Selected window is no longer open".to_owned()
            } else {
                format!("Window #{id}")
            };
        }

        if self.window_selection_stale {
            "Selected window is no longer open".to_owned()
        } else {
            "Choose a window…".to_owned()
        }
    }

    fn selected_window_details(&self, ui: &mut Ui) {
        let Some(snapshot) = &self.snapshot else {
            if self.window_task_running {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add(
                        Label::new(
                            RichText::new("Loading windows from niri…")
                                .size(12.0)
                                .color(MUTED),
                        )
                        .selectable(false),
                    );
                });
            }
            return;
        };

        let Some(id) = self.settings.selected_window else {
            if self.window_selection_stale {
                inline_warning(
                    ui,
                    "Selected window is no longer open",
                    "Pick a window or choose another one from the list above.",
                );
            } else if snapshot.windows.is_empty() {
                ui.add(
                    Label::new(
                        RichText::new("No windows are open on the niri desktop.")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .selectable(false),
                );
            } else {
                ui.add(
                    Label::new(
                        RichText::new("Choose a window from the list above.")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .selectable(false),
                );
            }
            return;
        };

        let Some(window) = snapshot.find_window(id) else {
            inline_warning(
                ui,
                "Selected window is no longer open",
                "Pick a window or choose another one from the list above.",
            );
            return;
        };

        Frame::none()
            .fill(FIELD_BG)
            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    Label::new(
                        RichText::new(window.title_or_untitled())
                            .size(14.0)
                            .strong()
                            .color(TEXT_BRIGHT),
                    )
                    .wrap(),
                );
                ui.add_space(2.0);

                let mut meta = format!("{}  ·  window #{}", window.app_id_or_unknown(), window.id);
                if let Some(workspace_id) = window.workspace_id {
                    meta.push_str(&format!("  ·  workspace {workspace_id}"));
                }
                if window.is_floating {
                    meta.push_str("  ·  floating");
                }
                ui.add(Label::new(RichText::new(meta).size(12.0).color(MUTED)).wrap());
                ui.add_space(8.0);

                match snapshot.window_rect(window) {
                    Ok(rect) => {
                        let validation = snapshot.validate_region(&rect);
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                Label::new(RichText::new("Rectangle").size(12.0).color(MUTED))
                                    .selectable(false),
                            );
                            ui.add(
                                Label::new(
                                    RichText::new(format!("-w {}", rect.gsr_arg()))
                                        .monospace()
                                        .size(13.0)
                                        .color(TEXT),
                                )
                                .selectable(true),
                            );
                            match validation {
                                Ok(output) => {
                                    tag(
                                        ui,
                                        format!("ON {}", output.name),
                                        SUCCESS_TEXT,
                                        SUCCESS_BG,
                                    );
                                }
                                Err(_) => {
                                    tag(ui, "OUTSIDE OUTPUT", AMBER, AMBER_BG);
                                }
                            }
                        });
                        if let Err(err) = validation {
                            ui.add_space(4.0);
                            ui.add(Label::new(RichText::new(err).size(12.0).color(AMBER)).wrap());
                        }
                    }
                    Err(err) => {
                        ui.add(Label::new(RichText::new(err).size(12.0).color(AMBER)).wrap());
                    }
                }
            });
    }

    fn output_card(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        card(
            ui,
            "Output",
            Some("Destination, container and codec"),
            |ui| {
                let locked = self.controls_locked();
                ui.add_enabled_ui(!locked, |ui| {
                    field_label(ui, "Destination file");
                    let browse_width = 96.0;
                    let gap = 8.0;
                    let edit_width = (ui.available_width() - browse_width - gap).max(120.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let destination_response = ui.add_sized(
                            [edit_width, 34.0],
                            TextEdit::singleline(&mut self.destination)
                                .hint_text("~/Videos/recording.mp4")
                                .margin(Margin::symmetric(10.0, 8.0))
                                .font(FontId::proportional(14.0)),
                        );
                        if destination_response.changed() {
                            self.destination_custom = true;
                        }
                        if ui
                            .add_sized([browse_width, 34.0], egui::Button::new("Browse…"))
                            .on_hover_text("Choose the destination with a file dialog (zenity).")
                            .clicked()
                        {
                            self.browse_destination(ctx);
                        }
                    });
                    ui.add_space(12.0);

                    ui.columns(2, |columns| {
                        field_label(&mut columns[0], "Format");
                        let previous_container = self.settings.container;
                        let mut chosen_container = previous_container;
                        let container_response = ComboBox::from_id_salt("container_combo")
                            .width(columns[0].available_width())
                            .selected_text(format!(
                                "{}  (.{})",
                                previous_container.label(),
                                previous_container.extension()
                            ))
                            .show_ui(&mut columns[0], |ui| {
                                for container in Container::ALL {
                                    ui.selectable_value(
                                        &mut chosen_container,
                                        container,
                                        format!(
                                            "{}  (.{})",
                                            container.label(),
                                            container.extension()
                                        ),
                                    );
                                }
                            });
                        let _ = container_response.response.on_hover_text(
                            "Container written by gpu-screen-recorder. The filename extension follows this choice.",
                        );
                        if chosen_container != previous_container {
                            self.settings.set_container(chosen_container);
                            self.destination = sync_extension(
                                &self.destination,
                                self.settings.container.extension(),
                            );
                        }

                        field_label(&mut columns[1], "Video codec");
                        let codecs = self.settings.container.codecs();
                        let codec_response = ComboBox::from_id_salt("codec_combo")
                            .width(columns[1].available_width())
                            .selected_text(self.settings.codec.label())
                            .show_ui(&mut columns[1], |ui| {
                                for &codec in codecs {
                                    ui.selectable_value(
                                        &mut self.settings.codec,
                                        codec,
                                        codec.label(),
                                    );
                                }
                            });
                        let _ = codec_response.response.on_hover_text(
                            "Only codecs compatible with the selected container are listed. Hardware support depends on your GPU.",
                        );
                    });
                });
            },
        );
    }

    fn options_card(&mut self, ui: &mut Ui) {
        card(
            ui,
            "Recording options",
            Some("Frame rate, quality, timing and audio"),
            |ui| {
                let locked = self.controls_locked();
                ui.add_enabled_ui(!locked, |ui| {
                    ui.columns(3, |columns| {
                        field_label(&mut columns[0], "Frame rate");
                        columns[0].add_sized(
                            [columns[0].available_width(), 34.0],
                            egui::DragValue::new(&mut self.settings.fps)
                                .range(Settings::MIN_FPS..=Settings::MAX_FPS)
                                .speed(1.0)
                                .suffix(" fps"),
                        );

                        field_label(&mut columns[1], "Quality");
                        let quality_response = ComboBox::from_id_salt("quality_combo")
                            .width(columns[1].available_width())
                            .selected_text(self.settings.quality.label())
                            .show_ui(&mut columns[1], |ui| {
                                for quality in Quality::ALL {
                                    ui.selectable_value(
                                        &mut self.settings.quality,
                                        quality,
                                        quality.label(),
                                    );
                                }
                            });
                        let _ = quality_response.response.on_hover_text(
                            "Constant-quality preset passed to gpu-screen-recorder with -q.",
                        );

                        field_label(&mut columns[2], "Frame timing");
                        let timing_response = ComboBox::from_id_salt("frame_timing_combo")
                            .width(columns[2].available_width())
                            .selected_text(self.settings.frame_rate_mode.label())
                            .show_ui(&mut columns[2], |ui| {
                                for mode in FrameRateMode::ALL {
                                    ui.selectable_value(
                                        &mut self.settings.frame_rate_mode,
                                        mode,
                                        mode.label(),
                                    );
                                }
                            });
                        let _ = timing_response.response.on_hover_text(
                            "VFR only writes frames when the screen changes. CFR writes frames at the selected rate.",
                        );
                    });

                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;
                        ui.checkbox(&mut self.settings.record_cursor, "Show cursor");
                        ui.checkbox(&mut self.settings.audio_desktop, "Desktop audio");
                        ui.checkbox(&mut self.settings.audio_microphone, "Microphone");
                    });
                    ui.add_space(2.0);
                    ui.add(
                        Label::new(
                            RichText::new(
                                "Audio records the default PipeWire/PulseAudio output and input devices.",
                            )
                            .size(11.5)
                            .color(FAINT),
                        )
                        .wrap(),
                    );
                });
            },
        );
    }

    fn logs_ui(&mut self, ui: &mut Ui) {
        if self.logs.is_empty() {
            return;
        }

        Frame::none()
            .fill(rgb(14, 18, 27))
            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let button_text = if self.logs_open {
                        "Hide output"
                    } else {
                        "Show output"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(button_text).size(13.0).strong().color(TEXT),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.logs_open = !self.logs_open;
                    }
                    ui.add(
                        Label::new(
                            RichText::new(format!("Recorder output  ·  {} lines", self.logs.len()))
                                .size(11.5)
                                .color(FAINT),
                        )
                        .selectable(false),
                    );
                });

                if self.logs_open {
                    ui.add_space(6.0);
                    Frame::none()
                        .fill(rgb(8, 11, 17))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ScrollArea::vertical()
                                .max_height(180.0)
                                .auto_shrink([false, true])
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    for line in &self.logs {
                                        let color = if line.starts_with('$') {
                                            MUTED
                                        } else if line.contains("gsr error") {
                                            RED_SOFT
                                        } else if line.contains("gsr warning") {
                                            rgb(253, 224, 138)
                                        } else {
                                            rgb(190, 200, 220)
                                        };
                                        ui.add(
                                            Label::new(
                                                RichText::new(line)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(color),
                                            )
                                            .wrap(),
                                        );
                                    }
                                });
                        });
                }
            });
    }

    fn notice_ui(&self, ui: &mut Ui, notice: &Notice) {
        let (bg, border, fg, icon) = match notice.kind {
            NoticeKind::Info => (INFO_BG, INFO_BORDER, INFO_TEXT, "i"),
            NoticeKind::Success => (SUCCESS_BG, SUCCESS_BORDER, SUCCESS_TEXT, "✔"),
            NoticeKind::Error => (ERROR_BG, ERROR_BORDER, RED_SOFT, "!"),
        };

        Frame::none()
            .fill(bg)
            .stroke(Stroke::new(1.0_f32, border))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(
                        Label::new(RichText::new(icon).size(16.0).strong().color(fg))
                            .selectable(false),
                    );
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add(
                            Label::new(RichText::new(&notice.title).size(13.5).strong().color(fg))
                                .wrap(),
                        );
                        if !notice.body.is_empty() {
                            ui.add(
                                Label::new(RichText::new(&notice.body).size(12.5).color(TEXT))
                                    .wrap(),
                            );
                        }
                        if let Some(hint) = &notice.hint {
                            Frame::none()
                                .fill(rgb(8, 11, 17))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(8.0, 5.0))
                                .show(ui, |ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(hint).monospace().size(12.0).color(AMBER),
                                        )
                                        .wrap(),
                                    );
                                });
                        }
                    });
                });
            });
    }

    fn bottom_ui(&mut self, ui: &mut Ui) {
        if let Some(notice) = self.notice.clone() {
            self.notice_ui(ui, &notice);
            ui.add_space(10.0);
        }

        let mut start_clicked = false;
        let mut stop_clicked = false;

        ui.horizontal(|ui| {
            if let Some(active) = self.active.as_ref() {
                let stopping = active.stopping.is_some();
                let label = if stopping {
                    "Finishing recording…"
                } else {
                    "Stop Recording"
                };
                let button = action_button(
                    ui,
                    label,
                    vec2(206.0, 46.0),
                    !stopping,
                    RED,
                    RED_HOVER,
                    rgb(255, 246, 246),
                );
                let button = button.on_hover_text("Shortcut: Ctrl+Enter");
                if button.clicked() {
                    stop_clicked = true;
                }

                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if stopping {
                        ui.add(
                            Label::new(
                                RichText::new("Finalizing file…")
                                    .size(15.0)
                                    .strong()
                                    .color(AMBER),
                            )
                            .selectable(false),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            status_dot(ui, RED);
                            ui.add(
                                Label::new(
                                    RichText::new(format!(
                                        "Recording  {}",
                                        format_duration(active.started_at.elapsed())
                                    ))
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT_BRIGHT),
                                )
                                .selectable(false),
                            );
                        });
                    }

                    let file_name = active
                        .output_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| active.output_path.display().to_string());
                    let sub = format!("{}  ·  {}", format_region_short(&active.region), file_name);
                    ui.add(Label::new(RichText::new(sub).size(12.0).color(MUTED)).truncate())
                        .on_hover_text(active.output_path.display().to_string());
                });
            } else {
                let enabled = !self.any_task_running();
                let button = action_button(
                    ui,
                    "Start Recording",
                    vec2(206.0, 46.0),
                    enabled,
                    GREEN,
                    GREEN_HOVER,
                    rgb(244, 255, 250),
                );
                let button = button.on_hover_text("Shortcut: Ctrl+Enter");
                if button.clicked() {
                    start_clicked = true;
                }

                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let (title, subtitle) = if self.any_task_running() {
                        ("Working…".to_owned(), self.task_status_text().to_owned())
                    } else {
                        ("Ready to record".to_owned(), self.idle_summary())
                    };
                    ui.add(
                        Label::new(RichText::new(title).size(15.0).strong().color(TEXT_BRIGHT))
                            .selectable(false),
                    );
                    ui.add(Label::new(RichText::new(subtitle).size(12.0).color(MUTED)).truncate());
                });
            }
        });

        if stop_clicked {
            self.request_stop();
        }
        if start_clicked {
            let ctx = ui.ctx().clone();
            self.start_recording(&ctx);
        }
    }

    fn task_status_text(&self) -> &'static str {
        if self.region_task_running {
            "Waiting for your rectangle selection…"
        } else if self.pick_task_running {
            "Waiting for you to click a niri window…"
        } else if self.window_task_running {
            "Reading windows from niri…"
        } else if self.browse_task_running {
            "Waiting for the file dialog…"
        } else {
            "Please wait…"
        }
    }

    fn idle_summary(&self) -> String {
        let source = match self.settings.mode {
            CaptureMode::Region => {
                let region = self.settings.region;
                if region.width == 0 || region.height == 0 {
                    "rectangle not set".to_owned()
                } else {
                    format_region_short(&region)
                }
            }
            CaptureMode::Window => match self.settings.selected_window {
                Some(id) => match self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.rect_for_window_id(id).ok())
                {
                    Some((rect, window)) => format!(
                        "{}  ·  {}",
                        truncate_chars(window.title_or_untitled(), 24),
                        format_region_short(&rect)
                    ),
                    None => "window rectangle unavailable".to_owned(),
                },
                None => "no window selected".to_owned(),
            },
        };

        format!(
            "{source}  ·  {}  ·  {}  ·  {} fps",
            self.settings.container.label(),
            self.settings.codec.label(),
            self.settings.fps
        )
    }
}

impl eframe::App for GpuscreenApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events(ctx);
        self.poll_recorder();

        let toggle_shortcut =
            ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::Enter));
        if toggle_shortcut {
            if self.active.is_none() {
                self.start_recording(ctx);
            } else {
                self.request_stop();
            }
        }

        egui::TopBottomPanel::bottom("action_bar")
            .frame(
                Frame::none()
                    .fill(BOTTOM_BG)
                    .inner_margin(Margin::symmetric(22.0, 14.0)),
            )
            .show(ctx, |ui| {
                self.bottom_ui(ui);
            });

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(22.0, 18.0)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.scroll_content(ui, ctx);
                    });
            });

        if self.active.is_some() || self.any_task_running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown();
    }
}

impl Drop for GpuscreenApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = FIELD_BG;
    visuals.faint_bg_color = rgb(17, 22, 32);
    visuals.code_bg_color = rgb(9, 12, 18);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = AMBER;
    visuals.error_fg_color = RED_SOFT;
    visuals.window_stroke = Stroke::new(1.0_f32, CARD_BORDER);
    visuals.window_rounding = Rounding::same(12.0);
    visuals.menu_rounding = Rounding::same(8.0);

    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, CARD_BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    visuals.widgets.inactive.bg_fill = rgb(25, 31, 45);
    visuals.widgets.inactive.weak_bg_fill = rgb(26, 32, 47);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, FIELD_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    visuals.widgets.hovered.bg_fill = rgb(33, 41, 59);
    visuals.widgets.hovered.weak_bg_fill = rgb(33, 41, 59);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_HOVER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(8.0);

    visuals.widgets.open.bg_fill = rgb(33, 41, 59);
    visuals.widgets.open.weak_bg_fill = rgb(33, 41, 59);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.open.rounding = Rounding::same(8.0);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 32.0;
    style.spacing.combo_width = 160.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(22.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(12.5));
    ctx.set_style(style);
}

fn card<R>(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(
                    Label::new(RichText::new(title).size(15.0).strong().color(TEXT_BRIGHT))
                        .selectable(false),
                );
                if let Some(subtitle) = subtitle {
                    ui.add(
                        Label::new(RichText::new(subtitle).size(12.0).color(MUTED))
                            .selectable(false),
                    );
                }
            });
            ui.add_space(10.0);
            add_contents(ui)
        })
        .inner
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(11.5).color(MUTED)).selectable(false));
}

fn tag(ui: &mut Ui, text: impl Into<String>, fg: Color32, bg: Color32) {
    Frame::none()
        .fill(bg)
        .rounding(Rounding::same(100.0))
        .inner_margin(Margin::symmetric(9.0, 4.0))
        .show(ui, |ui| {
            ui.add(
                Label::new(RichText::new(text.into()).size(11.0).strong().color(fg))
                    .selectable(false),
            );
        });
}

fn numeric_field<T: egui::emath::Numeric>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    width: f32,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        field_label(ui, label);
        ui.add_sized(
            [width, 34.0],
            egui::DragValue::new(value).range(range).speed(1.0),
        );
    });
}

fn action_button(
    ui: &mut Ui,
    label: &str,
    size: Vec2,
    enabled: bool,
    fill: Color32,
    hover_fill: Color32,
    text_color: Color32,
) -> Response {
    let clickable = enabled && ui.is_enabled();
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let hovered = clickable && response.hovered();
    let down = clickable && response.is_pointer_button_down_on();

    let bg = if !clickable {
        rgb(27, 33, 47)
    } else if down {
        fill.gamma_multiply(0.86)
    } else if hovered {
        hover_fill
    } else {
        fill
    };
    let fg = if clickable {
        text_color
    } else {
        rgb(107, 118, 140)
    };
    let rounding = Rounding::same(10.0);

    let painter = ui.painter();
    painter.rect_filled(rect, rounding, bg);
    if clickable && hovered {
        painter.rect_stroke(
            rect.expand(1.0),
            Rounding::same(11.0),
            Stroke::new(1.5_f32, fill.gamma_multiply(1.25)),
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(15.0),
        fg,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, clickable, label));
    response
}

fn segment_button(ui: &mut Ui, label: &str, selected: bool, enabled: bool, size: Vec2) -> Response {
    let clickable = enabled && ui.is_enabled();
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let hovered = clickable && response.hovered();
    let down = clickable && response.is_pointer_button_down_on();

    let bg = if !clickable {
        rgb(20, 25, 36)
    } else if selected {
        if down {
            ACCENT.gamma_multiply(0.9)
        } else if hovered {
            ACCENT_HOVER
        } else {
            ACCENT
        }
    } else if hovered {
        rgb(31, 39, 56)
    } else {
        FIELD_BG
    };
    let fg = if !clickable {
        FAINT
    } else if selected {
        Color32::WHITE
    } else {
        TEXT
    };
    let rounding = Rounding::same(9.0);

    let painter = ui.painter();
    painter.rect_filled(rect, rounding, bg);
    if !selected || hovered {
        painter.rect_stroke(
            rect,
            rounding,
            Stroke::new(1.0_f32, if selected { ACCENT_HOVER } else { FIELD_BORDER }),
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.0),
        fg,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, clickable, selected, label)
    });
    response
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn line_reports_kms_issue(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("kms server died")
        || lower.contains("authentication agent")
        || (lower.contains("kms server") && lower.contains("failed"))
}

fn inline_warning(ui: &mut Ui, title: &str, body: &str) {
    Frame::none()
        .fill(AMBER_BG)
        .stroke(Stroke::new(1.0_f32, AMBER_BORDER))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(RichText::new(title).strong().size(13.0).color(AMBER)).wrap());
            ui.add(Label::new(RichText::new(body).size(12.0).color(TEXT)).wrap());
        });
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut output: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        output.pop();
        output.push('…');
    }
    output
}

fn window_combo_label(window: &NiriWindow) -> String {
    let title = truncate_chars(&window.title_or_untitled().replace('\n', " "), 46);
    let app = truncate_chars(window.app_id_or_unknown(), 24);
    let focused = if window.is_focused { "Focused · " } else { "" };
    format!("{focused}{title}  —  {app}  ·  #{}", window.id)
}

fn format_region_short(region: &Rect) -> String {
    format!(
        "{}×{} at {},{}",
        region.width, region.height, region.x, region.y
    )
}

fn format_duration(duration: Duration) -> String {
    let total = duration.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if value >= KIB * KIB * KIB {
        format!("{:.2} GiB", value / (KIB * KIB * KIB))
    } else if value >= KIB * KIB {
        format!("{:.1} MiB", value / (KIB * KIB))
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn spawn_log_reader<R: Read + Send + 'static>(
    reader: R,
    run_id: u64,
    sender: Sender<AppEvent>,
    ctx: egui::Context,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buffer);
                    let line = line.trim_end_matches(['\r', '\n']).to_owned();
                    if sender
                        .send(AppEvent::RecorderLine { run_id, line })
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
        }
    });
}

fn run_save_dialog(initial: &Path) -> Result<Option<String>, String> {
    let output = Command::new("zenity")
        .args(["--file-selection", "--save", "--title=Save recording as"])
        .arg(format!("--filename={}", initial.display()))
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if path.is_empty() {
                Ok(None)
            } else {
                Ok(Some(path))
            }
        }
        Ok(output) => {
            let code = output.status.code().unwrap_or(-1);
            if code == 1 {
                return Ok(None);
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let detail = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("exit status {code}")
            };
            Err(format!("zenity failed: {detail}"))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(
            "No graphical file dialog was found (install zenity), or type the destination path directly."
                .to_owned(),
        ),
        Err(err) => Err(format!("Could not open the file dialog: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::niri::{LogicalOutput, OutputInfo, Workspace};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "gpuscreen-app-test-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }

    fn test_snapshot() -> NiriSnapshot {
        NiriSnapshot {
            windows: Vec::new(),
            outputs: vec![OutputInfo {
                name: "DP-2".to_owned(),
                logical: LogicalOutput {
                    x: 0,
                    y: 0,
                    width: 3440,
                    height: 1440,
                },
            }],
            workspaces: vec![Workspace {
                id: 1,
                output: Some("DP-2".to_owned()),
            }],
        }
    }

    fn test_app(dir: &Path, script: &Path, settings: Settings) -> GpuscreenApp {
        let (sender, receiver) = mpsc::channel();
        GpuscreenApp {
            settings,
            destination: dir.join("clip.mp4").display().to_string(),
            destination_custom: true,
            snapshot: Some(test_snapshot()),
            snapshot_error: None,
            snapshot_received: true,
            settings_had_file: true,
            window_selection_stale: false,
            region_task_running: false,
            pick_task_running: false,
            window_task_running: false,
            browse_task_running: false,
            notice: None,
            sender,
            receiver,
            active: None,
            run_id: 0,
            logs: VecDeque::new(),
            logs_open: false,
            recorder_bin: Some(script.to_path_buf()),
            settings_dir: Some(dir.join("config")),
        }
    }

    fn pump_until(
        app: &mut GpuscreenApp,
        ctx: &egui::Context,
        timeout: Duration,
        mut done: impl FnMut(&GpuscreenApp) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            app.handle_events(ctx);
            app.poll_recorder();
            if done(app) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "timed out; active={}, logs={:?}, notice={:?}",
                    app.active.is_some(),
                    app.logs,
                    app.notice
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn start_and_stop_save_a_recording() {
        let dir = temp_dir("success");
        let args_path = dir.join("args.txt");
        let script = write_script(
            &dir,
            "fake-gsr-ok.sh",
            &format!(
                r#"#!/bin/bash
set -u
printf '%s\n' "$@" > "{args_path}"
out=""
args=("$@")
for ((i=0; i<${{#args[@]}}; i++)); do
  if [[ "${{args[$i]}}" == "-o" ]]; then out="${{args[$((i+1))]}}"; fi
done
printf 'recording-started\n' > "$out"
trap 'printf "finalized\n" >> "$out"; printf "fake gsr: saved %s\n" "$out" >&2; exit 0' INT TERM
printf 'fake gsr: ready\n' >&2
while true; do sleep 0.1; done
"#,
                args_path = args_path.display()
            ),
        );

        let ctx = egui::Context::default();
        let mut app = test_app(&dir, &script, Settings::default());
        app.start_recording(&ctx);
        assert!(app.active.is_some(), "start failed: {:?}", app.notice);

        pump_until(&mut app, &ctx, Duration::from_secs(3), |app| {
            app.logs.iter().any(|line| line.contains("fake gsr: ready"))
        });
        assert_eq!(
            app.active.as_ref().unwrap().region,
            Rect::new(100, 100, 1280, 720)
        );
        assert_eq!(app.run_id, 1);

        app.request_stop();
        pump_until(&mut app, &ctx, Duration::from_secs(3), |app| {
            app.active.is_none()
        });
        pump_until(&mut app, &ctx, Duration::from_secs(2), |app| {
            app.logs.iter().any(|line| line.contains("fake gsr: saved"))
        });

        let notice = app.notice.as_ref().expect("completion notice");
        assert_eq!(
            notice.kind,
            NoticeKind::Success,
            "notice: {notice:?}; logs: {:?}",
            app.logs
        );
        assert!(notice.title.contains("clip.mp4"), "title: {}", notice.title);
        assert!(notice.hint.is_none());

        let output = std::fs::read_to_string(dir.join("clip.mp4")).unwrap();
        assert!(output.contains("recording-started"));
        assert!(output.contains("finalized"), "output: {output}");

        let recorded_args = std::fs::read_to_string(&args_path).unwrap();
        let recorded_args: Vec<&str> = recorded_args.lines().collect();
        let destination = dir.join("clip.mp4").display().to_string();
        assert_eq!(&recorded_args[..2], &["-w", "1280x720+100+100"]);
        assert!(recorded_args.windows(2).any(|pair| pair == ["-c", "mp4"]));
        assert!(recorded_args.windows(2).any(|pair| pair == ["-k", "h264"]));
        assert!(recorded_args.windows(2).any(|pair| pair == ["-f", "60"]));
        assert!(recorded_args
            .windows(2)
            .any(|pair| pair == ["-o", destination.as_str()]));
        assert!(dir.join("config").join("settings.json").is_file());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn kms_failure_shows_actionable_hint_once_logs_arrive() {
        let dir = temp_dir("kms-failure");
        let script = write_script(
            &dir,
            "fake-gsr-fail.sh",
            r#"#!/bin/bash
printf 'gsr info: gsr_kms_client_init: setting up connection to /usr/bin/gsr-kms-server\n' >&2
printf 'Error creating textual authentication agent: Error opening current controlling terminal\n' >&2
printf 'gsr error: gsr_kms_client_init: kms server died or never started, exit code: 127\n' >&2
exit 127
"#,
        );

        let ctx = egui::Context::default();
        let mut app = test_app(&dir, &script, Settings::default());
        app.start_recording(&ctx);
        assert!(app.active.is_some(), "start failed: {:?}", app.notice);

        pump_until(&mut app, &ctx, Duration::from_secs(3), |app| {
            app.active.is_none() && app.logs.iter().any(|line| line.contains("kms server died"))
        });

        let notice = app.notice.as_ref().expect("failure notice");
        assert_eq!(notice.kind, NoticeKind::Error, "notice: {notice:?}");
        assert!(
            notice.title.contains("exit code 127"),
            "title: {}",
            notice.title
        );
        assert_eq!(notice.hint.as_deref(), Some(KMS_FIX_HINT));
        assert!(
            notice.body.contains("kms server died"),
            "body: {}",
            notice.body
        );
        assert!(app.logs_open);
        assert!(!dir.join("clip.mp4").exists());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn existing_destination_is_not_overwritten() {
        let dir = temp_dir("existing-output");
        let script = write_script(&dir, "unused.sh", "#!/bin/bash\nexit 0\n");
        let existing = dir.join("clip.mp4");
        std::fs::write(&existing, "keep me").unwrap();

        let ctx = egui::Context::default();
        let mut app = test_app(&dir, &script, Settings::default());
        app.start_recording(&ctx);

        assert!(app.active.is_none());
        let notice = app.notice.as_ref().expect("error notice");
        assert_eq!(notice.kind, NoticeKind::Error);
        assert_eq!(notice.title, "Destination already exists");
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep me");

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn auto_destination_is_refreshed_after_a_recording() {
        let dir = temp_dir("auto-destination");
        let script = write_script(&dir, "unused.sh", "#!/bin/bash\nexit 0\n");
        let mut app = test_app(&dir, &script, Settings::default());
        app.destination_custom = false;
        app.destination = "/tmp/gpuscreen-old-auto-name.mp4".to_owned();

        app.reset_destination_after_finish();

        assert_ne!(app.destination, "/tmp/gpuscreen-old-auto-name.mp4");
        assert!(app.destination.contains("gpuscreen-"));
        assert!(app.destination.ends_with(".mp4"));

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn kms_log_lines_are_detected() {
        assert!(line_reports_kms_issue(
            "gsr error: gsr_kms_client_init: kms server died or never started, exit code: 127"
        ));
        assert!(line_reports_kms_issue(
            "Error creating textual authentication agent: Error opening current controlling terminal"
        ));
        assert!(!line_reports_kms_issue(
            "gsr error: selected video codec av1 is not supported by your hardware"
        ));
        assert!(!line_reports_kms_issue(
            "gsr info: gsr_kms_client_init: gsr-kms-server is missing sys_admin cap and will require root authentication."
        ));
    }

    #[test]
    fn durations_are_padded() {
        assert_eq!(format_duration(Duration::from_secs(0)), "00:00");
        assert_eq!(format_duration(Duration::from_secs(7)), "00:07");
        assert_eq!(format_duration(Duration::from_secs(754)), "12:34");
        assert_eq!(format_duration(Duration::from_secs(3661)), "01:01:01");
    }

    #[test]
    fn byte_sizes_are_human_readable() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
    }

    #[test]
    fn long_text_is_truncated_with_an_ellipsis() {
        assert_eq!(truncate_chars("short", 10), "short");
        assert_eq!(truncate_chars("abcdef", 4), "abc…");
        assert_eq!(truncate_chars("abcdef", 6), "abcdef");
    }
}
