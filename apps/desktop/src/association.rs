//! Compare explicit event IDs with one verified current topology. Never
//! substitute a logical number for an APIC ID or infer hardware health.
use crate::{CoreSummary, Record, telemetry::Event};
use std::collections::BTreeMap;

#[derive(Clone)]
struct Target {
    cpu: usize,
    core: u8,
    kind: &'static str,
    siblings: Vec<usize>,
}

impl Target {
    fn name(&self) -> String {
        if self.kind.is_empty() {
            format!("核心索引 {}", self.core)
        } else {
            format!("{} 核 · 索引 {}", self.kind, self.core)
        }
    }
}

#[derive(Default)]
pub struct Index {
    targets: BTreeMap<u32, Target>,
    start: Option<(i64, u64)>,
}

impl Index {
    fn build(entries: impl IntoIterator<Item = (u32, Target)>, start: Option<(i64, u64)>) -> Self {
        let mut targets = BTreeMap::new();
        for (id, target) in entries {
            if id == u32::MAX || targets.insert(id, target).is_some() {
                return Self::default();
            }
        }
        Self { targets, start }
    }

    pub fn demo() -> Self {
        Self::build(
            [4, 5].into_iter().enumerate().map(|(n, id)| {
                (
                    id,
                    Target {
                        cpu: n + 2,
                        core: 1,
                        kind: "P",
                        siblings: vec![3 - n],
                    },
                )
            }),
            Some((crate::simulation::DEMO_NOW - 10000, 101)),
        )
    }

    #[cfg(windows)]
    pub fn local() -> Self {
        use crate::topology;
        let Some(rows) = topology::count().and_then(topology::discover) else {
            return Self::default();
        };
        let entries = rows
            .into_iter()
            .enumerate()
            .map(|(cpu, r)| {
                Some((
                    r.apic?,
                    Target {
                        cpu,
                        core: r.core,
                        kind: r.kind,
                        siblings: r.siblings,
                    },
                ))
            })
            .collect::<Option<Vec<_>>>();
        entries
            .map(|e| Self::build(e, crate::whea::last_start()))
            .unwrap_or_default()
    }
}

// Only the processor machine-check templates with an explicit ApicId.
// Other templates may mention an APIC even when a device reported the event.
pub fn eligible(e: &Event) -> bool {
    e.source == "处理器" && matches!(e.id, 18 | 19) && e.apic.is_some_and(|id| id != u32::MAX)
}

#[derive(Default)]
struct Group {
    row: CoreSummary,
    threads: BTreeMap<usize, usize>,
}

pub struct Analysis {
    pub rows: Vec<Record>,
    pub cores: Vec<CoreSummary>,
    pub summary: String,
}

pub fn analyze(events: &[&Event], index: Option<&Index>) -> Analysis {
    let mut groups = BTreeMap::<u8, Group>::new();
    let mut current = 0;
    let mut reference = 0;
    let mut pending = 0;
    let mut rows = Vec::with_capacity(events.len());
    for (i, &event) in events.iter().enumerate() {
        let mut row = event.row();
        row.cpu = "—".into();
        let result = match (event.apic, index) {
            _ if event.source != "处理器" => Err("非处理器事件"),
            (None, _) | (Some(u32::MAX), _) => Err("缺少有效 APIC ID"),
            _ if !eligible(event) => Err("不支持此事件类型"),
            (_, None) => {
                pending += 1;
                Err("等待拓扑识别")
            }
            (_, Some(map)) if map.targets.is_empty() => Err("当前拓扑不可用"),
            (Some(id), Some(map)) => map
                .targets
                .get(&id)
                .map(|t| (t, map.start))
                .ok_or("当前拓扑无此 ID"),
        };
        match result {
            Err(reason) => {
                row.location = "未匹配".into();
                row.basis = reason.into();
            }
            Ok((target, start)) => {
                let group = groups.entry(target.core).or_insert_with(|| Group {
                    row: CoreSummary {
                        name: target.name().into(),
                        first: i as i32,
                        ..Default::default()
                    },
                    ..Default::default()
                });
                *group.threads.entry(target.cpu).or_default() += 1;
                let mut cpu = target.cpu.to_string();
                let basis = match start {
                    Some((t, id)) if event.time >= t && event.record > id => {
                        current += 1;
                        group.row.current += 1;
                        "本次启动后 · 按当前拓扑匹配"
                    }
                    other => {
                        cpu.push('*');
                        reference += 1;
                        group.row.reference += 1;
                        if other.is_some_and(|(t, id)| event.time < t && event.record < id) {
                            "早于本次启动 · 当前映射仅供参考"
                        } else {
                            "启动边界不明 · 当前映射仅供参考"
                        }
                    }
                };
                row.basis = basis.into();
                row.cpu = cpu.into();
                row.location = format!("CPU {} · {}", target.cpu, target.name()).into();
                let peers = if target.siblings.is_empty() {
                    "无同核线程".to_owned()
                } else {
                    format!(
                        "同核 CPU {}",
                        target
                            .siblings
                            .iter()
                            .map(usize::to_string)
                            .collect::<Vec<_>>()
                            .join("、")
                    )
                };
                row.peers = format!("组 0 · {peers}").into();
            }
        }
        rows.push(row);
    }
    let mut cores = groups
        .into_values()
        .map(|mut group| {
            group.row.threads = group
                .threads
                .iter()
                .map(|(cpu, count)| format!("CPU {cpu} × {count}"))
                .collect::<Vec<_>>()
                .join("   ·   ")
                .into();
            group.row
        })
        .collect::<Vec<_>>();
    cores.sort_by_key(|r| std::cmp::Reverse(r.current + r.reference));
    let missing = rows.len() - current - reference - pending;
    let summary = if pending > 0 {
        format!("等待拓扑识别 {pending} 条 · 未匹配 {missing} 条")
    } else {
        format!("启动后 {current} 条 · 参考* {reference} 条 · 未匹配 {missing} 条")
    };
    Analysis {
        rows,
        cores,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        simulation,
        telemetry::{Snapshot, select},
    };

    #[test]
    fn only_explicit_processor_ids_enter_the_counts() {
        let index = Index::demo();
        let mut e = simulation::events().remove(0);
        for (id, source, apic, reason) in [
            (19, "处理器", None, "缺少有效"),
            (19, "处理器", Some(u32::MAX), "缺少有效"),
            (19, "处理器", Some(2), "无此 ID"),
            (28, "处理器", Some(4), "不支持"),
            (17, "设备", Some(4), "非处理器"),
            (21, "其他", Some(4), "非处理器"),
        ] {
            (e.id, e.source, e.apic) = (id, source, apic);
            let a = analyze(&[&e], Some(&index));
            assert!(a.cores.is_empty());
            assert!(a.summary.contains("未匹配 1 条"));
            assert_eq!(a.rows[0].cpu.as_str(), "—");
            assert!(a.rows[0].basis.contains(reason));
        }
    }

    #[test]
    fn sparse_full_width_ids_zero_and_duplicates() {
        let mut e = simulation::events().remove(0);
        let target = Target {
            cpu: 11,
            core: 9,
            kind: "E",
            siblings: vec![],
        };
        let start = Some((e.time - 1, e.record - 1));
        for id in [0, 0x10104] {
            e.apic = Some(id);
            e.id = 18;
            let index = Index::build([(id, target.clone())], start);
            let a = analyze(&[&e], Some(&index));
            assert_eq!(a.rows[0].cpu.as_str(), "11");
            assert!(a.rows[0].peers.contains("无同核"));
            assert_eq!(a.cores[0].name.as_str(), "E 核 · 索引 9");
            let duplicate = Index::build([(id, target.clone()), (id, target.clone())], start);
            let a = analyze(&[&e], Some(&duplicate));
            assert!(a.cores.is_empty());
            assert!(a.rows[0].basis.contains("不可用"));
            assert_eq!(a.rows[0].apic.as_str(), id.to_string());
        }
    }

    #[test]
    fn missing_or_contradictory_start_is_always_reference_only() {
        let mut index = Index::demo();
        let e = simulation::events().remove(0);
        for start in [
            None,
            Some((e.time - 1, e.record + 1)),
            Some((e.time + 1, e.record - 1)),
            Some((e.time, e.record)),
        ] {
            index.start = start;
            let a = analyze(&[&e], Some(&index));
            assert_eq!((a.cores[0].current, a.cores[0].reference), (0, 1));
            assert!(a.rows[0].basis.contains("边界不明"));
            assert_eq!(a.rows[0].cpu.as_str(), "2*");
        }
    }

    #[test]
    fn group_after_filter_and_dedup_and_keep_newest_link() {
        let mut rows = simulation::events();
        rows.push(rows[0].clone());
        let mut extra = rows[0].clone();
        extra.record += 1;
        extra.time += 1;
        extra.apic = Some(300);
        extra.severity = "未更正";
        rows.push(extra);
        let data = Snapshot::new(simulation::DEMO_NOW, 0, rows, true);
        let mut index = Index::demo();
        index.targets.insert(
            300,
            Target {
                cpu: 0,
                core: 8,
                kind: "",
                siblings: vec![],
            },
        );
        let group = |p, c, l| analyze(&select(&data.rows, data.now, p, c, l), Some(&index));
        let a = group(2, 0, 0);
        assert_eq!(a.rows.len(), 4);
        assert_eq!(a.cores.len(), 2);
        let first = &a.cores[0];
        assert_eq!((first.current, first.reference, first.first), (1, 1, 1));
        assert!(first.threads.contains("CPU 2 × 1") && first.threads.contains("CPU 3 × 1"));
        assert_eq!(a.cores[1].name.as_str(), "核心索引 8");
        assert!(a.rows[2].basis.contains("早于"));
        assert!(a.summary.contains("未匹配 1 条"));
        assert_eq!(group(1, 1, 1).cores[0].reference, 0);
        assert_eq!(group(0, 1, 2).rows.len(), 1);
        assert!(group(2, 2, 0).cores.is_empty());
        assert!(!data.complete(2));
    }

    #[test]
    fn full_window_does_not_truncate_group_counts() {
        let mut e = simulation::events().remove(0);
        let mut rows = Vec::new();
        for i in 0..512 {
            e.record = 5000 + i;
            rows.push(e.clone());
        }
        let a = analyze(&rows.iter().collect::<Vec<_>>(), Some(&Index::demo()));
        assert_eq!(a.cores[0].current, 512);
        assert_eq!(a.cores[0].threads.as_str(), "CPU 2 × 512");
    }
}
