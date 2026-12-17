//! egui 图形界面（对应原 PyQt5 版 ngsooc_gui_*.py）。
//!
//! 布局与交互对齐原版：数据源选择（单文件/目录 + 拖拽）、报表模式下拉、
//! 生成按钮、进度条、状态栏；生成在后台线程执行，经 channel 回传进度，
//! 完成后弹出系统保存对话框写入 HTML。

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use anyhow::{anyhow, Result};
use eframe::egui;

use crate::excel;
use crate::model::ReportMode;
use crate::report;

const WINDOW_TITLE: &str = "NGSOC 告警处置耗时报告工具 (Rust) v1.0";

/// 后台任务回传的消息。
enum JobMsg {
    /// (0-100, 描述)
    Progress(u8, String),
    /// 生成完成，携带完整 HTML
    Done(Result<String>),
}

struct NgsocApp {
    input_path: Option<PathBuf>,
    mode: ReportMode,
    progress: f32,
    status: String,
    /// 进行中的后台任务接收端
    rx: Option<Receiver<JobMsg>>,
    /// 最近一次生成的 HTML（等待保存）
    html: Option<String>,
    /// 下一帧弹出保存对话框
    ask_save: bool,
}

impl NgsocApp {
    fn new() -> Self {
        Self {
            input_path: None,
            mode: ReportMode::DayNight,
            progress: 0.0,
            status: "准备就绪".into(),
            rx: None,
            html: None,
            ask_save: false,
        }
    }

    fn start_job(&mut self) {
        let Some(path) = self.input_path.clone() else {
            return;
        };
        let mode = self.mode;
        let (tx, rx) = channel();
        self.progress = 0.0;
        self.status = "正在处理数据...".into();
        self.html = None;
        std::thread::spawn(move || {
            let mut fwd = |p: u8, s: String| {
                let _ = tx.send(JobMsg::Progress(p, s));
            };
            let html = (|| -> Result<String> {
                let res = excel::read_input(&path, &mut fwd)?;
                if res.records.is_empty() {
                    return Err(anyhow!("没有读取到任何有效告警数据"));
                }
                let _ = tx.send(JobMsg::Progress(75, "正在生成图表与报告...".into()));
                let html = report::build_html(&res.records, mode, &res.warnings);
                let _ = tx.send(JobMsg::Progress(100, "生成完成".into()));
                Ok(html)
            })();
            let _ = tx.send(JobMsg::Done(html));
        });
        self.rx = Some(rx);
    }

    /// 轮询后台任务消息。
    fn poll(&mut self, ctx: &egui::Context) {
        if self.rx.is_none() {
            return;
        }
        let mut job_done = false;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    JobMsg::Progress(p, s) => {
                        self.progress = p as f32 / 100.0;
                        self.status = s;
                    }
                    JobMsg::Done(res) => {
                        job_done = true;
                        match res {
                            Ok(html) => {
                                self.progress = 1.0;
                                self.status = "生成完成，请选择保存位置".into();
                                self.html = Some(html);
                                self.ask_save = true;
                            }
                            Err(e) => {
                                self.progress = 0.0;
                                self.status = format!("处理失败: {e}");
                            }
                        }
                    }
                }
            }
        }
        if job_done {
            self.rx = None;
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    /// 保存对话框（在 UI 线程调用 rfd）。
    fn handle_save(&mut self) {
        if !self.ask_save {
            return;
        }
        self.ask_save = false;
        let Some(html) = self.html.clone() else {
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_title("保存HTML报告")
            .set_file_name("NGSOC_报告.html")
            .add_filter("HTML 文件", &["html"]);
        if let Some(path) = dialog.save_file() {
            match std::fs::write(&path, html) {
                Ok(()) => self.status = format!("报告已保存到: {}", path.display()),
                Err(e) => self.status = format!("保存失败: {e}"),
            }
        } else {
            self.status = "已取消保存，可点击「保存HTML报告」重新选择位置".into();
        }
    }

    fn set_path(&mut self, p: PathBuf) {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.display().to_string());
        let kind = if p.is_dir() { "目录" } else { "文件" };
        self.status = format!("已选择{kind}: {name}");
        self.input_path = Some(p);
    }

    /// 拖拽导入 xlsx。
    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(f) = dropped.first() {
            if let Some(p) = &f.path {
                self.set_path(p.clone());
            }
        }
    }
}

impl eframe::App for NgsocApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        self.handle_save();
        self.handle_drop(ctx);

        let busy = self.rx.is_some();

        egui::CentralPanel::default().show(ctx, |ui| {
            // 数据源选择
            ui.group(|ui| {
                ui.label(egui::RichText::new("数据源选择").strong());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("选择单个文件").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .set_title("选择Excel文件")
                            .add_filter("Excel 文件", &["xlsx"])
                            .pick_file()
                        {
                            self.set_path(p);
                        }
                    }
                    if ui.button("选择目录").clicked() {
                        if let Some(p) =
                            rfd::FileDialog::new().set_title("选择目录").pick_folder()
                        {
                            self.set_path(p);
                        }
                    }
                });
                let path_text = self
                    .input_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "未选择文件（也可直接拖拽 xlsx 到窗口）".into());
                ui.label(egui::RichText::new(path_text).weak());
            });

            ui.add_space(8.0);

            // 输出设置
            ui.group(|ui| {
                ui.label(egui::RichText::new("输出设置").strong());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    egui::ComboBox::from_label("报表模式")
                        .selected_text(match self.mode {
                            ReportMode::DayNight => "白班/夜班 (8:30-20:30)",
                            ReportMode::WorkHours => "上班/其余时间 (8:30-17:00)",
                        })
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            ui.set_min_width(240.0);
                            ui.selectable_value(
                                &mut self.mode,
                                ReportMode::DayNight,
                                "白班/夜班 (8:30-20:30)",
                            );
                            ui.selectable_value(
                                &mut self.mode,
                                ReportMode::WorkHours,
                                "上班/其余时间 (8:30-17:00)",
                            );
                        });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        self.input_path.is_some() && !busy,
                        egui::Button::new("生成HTML报告"),
                    )
                    .clicked()
                        .then(|| self.start_job());
                    if self.html.is_some() && !busy && ui.button("保存HTML报告").clicked() {
                        self.ask_save = true;
                    }
                });
            });

            ui.add_space(8.0);
            ui.add(
                egui::ProgressBar::new(self.progress.clamp(0.0, 1.0))
                    .show_percentage()
                    .desired_width(ui.available_width()),
            );
            ui.add_space(8.0);
            // 状态栏
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(&self.status);
            });
        });
    }
}

/// 启动 GUI。
pub fn launch() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([560.0, 340.0])
            .with_min_inner_size([480.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(|cc| {
            install_cjk_font(&cc.egui_ctx);
            Ok(Box::new(NgsocApp::new()))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}

/// egui 默认字体不含中文字形，需加载系统中文字体（找到第一个即可）。
fn install_cjk_font(ctx: &egui::Context) {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ]
    } else if cfg!(target_os = "windows") {
        &[
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\msyh.ttf",
            "C:\\Windows\\Fonts\\simhei.ttf",
            "C:\\Windows\\Fonts\\simsun.ttc",
        ]
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        ]
    };
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let name = "cjk-fallback";
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().insert(0, name.to_owned());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
    // 找不到中文字体时保留默认字体（界面中文会显示为方块，但功能不受影响）
}
