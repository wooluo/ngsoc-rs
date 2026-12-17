//! NGSOC 告警处置耗时分析报告工具（Rust 重构版）。
//!
//! 无参数启动 GUI；`run` 子命令提供命令行模式：
//! `ngsoc-report run --input <文件或目录> [--mode day-night|work-hours] [--output <文件>]`

mod chart;
mod excel;
mod gui;
mod model;
mod report;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};

use crate::model::{ReportMode, Stats};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ModeArg {
    /// 白班 8:30-20:30 / 夜班 20:30-次日8:30（默认）
    #[value(name = "day-night")]
    DayNight,
    /// 上班时间 8:30-17:00 / 其余时间
    #[value(name = "work-hours")]
    WorkHours,
}

impl From<ModeArg> for ReportMode {
    fn from(m: ModeArg) -> ReportMode {
        match m {
            ModeArg::DayNight => ReportMode::DayNight,
            ModeArg::WorkHours => ReportMode::WorkHours,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "ngsoc-report",
    version,
    about = "NGSOC 告警处置耗时分析报告工具（Rust 重构版，整合原 6 个 Python 脚本）"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 命令行模式：读取告警 Excel 并生成 HTML 报告
    Run {
        /// 输入：单个 .xlsx 文件，或包含多个 .xlsx 的目录
        #[arg(short, long)]
        input: PathBuf,
        /// 班次模式
        #[arg(short, long, value_enum, default_value_t = ModeArg::DayNight)]
        mode: ModeArg,
        /// 输出 HTML 路径（缺省 ./NGSOC_报告.html，已存在时自动加时间戳）
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// 启动图形界面（缺省行为）
    Gui,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Run { input, mode, output }) => cli_run(&input, mode.into(), output.as_deref()),
        Some(Command::Gui) | None => gui::launch().context("GUI 运行失败"),
    }
}

fn cli_run(input: &Path, mode: ReportMode, output: Option<&Path>) -> Result<()> {
    let single = input.is_file();
    let mut progress = |_p: u8, msg: String| {
        if !single {
            println!("{msg}");
        }
    };
    let res = excel::read_input(input, &mut progress)?;
    if res.records.is_empty() {
        bail!("没有读取到任何有效告警数据");
    }

    println!("正在生成图表与报告...");
    let html = report::build_html(&res.records, mode, &res.warnings);

    let out = output
        .map(PathBuf::from)
        .unwrap_or_else(default_output)
        .with_extension("html");
    std::fs::write(&out, &html)
        .with_context(|| format!("写入报告失败: {}", out.display()))?;

    // 终端统计输出（对齐原 ng soc.py）
    let s = Stats::of(&res.records);
    println!("\n处置耗时分析（已过滤 {} 条无效数据）：", res.skipped_rows);
    println!("有效告警数量：{}", s.count);
    println!("平均处置耗时：{:.1} 分钟", s.avg_minutes.unwrap_or(0.0));
    println!("最长处置耗时：{:.1} 分钟", s.max_minutes.unwrap_or(0.0));
    println!("超时告警数量：{}", s.over_count);
    for w in &res.warnings {
        println!("注意：{w}");
    }
    println!("\n报告已生成: {}", out.display());
    Ok(())
}

/// 默认输出路径：`NGSOC_报告.html`；已存在则追加时间戳。
fn default_output() -> PathBuf {
    let base = PathBuf::from("NGSOC_报告.html");
    if !base.exists() {
        return base;
    }
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    PathBuf::from(format!("NGSOC_报告_{ts}.html"))
}
