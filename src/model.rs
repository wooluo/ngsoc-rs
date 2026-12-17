//! 数据模型：告警记录、班次划分与统计。

use chrono::{Datelike, NaiveDateTime, Timelike};

/// 超时阈值（分钟），超过即标红。
pub const THRESHOLD_MINUTES: f64 = 15.0;

/// 报表班次模式。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReportMode {
    /// 白班 [08:30, 20:30) / 夜班 [20:30, 次日 08:30)
    #[default]
    DayNight,
    /// 上班时间 [08:30, 17:00) / 其余时间
    WorkHours,
}

/// 单条记录归属的分组。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// 白班 / 上班时间
    Primary,
    /// 夜班 / 其余时间
    Secondary,
}

impl ReportMode {
    pub fn primary_label(&self) -> &'static str {
        match self {
            ReportMode::DayNight => "白班时间段",
            ReportMode::WorkHours => "上班时间段",
        }
    }

    pub fn secondary_label(&self) -> &'static str {
        match self {
            ReportMode::DayNight => "夜班时间段",
            ReportMode::WorkHours => "其余时间段",
        }
    }

    pub fn primary_range(&self) -> &'static str {
        match self {
            ReportMode::DayNight => "8:30-20:30",
            ReportMode::WorkHours => "8:30-17:00",
        }
    }

    pub fn secondary_range(&self) -> &'static str {
        match self {
            ReportMode::DayNight => "20:30-8:30",
            ReportMode::WorkHours => "17:00-次日8:30",
        }
    }

    /// 按时间落在当天的分钟数划分分组。边界与 Python 版对齐：
    /// 白班含 08:30 整，20:30 整归夜班；上班时间含 08:30 整、不含 17:00 整。
    pub fn classify(&self, t: NaiveDateTime) -> Group {
        let m = t.hour() * 60 + t.minute();
        match self {
            ReportMode::DayNight => {
                if (8 * 60 + 30..20 * 60 + 30).contains(&m) {
                    Group::Primary
                } else {
                    Group::Secondary
                }
            }
            ReportMode::WorkHours => {
                if (8 * 60 + 30..17 * 60).contains(&m) {
                    Group::Primary
                } else {
                    Group::Secondary
                }
            }
        }
    }
}

/// 单条告警记录（已完成列名映射与耗时计算）。
#[derive(Clone, Debug)]
pub struct AlertRecord {
    /// 告警来源 (source)
    pub source: String,
    /// 设备名称 (devName)
    pub dev_name: String,
    /// 组织 (domainId)
    pub org: String,
    /// 智能研判结论 (triageResult)
    pub triage_result: String,
    /// 告警最新一次时间 (latestTimestamp)
    pub latest_ts: NaiveDateTime,
    /// 告警名称 (name)
    pub name: String,
    /// 处置耗时（分钟）= disposeTime - latestTimestamp
    pub duration_minutes: f64,
}

impl AlertRecord {
    pub fn is_over_threshold(&self) -> bool {
        self.duration_minutes > THRESHOLD_MINUTES
    }
}

/// 一组记录的统计摘要。
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub count: usize,
    pub avg_minutes: Option<f64>,
    pub max_minutes: Option<f64>,
    pub over_count: usize,
}

impl Stats {
    pub fn of<'a>(records: impl IntoIterator<Item = &'a AlertRecord>) -> Stats {
        let count = records.into_iter();
        // 先收集，避免多次遍历
        let items: Vec<&AlertRecord> = count.collect();
        if items.is_empty() {
            return Stats::default();
        }
        let sum: f64 = items.iter().map(|r| r.duration_minutes).sum();
        let max = items
            .iter()
            .map(|r| r.duration_minutes)
            .fold(f64::NEG_INFINITY, f64::max);
        Stats {
            count: items.len(),
            avg_minutes: Some(sum / items.len() as f64),
            max_minutes: Some(max),
            over_count: items.iter().filter(|r| r.is_over_threshold()).count(),
        }
    }
}

/// 中文星期名。
pub fn weekday_cn(t: NaiveDateTime) -> &'static str {
    match t.weekday().num_days_from_monday() {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t(h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2025, 5, 12).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn day_night_boundaries() {
        let mode = ReportMode::DayNight;
        // 白班 [08:30, 20:30)
        assert_eq!(mode.classify(t(8, 30)), Group::Primary);
        assert_eq!(mode.classify(t(8, 31)), Group::Primary);
        assert_eq!(mode.classify(t(12, 0)), Group::Primary);
        assert_eq!(mode.classify(t(20, 29)), Group::Primary);
        // 夜班（含 20:30 整）
        assert_eq!(mode.classify(t(20, 30)), Group::Secondary);
        assert_eq!(mode.classify(t(20, 31)), Group::Secondary);
        assert_eq!(mode.classify(t(23, 0)), Group::Secondary);
        assert_eq!(mode.classify(t(0, 0)), Group::Secondary);
        assert_eq!(mode.classify(t(8, 29)), Group::Secondary);
    }

    #[test]
    fn work_hours_boundaries() {
        let mode = ReportMode::WorkHours;
        assert_eq!(mode.classify(t(8, 30)), Group::Primary);
        assert_eq!(mode.classify(t(16, 59)), Group::Primary);
        // 17:00 整不算上班时间（对齐 Python 版）
        assert_eq!(mode.classify(t(17, 0)), Group::Secondary);
        assert_eq!(mode.classify(t(7, 0)), Group::Secondary);
    }

    #[test]
    fn stats_basic() {
        fn rec(m: f64, at: NaiveDateTime) -> AlertRecord {
            AlertRecord {
                source: String::new(),
                dev_name: String::new(),
                org: String::new(),
                triage_result: String::new(),
                latest_ts: at,
                name: String::new(),
                duration_minutes: m,
            }
        }
        let base = t(9, 0);
        let recs = vec![rec(10.0, base), rec(20.0, base), rec(5.0, base)];
        let s = Stats::of(&recs);
        assert_eq!(s.count, 3);
        assert!((s.avg_minutes.unwrap() - 35.0 / 3.0).abs() < 1e-9);
        assert!((s.max_minutes.unwrap() - 20.0).abs() < 1e-9);
        assert_eq!(s.over_count, 1); // 只有 20 分钟超过 15
        assert_eq!(Stats::of(&[]).count, 0);
    }
}
