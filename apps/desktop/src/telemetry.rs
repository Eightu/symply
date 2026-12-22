//! Source-neutral event data. Keep Slint types on the UI thread.
use crate::Record;
use slint::{ModelRc, VecModel};
use std::rc::Rc;

pub fn model<T: 'static + Clone>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub time: i64,
    pub clock: String,
    pub id: u32,
    pub record: u64,
    pub apic: Option<u32>,
    pub source: &'static str,
    pub severity: &'static str,
    pub detail: String,
}

pub const WINDOWS: [i64; 3] = [86400, 3600, 7 * 86400];

impl Event {
    pub fn matches(&self, now: i64, period: i32, category: i32, level: i32) -> bool {
        (now - WINDOWS[period as usize]..=now).contains(&self.time)
            && (category == 0
                || self.source == ["", "处理器", "设备", "内存", "其他"][category as usize])
            && (level == 0 || self.severity == ["", "已更正", "未更正", "未分类"][level as usize])
    }

    pub fn row(&self) -> Record {
        Record {
            clock: self.clock.as_str().into(),
            short_time: self.clock.get(5..16).unwrap_or(&self.clock).into(),
            source: self.source.into(),
            severity: self.severity.into(),
            event: self.id.to_string().into(),
            origin: "WHEA-Logger".into(),
            apic: self
                .apic
                .map_or_else(|| "—".to_string(), |n| n.to_string())
                .into(),
            record_id: self.record.to_string().into(),
            description: self.detail.as_str().into(),
            ..Default::default()
        }
    }
}

pub fn select(events: &[Event], now: i64, period: i32, category: i32, level: i32) -> Vec<&Event> {
    events
        .iter()
        .filter(|event| event.matches(now, period, category, level))
        .collect()
}

#[derive(Default)]
pub struct Snapshot {
    pub rows: Vec<Event>,
    pub now: i64,
    pub first: i64,
    pub partial: bool,
    pub error: Option<String>,
    pub listening: bool,
}

impl Snapshot {
    pub fn demo() -> Self {
        Self::new(
            crate::simulation::DEMO_NOW,
            0,
            crate::simulation::events(),
            false,
        )
    }
    pub fn new(now: i64, first: i64, mut rows: Vec<Event>, mut partial: bool) -> Self {
        let mut seen = std::collections::HashSet::new();
        rows.retain(|e| {
            if e.time < now - WINDOWS[2] {
                return false;
            }
            if e.time > now {
                partial = true;
                return false;
            }
            seen.insert(e.record)
        });
        rows.sort_unstable_by_key(|e| std::cmp::Reverse((e.time, e.record)));
        Self {
            rows,
            now,
            first,
            partial,
            ..Self::default()
        }
    }
    pub fn complete(&self, period: i32) -> bool {
        self.error.is_none() && !self.partial && self.first <= self.now - WINDOWS[period as usize]
    }
    pub fn next_change(&self) -> Option<u32> {
        self.rows
            .iter()
            .map(|e| e.time)
            .chain([self.first])
            .flat_map(|time| WINDOWS.map(|range| time + range + 1 - self.now))
            .filter(|v| *v > 0)
            .min()
            .map(|sec| (sec.min(604801) * 1000) as u32)
    }
    pub fn failure(code: u32) -> Self {
        let message = match code {
            5 => "没有读取系统日志的权限".into(),
            259 => "系统日志为空，无法确认覆盖范围".into(),
            15007 => "找不到系统日志".into(),
            _ => format!("无法读取系统日志（错误 {code}）"),
        };
        Self {
            error: Some(message),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_deduplication() {
        let mut first = crate::simulation::events().remove(0);
        first.time = 1_000_000 - 3600;
        let mut other = first.clone();
        other.record += 1;
        let mut snapshot = Snapshot::new(1_000_000, 0, vec![first.clone(), other, first], false);
        assert_eq!(snapshot.rows.len(), 2);
        assert_eq!(snapshot.next_change(), Some(1000));
        snapshot.now += 1;
        assert!(select(&snapshot.rows, snapshot.now, 1, 0, 0).is_empty());
        assert_eq!(select(&snapshot.rows, snapshot.now, 0, 1, 1).len(), 2);
        assert!(snapshot.complete(2));
    }
    #[test]
    fn idle_monitor_only_wakes_for_a_window_boundary() {
        let now = 2_000_000;
        let empty = Snapshot::new(now, 0, vec![], false);
        assert_eq!(empty.next_change(), None);
        let short_log = Snapshot::new(now, now - 1800, vec![], false);
        assert_eq!(short_log.next_change(), Some(1_801_000));
        let mut event = crate::simulation::events().remove(0);
        event.time = now - 86401;
        let old = Snapshot::new(now, 0, vec![event.clone()], false);
        assert_eq!(old.next_change(), Some(6 * 86400 * 1000));
        event.time = now + 60;
        let future = Snapshot::new(now, 0, vec![event], false);
        assert!(future.rows.is_empty() && future.partial);
        assert_eq!(future.next_change(), None);
    }
    #[test]
    fn unknown_coverage_never_counts_as_clean() {
        let partial = Snapshot::new(1_000_000, 900_000, vec![], false);
        assert!(partial.complete(0));
        assert!(!partial.complete(2));
        assert!(!Snapshot::new(1_000_000, 0, vec![], true).complete(0));
        assert!(!Snapshot::failure(5).complete(0));
    }
}
