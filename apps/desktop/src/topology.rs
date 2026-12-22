//! Single-group Windows topology. Group-relative CPU numbers, CoreIndex and
//! x2APIC IDs are distinct identifiers. Never derive one from another.
use std::{collections::BTreeSet, ptr::null_mut};
use windows_sys::Win32::System::{SystemInformation::*, Threading::*};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Processor {
    pub core: u8,
    pub siblings: Vec<usize>,
    pub kind: &'static str,
    pub apic: Option<u32>,
}

pub fn count() -> Option<usize> {
    // SAFETY: these query the active system configuration without pointers.
    unsafe {
        if GetActiveProcessorGroupCount() != 1 {
            return None;
        }
        let n = GetActiveProcessorCount(0) as usize;
        (1..=usize::BITS as usize).contains(&n).then_some(n)
    }
}

// Both Windows APIs return sized records in a caller-owned aligned allocation.
fn records(
    query: impl Fn(*mut u64, &mut u32) -> i32,
    size_offset: usize,
    mut visit: impl FnMut(&[u8]) -> Option<()>,
) -> Option<()> {
    let mut size = 0;
    query(null_mut(), &mut size);
    if !(8..=1_048_576).contains(&size) {
        return None;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    if query(buf.as_mut_ptr(), &mut size) == 0 || size < 8 || size as usize > buf.len() * 8 {
        return None;
    }
    // SAFETY: the allocation is initialized and the byte length was checked.
    let mut data = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), size as usize) };
    while !data.is_empty() {
        let len =
            u32::from_le_bytes(data.get(size_offset..size_offset + 4)?.try_into().ok()?) as usize;
        if len < 8 {
            return None;
        }
        let (record, tail) = data.split_at_checked(len)?;
        visit(record)?;
        data = tail;
    }
    Some(())
}

#[derive(Clone, Copy)]
struct Set {
    core: u8,
    efficiency: u8,
}

fn verify(sets: &[Option<Set>], masks: &[(usize, u8)]) -> Option<Vec<Processor>> {
    if sets.is_empty() || sets.len() > usize::BITS as usize {
        return None;
    }
    let mut covered = 0usize;
    let mut cores = BTreeSet::new();
    for &(mask, efficiency) in masks {
        if mask == 0 || covered & mask != 0 {
            return None;
        }
        let first = sets.get(mask.trailing_zeros() as usize)?.as_ref()?;
        if !cores.insert(first.core) {
            return None;
        }
        for (i, set) in sets.iter().enumerate() {
            let set = set.as_ref()?;
            if mask & (1 << i) != 0 && (set.core != first.core || set.efficiency != efficiency) {
                return None;
            }
        }
        covered |= mask;
    }
    if covered != usize::MAX >> (usize::BITS as usize - sets.len()) {
        return None;
    }
    sets.iter()
        .enumerate()
        .map(|(i, s)| {
            let core = s.as_ref()?.core;
            let siblings = sets
                .iter()
                .enumerate()
                .filter_map(|(j, other)| {
                    (j != i && other.is_some_and(|o| o.core == core)).then_some(j)
                })
                .collect();
            Some(Processor {
                core,
                siblings,
                kind: "",
                apic: None,
            })
        })
        .collect()
}

pub fn discover(n: usize) -> Option<Vec<Processor>> {
    if count() != Some(n) {
        return None;
    }
    let mut sets = vec![None; n];
    records(
        |p, size| {
            // SAFETY: records supplies an aligned output or NULL for the size query.
            unsafe { GetSystemCpuSetInformation(p.cast(), *size, size, null_mut(), 0) }
        },
        0,
        |data| {
            if data.len() < size_of::<SYSTEM_CPU_SET_INFORMATION>() {
                return None;
            }
            // SAFETY: checked fixed prefix with integer fields. Read only CpuSet records.
            let raw = unsafe {
                data.as_ptr()
                    .cast::<SYSTEM_CPU_SET_INFORMATION>()
                    .read_unaligned()
            };
            if raw.Type != CpuSetInformation {
                return Some(());
            }
            // SAFETY: Type selects this member.
            let cpu = unsafe { raw.Anonymous.CpuSet };
            let slot = sets.get_mut(cpu.LogicalProcessorIndex as usize)?;
            if cpu.Group != 0 || slot.is_some() {
                return None;
            }
            *slot = Some(Set {
                core: cpu.CoreIndex,
                efficiency: cpu.EfficiencyClass,
            });
            Some(())
        },
    )?;
    let mut masks = vec![];
    records(
        |p, size| {
            // SAFETY: same output ownership as above. Ask for physical cores only.
            unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, p.cast(), size) }
        },
        4,
        |data| {
            // The variable-length union can be shorter than its largest member.
            let offset = std::mem::offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous);
            if i32::from_le_bytes(data.get(..4)?.try_into().ok()?) != RelationProcessorCore
                || data.len() < offset + size_of::<PROCESSOR_RELATIONSHIP>()
            {
                return None;
            }
            // SAFETY: verified variant and space for the fixed header and first mask.
            let row = unsafe {
                data[offset..]
                    .as_ptr()
                    .cast::<PROCESSOR_RELATIONSHIP>()
                    .read_unaligned()
            };
            if row.GroupCount != 1 || row.GroupMask[0].Group != 0 {
                return None;
            }
            masks.push((row.GroupMask[0].Mask, row.EfficiencyClass));
            Some(())
        },
    )?;
    let mut rows = verify(&sets, &masks)?;
    #[cfg(target_arch = "x86_64")]
    if let Some(ids) = std::thread::Builder::new()
        .name("cpu-identify".into())
        .spawn(move || intel_ids(n))
        .ok()
        .and_then(|t| t.join().ok())
        .flatten()
    {
        annotate(&mut rows, &ids);
    }
    Some(rows)
}

fn annotate(rows: &mut [Processor], ids: &[(u32, u8)]) {
    if rows.len() != ids.len()
        || ids.iter().map(|v| v.0).collect::<BTreeSet<_>>().len() != ids.len()
    {
        return;
    }
    for (i, row) in rows.iter_mut().enumerate() {
        row.apic = Some(ids[i].0);
        if row.siblings.iter().all(|&j| ids[j].1 == ids[i].1) {
            row.kind = match ids[i].1 {
                0x40 => "P",
                0x20 => "E",
                _ => "",
            };
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn intel_ids(n: usize) -> Option<Vec<(u32, u8)>> {
    use std::arch::x86_64::__cpuid_count as cp;
    use windows_sys::Win32::System::Kernel::PROCESSOR_NUMBER;
    let vendor = cp(0, 0);
    if (vendor.ebx, vendor.edx, vendor.ecx) != (0x756e6547, 0x49656e69, 0x6c65746e) {
        return None;
    }
    let leaf = [0x1f, 0xb]
        .into_iter()
        .find(|&l| vendor.eax >= l && cp(l, 0).ebx & 0xffff != 0)?;
    let mut ids = Vec::with_capacity(n);
    // SAFETY: only the dedicated short-lived thread is pinned. Each call uses
    // initialized stack storage. On restore failure this thread immediately exits.
    unsafe {
        let thread = GetCurrentThread();
        let mut allowed = GROUP_AFFINITY::default();
        if GetThreadGroupAffinity(thread, &mut allowed) == 0 || allowed.Group != 0 {
            return None;
        }
        for i in 0..n {
            let target = GROUP_AFFINITY {
                Mask: 1usize << i,
                ..Default::default()
            };
            let mut previous = GROUP_AFFINITY::default();
            if allowed.Mask & target.Mask == 0
                || SetThreadGroupAffinity(thread, &target, &mut previous) == 0
            {
                return None;
            }
            let mut before = PROCESSOR_NUMBER::default();
            let mut after = PROCESSOR_NUMBER::default();
            GetCurrentProcessorNumberEx(&mut before);
            let entry = cp(leaf, 0);
            let kind = if vendor.eax >= 0x1a {
                (cp(0x1a, 0).eax >> 24) as u8
            } else {
                0
            };
            GetCurrentProcessorNumberEx(&mut after);
            if SetThreadGroupAffinity(thread, &previous, null_mut()) == 0
                || entry.ebx & 0xffff == 0
                || [before, after]
                    .iter()
                    .any(|p| p.Group != 0 || p.Number as usize != i)
            {
                return None;
            }
            ids.push((entry.edx, kind));
        }
    }
    Some(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_records_and_empty_sets_are_rejected() {
        assert!(verify(&[], &[]).is_none());
        assert!(verify(&[None], &[(1, 0)]).is_none());
        for length in [0u64, 4, 9, 128] {
            let result = records(
                |p, n| {
                    if p.is_null() {
                        *n = 8;
                        return 0;
                    }
                    // SAFETY: records allocated one u64 for the reported length.
                    unsafe { p.write(length) };
                    1
                },
                0,
                |_| panic!("bad record reached decoder"),
            );
            assert!(result.is_none());
        }
    }

    #[test]
    fn sparse_ids_and_inconsistent_sources() {
        let a = Some(Set {
            core: 2,
            efficiency: 1,
        });
        let b = Some(Set {
            core: 7,
            efficiency: 0,
        });
        let sets = [a, b, a];
        let mut rows = verify(&sets, &[(2, 0), (5, 1)]).unwrap();
        assert_eq!(rows[0].siblings, [2]);
        assert!(rows[1].siblings.is_empty());
        annotate(&mut rows, &[(16, 64), (16, 32), (17, 64)]);
        assert!(rows.iter().all(|r| r.apic.is_none()));
        annotate(&mut rows, &[(16, 64), (80, 32), (17, 64)]);
        assert_eq!((rows[2].apic, rows[2].kind), (Some(17), "P"));
        assert_eq!(rows[1].kind, "E");
        for masks in [
            vec![(1, 1), (6, 1)],
            vec![(5, 1)],
            vec![(5, 1), (3, 1)],
            vec![(2, 0), (5, 0)],
            vec![(1, 1), (4, 1), (2, 0)],
        ] {
            assert!(verify(&sets, &masks).is_none());
        }
    }
}
