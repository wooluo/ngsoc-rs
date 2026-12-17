//! Excel 读取：表头列别名解析、跳过第二行样本行、时间解析（字符串与 Excel 日期序列）、目录批量读取。
//!
//! 行为对齐 Python 版 `pd.read_excel(..., skiprows=[1])`：
//! 第 1 行为表头，第 2 行固定跳过，第 3 行起为数据；时间解析失败的行丢弃并计数。

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use calamine::{Data, Reader, Xlsx};
use chrono::NaiveDateTime;

use crate::model::AlertRecord;

/// 时间列别名（与 Python 版一致）。
const DISPOSE_ALIASES: [&str; 3] = ["disposeTime", "处置时间", "告警处置时间"];
const LATEST_ALIASES: [&str; 3] = ["latestTimestamp", "最新时间", "告警最新一次时间"];

/// 其余展示列别名：Python 版重命名映射。
const NAME_ALIASES: [&str; 2] = ["name", "告警名称"];
const TRIAGE_ALIASES: [&str; 2] = ["triageResult", "智能研判结论"];
const ORG_ALIASES: [&str; 2] = ["domainId", "组织"];
const SOURCE_ALIASES: [&str; 2] = ["source", "告警来源"];
const DEV_ALIASES: [&str; 2] = ["devName", "设备名称"];

/// 表头解析结果：各列在行内的下标。
#[derive(Clone, Debug)]
pub struct ColMap {
    pub dispose: usize,
    pub latest: usize,
    pub name: Option<usize>,
    pub triage: Option<usize>,
    pub org: Option<usize>,
    pub source: Option<usize>,
    pub dev: Option<usize>,
}

/// 从表头行解析列下标；两个时间列为必需列，缺失时报错并列出尝试过的别名。
pub fn resolve_columns(header: &[String]) -> Result<ColMap> {
    let idx = |aliases: &[&str]| -> Option<usize> {
        header
            .iter()
            .position(|h| aliases.iter().any(|a| h.trim() == *a))
    };
    let need = |aliases: &[&str], what: &str| -> Result<usize> {
        idx(aliases).ok_or_else(|| {
            anyhow!("找不到「{}」列，尝试过的列名: {}", what, aliases.join(", "))
        })
    };
    Ok(ColMap {
        dispose: need(&DISPOSE_ALIASES, "处置时间")?,
        latest: need(&LATEST_ALIASES, "最新时间")?,
        name: idx(&NAME_ALIASES),
        triage: idx(&TRIAGE_ALIASES),
        org: idx(&ORG_ALIASES),
        source: idx(&SOURCE_ALIASES),
        dev: idx(&DEV_ALIASES),
    })
}

/// 一次输入（单文件或目录）的读取结果。
pub struct ReadResult {
    pub records: Vec<AlertRecord>,
    /// 时间解析失败被丢弃的行数合计。
    pub skipped_rows: usize,
    /// 坏文件跳过等警告信息。
    pub warnings: Vec<String>,
}

/// 读取单个 xlsx，返回 (记录数, 无效时间行数)。
pub fn read_xlsx(path: &Path) -> Result<(Vec<AlertRecord>, usize)> {
    let mut wb: Xlsx<_> = calamine::open_workbook(path)
        .with_context(|| format!("打开 Excel 失败: {}", path.display()))?;
    let range = wb
        .worksheet_range_at(0)
        .ok_or_else(|| anyhow!("文件中没有工作表: {}", path.display()))?
        .map_err(|e| anyhow!("读取工作表失败: {e}"))?;

    let mut rows = range.rows();
    let header: Vec<String> = rows
        .next()
        .ok_or_else(|| anyhow!("空工作表（没有表头行）: {}", path.display()))?
        .iter()
        .map(cell_text)
        .collect();
    let cols = resolve_columns(&header)?;

    let get = |row: &[Data], i: Option<usize>| -> String {
        match i {
            Some(k) if k < row.len() => cell_text(&row[k]),
            _ => String::new(),
        }
    };

    let mut records = Vec::new();
    let mut skipped = 0usize;
    for (i, row) in rows.enumerate() {
        // 跳过文件第 2 行（样本/占位行），对齐 pandas skiprows=[1]
        if i == 0 {
            continue;
        }
        let latest = cell_datetime(row.get(cols.latest));
        let dispose = cell_datetime(row.get(cols.dispose));
        let (latest, dispose) = match (latest, dispose) {
            (Some(l), Some(d)) => (l, d),
            _ => {
                skipped += 1;
                continue;
            }
        };
        records.push(AlertRecord {
            source: get(row, cols.source),
            dev_name: get(row, cols.dev),
            org: get(row, cols.org),
            triage_result: get(row, cols.triage),
            name: get(row, cols.name),
            latest_ts: latest,
            duration_minutes: (dispose - latest).num_seconds() as f64 / 60.0,
        });
    }
    Ok((records, skipped))
}

/// 读取输入路径：单文件或目录（目录下所有 .xlsx，跳过 Excel 临时锁文件 `~$*`）。
///
/// `progress(percent 0-50, 描述)` 回调用于 GUI/CLI 进度展示。
/// 单文件模式失败直接返回错误；目录模式跳过坏文件并记录警告（对齐 Python 版）。
pub fn read_input(path: &Path, progress: &mut dyn FnMut(u8, String)) -> Result<ReadResult> {
    let files: Vec<PathBuf> = if path.is_file() {
        vec![path.to_path_buf()]
    } else if path.is_dir() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(path)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
                    && !p.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .starts_with("~$")
            })
            .collect();
        v.sort();
        v
    } else {
        bail!("路径不存在: {}", path.display());
    };
    if files.is_empty() {
        bail!("目录中没有 .xlsx 文件: {}", path.display());
    }

    let total = files.len();
    let single = total == 1;
    let mut records = Vec::new();
    let mut ok_files = 0usize;
    let mut warnings = Vec::new();
    let mut skipped_rows = 0usize;

    for (i, f) in files.iter().enumerate() {
        progress(
            ((i as f32 / total as f32) * 50.0) as u8,
            format!("正在读取 {}/{}: {}", i + 1, total, f.display()),
        );
        match read_xlsx(f) {
            Ok((recs, skipped)) => {
                skipped_rows += skipped;
                records.extend(recs);
                ok_files += 1;
            }
            Err(e) => {
                if single {
                    return Err(e);
                }
                warnings.push(format!("跳过无效的Excel文件: {}, 错误: {e}", f.display()));
            }
        }
    }
    if ok_files == 0 {
        bail!("没有有效的Excel文件可以读取");
    }
    if skipped_rows > 0 {
        warnings.push(format!("发现 {skipped_rows} 条无效时间数据，已自动过滤"));
    }
    Ok(ReadResult {
        records,
        skipped_rows,
        warnings,
    })
}

/// 单元格转文本（用于表头与展示列）。
fn cell_text(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt
            .as_datetime()
            .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| format!("{}", dt.as_f64())),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("{e:?}"),
    }
}

/// 单元格转时间；支持 Excel 日期类型、日期序列数与文本格式。
fn cell_datetime(d: Option<&Data>) -> Option<NaiveDateTime> {
    match d? {
        Data::DateTime(dt) => dt.as_datetime(),
        Data::DateTimeIso(s) => parse_datetime_str(s),
        Data::Float(f) => excel_serial_to_datetime(*f),
        Data::Int(i) => excel_serial_to_datetime(*i as f64),
        Data::String(s) => parse_datetime_str(s),
        _ => None,
    }
}

fn parse_datetime_str(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(t);
        }
    }
    // 纯日期兜底（按 00:00:00 计）
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
}

/// Excel 日期序列数（1900 日期系统，基准 1899-12-30）转时间。
fn excel_serial_to_datetime(v: f64) -> Option<NaiveDateTime> {
    if !(1.0..200000.0).contains(&v) {
        return None;
    }
    let base = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let days = v.floor() as i64;
    let secs = ((v - v.floor()) * 86400.0).round() as i64;
    base.and_hms_opt(0, 0, 0)?
        .checked_add_signed(chrono::Duration::days(days))
        .and_then(|t| t.checked_add_signed(chrono::Duration::seconds(secs)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn resolve_english_headers() {
        let cols = resolve_columns(&header(&[
            "triageResult", "latestTimestamp", "name", "disposeState", "domainId",
            "source", "devName", "disposeTime",
        ]))
        .unwrap();
        assert_eq!(cols.dispose, 7);
        assert_eq!(cols.latest, 1);
        assert_eq!(cols.name, Some(2));
        assert_eq!(cols.source, Some(5));
        assert_eq!(cols.dev, Some(6));
    }

    #[test]
    fn resolve_chinese_headers() {
        let cols = resolve_columns(&header(&[
            "告警名称", "告警最新一次时间", "组织", "告警来源", "设备名称", "智能研判结论", "处置时间",
        ]))
        .unwrap();
        assert_eq!(cols.dispose, 6);
        assert_eq!(cols.latest, 1);
        assert_eq!(cols.name, Some(0));
        assert_eq!(cols.org, Some(2));
    }

    #[test]
    fn missing_time_column_lists_aliases() {
        let err = resolve_columns(&header(&["name", "disposeTime"])).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("latestTimestamp"), "msg = {msg}");
        assert!(msg.contains("告警最新一次时间"), "msg = {msg}");
    }

    #[test]
    fn parse_time_text() {
        assert!(parse_datetime_str("2025-05-08 09:30:00").is_some());
        assert!(parse_datetime_str("2025/05/08 09:30:00").is_some());
        assert!(parse_datetime_str("2025-05-08").is_some());
        assert!(parse_datetime_str("无效").is_none());
        assert!(parse_datetime_str("").is_none());
    }

    #[test]
    fn parse_excel_serial() {
        // Excel 序列 45825.5 -> 2025-06-17 12:00:00（基准 1899-12-30）
        let t = excel_serial_to_datetime(45825.5).unwrap();
        assert_eq!(t.format("%Y-%m-%d %H:%M:%S").to_string(), "2025-06-17 12:00:00");
        // 已知锚点：2025-01-01 = 序列 45658
        let t2 = excel_serial_to_datetime(45658.0).unwrap();
        assert_eq!(t2.format("%Y-%m-%d").to_string(), "2025-01-01");
        assert!(excel_serial_to_datetime(0.0).is_none());
    }

    #[test]
    fn cell_datetime_string_and_invalid() {
        use calamine::Data;
        assert!(cell_datetime(Some(&Data::String("2025-05-08 09:30:00".into()))).is_some());
        assert!(cell_datetime(Some(&Data::String("xxx".into()))).is_none());
        assert!(cell_datetime(Some(&Data::Empty)).is_none());
        assert!(cell_datetime(None).is_none());
    }
}
