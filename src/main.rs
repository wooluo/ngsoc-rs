//! NGSOC 告警处置耗时分析报告工具（Rust 重构版）。
//!
//! 无参数启动 GUI；`run` 子命令提供命令行模式：
//! `ngsoc-report run --input <文件或目录> [--mode day-night|work-hours] [--output <文件>]`

mod chart;
mod excel;
mod gui;
mod model;
mod ngsoc;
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
    /// 从 NGSOC 平台 API 拉取告警并生成报告（免导出 Excel）
    Fetch {
        /// NGSOC 登录地址（如 https://10.72.241.192/login，可只填主机）
        #[arg(short = 'U', long)]
        url: Option<String>,
        /// API 授权码（平台「API 管理」页生成的长期授权码）
        #[arg(short = 'k', long)]
        token: Option<String>,
        /// 检索最近 N 小时的告警
        #[arg(short = 'H', long, default_value_t = 24)]
        hours: u32,
        /// 处置状态筛选（逗号分隔：1待处置 2处置中 3不处置 4误报 5已处置）
        #[arg(short = 'S', long, default_value = "1,2,3,5")]
        states: String,
        /// 最多拉取条数
        #[arg(short = 'm', long, default_value_t = 5000)]
        max: usize,
        /// 班次模式（仅长参数，-m 已被 max 占用）
        #[arg(long, value_enum, default_value_t = ModeArg::DayNight)]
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
        Some(Command::Fetch {
            url,
            token,
            hours,
            states,
            max,
            mode,
            output,
        }) => cli_fetch(url, token, hours, &states, max, mode.into(), output.as_deref()),
        Some(Command::Gui) | None => gui::launch().context("GUI 运行失败"),
    }
}

/// API 拉取模式：--url/--token 未给时回退到已保存的本地配置。
fn cli_fetch(
    url: Option<String>,
    token: Option<String>,
    hours: u32,
    states: &str,
    max: usize,
    mode: ReportMode,
    output: Option<&Path>,
) -> Result<()> {
    let saved = ngsoc::load_config();
    let url = url.or_else(|| {
        (!saved.aisoc_url.is_empty()).then(|| saved.aisoc_url.clone())
    });
    let token = token.filter(|t| !t.trim().is_empty()).or_else(|| {
        (!saved.token.is_empty()).then(|| saved.token.clone())
    });
    let Some(url) = url else {
        bail!("未提供登录地址：请用 --url 指定，或先在 GUI 中保存过配置");
    };
    let Some(token) = token else {
        bail!("未提供 API 授权码：请用 --token 指定（平台「API 管理」页生成）");
    };

    let states: Vec<String> = states
        .split(',')
        .filter_map(ngsoc::dispose_state_code)
        .collect();

    let client = ngsoc::Client::new(&url, &token)?;
    print!("正在校验鉴权...");
    let user = client.login_check()?;
    println!("成功（用户：{}）", if user.is_empty() { "?" } else { &user });

    let mut progress = |p: u8, msg: String| println!("[{p:>3}%] {msg}");
    let (records, skipped) = client.fetch_records(hours, &states, max, &mut progress)?;
    // 成功后保存配置，下次 fetch 免输入
    let _ = ngsoc::save_config(&ngsoc::SavedConfig {
        aisoc_url: url.clone(),
        token: token.clone(),
    });
    if records.is_empty() {
        bail!("检索到 0 条已处置告警，请调整 --hours / --states 后重试");
    }

    let warnings = if skipped > 0 {
        vec![format!("未处置/无处置时间告警 {skipped} 条已跳过")]
    } else {
        Vec::new()
    };
    println!("正在生成图表与报告...");
    let html = report::build_html(&records, mode, &warnings);

    let out = output
        .map(PathBuf::from)
        .unwrap_or_else(default_output)
        .with_extension("html");
    std::fs::write(&out, &html)
        .with_context(|| format!("写入报告失败: {}", out.display()))?;

    let s = Stats::of(records.iter());
    println!("\n处置耗时分析（API 拉取，最近 {hours} 小时）：");
    println!("有效告警数量：{}", s.count);
    println!("平均处置耗时：{:.1} 分钟", s.avg_minutes.unwrap_or(0.0));
    println!("最长处置耗时：{:.1} 分钟", s.max_minutes.unwrap_or(0.0));
    println!("超时告警数量：{}", s.over_count);
    println!("\n报告已生成: {}", out.display());
    Ok(())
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
