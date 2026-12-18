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
        }
    }
}

pub fn select(events: &[Event], now: i64, period: i32, category: i32, level: i32) -> Vec<Record> {
    events
        .iter()
        .filter(|event| event.matches(now, period, category, level))
        .map(Event::row)
        .collect()
}
