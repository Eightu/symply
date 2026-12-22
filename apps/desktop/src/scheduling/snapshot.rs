//! Windows 11 26100.4770+ basic process snapshots omit timing information.
//! No external pointer in the returned buffer is ever dereferenced.
use std::collections::HashSet;
use windows_sys::{
    Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    core::{s, w},
};

type Query = unsafe extern "system" fn(i32, *mut std::ffi::c_void, u32, *mut u32) -> i32;
const BASIC_PROCESS_INFORMATION: i32 = 252;
const LENGTH_MISMATCH: i32 = 0xc0000004u32 as i32;

// SYSTEM_BASICPROCESS_INFORMATION with integer representations of HANDLE
// and UNICODE_STRING.Buffer, so even malformed data can be checked safely.
#[repr(C)]
struct Entry {
    next: u32,
    pid: usize,
    parent: usize,
    sequence: u64,
    length: u16,
    capacity: u16,
    address: usize,
}

fn query() -> Option<Query> {
    // SAFETY: ntdll is resident for the lifetime of this process. Resolve only
    // NtQuerySystemInformation with the Windows SDK calling convention.
    unsafe {
        let dll = GetModuleHandleW(w!("ntdll.dll"));
        if dll.is_null() {
            return None;
        }
        let address = GetProcAddress(dll, s!("NtQuerySystemInformation"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            Query,
        >(address))
    }
}

#[derive(Default)]
pub(super) struct Reader {
    buf: Vec<u64>,
    legacy: bool,
}

impl Reader {
    pub fn read(&mut self, names: &[Vec<u16>]) -> Option<HashSet<(u32, u64)>> {
        if !self.legacy {
            if let Some(ids) = self.basic(names) {
                return Some(ids);
            }
            self.legacy = true;
            self.buf = vec![];
        }
        super::fallback(names)
    }

    fn basic(&mut self, names: &[Vec<u16>]) -> Option<HashSet<(u32, u64)>> {
        let query = query()?;
        if self.buf.is_empty() {
            self.buf.resize(8192, 0);
        }
        for _ in 0..3 {
            let mut used = 0u32;
            let capacity = self.buf.len() * 8;
            // SAFETY: aligned initialized storage with the indicated byte capacity,
            // a writable count and no outstanding references to its contents.
            let status = unsafe {
                query(
                    BASIC_PROCESS_INFORMATION,
                    self.buf.as_mut_ptr().cast(),
                    capacity as u32,
                    &mut used,
                )
            };
            if status == LENGTH_MISMATCH {
                let want = (used as usize + 16384).max(capacity * 2);
                if want > 4 * 1024 * 1024 {
                    return None;
                }
                self.buf.resize(want.div_ceil(8), 0);
                continue;
            }
            if status != 0 || used as usize > capacity {
                return None;
            }
            // SAFETY: the initialized byte range fits within the backing storage.
            let bytes = unsafe {
                std::slice::from_raw_parts(self.buf.as_ptr().cast::<u8>(), used as usize)
            };
            return parse(bytes, names);
        }
        None
    }
}

fn parse(buf: &[u8], names: &[Vec<u16>]) -> Option<HashSet<(u32, u64)>> {
    let mut ids = HashSet::new();
    let mut offset = 0;
    loop {
        let row = buf.get(offset..)?;
        let header = row.get(..size_of::<Entry>())?;
        // SAFETY: the header fits and Entry consists only of integers.
        let e = unsafe { header.as_ptr().cast::<Entry>().read_unaligned() };
        let size = if e.next == 0 {
            row.len()
        } else {
            e.next as usize
        };
        if size < header.len() || size > row.len() || e.length > e.capacity || e.length % 2 != 0 {
            return None;
        }
        if e.length != 0 {
            let start = e.address.checked_sub(buf.as_ptr() as usize)?;
            let end = start.checked_add(e.length as usize)?;
            if start < offset + header.len() || end > offset + size {
                return None;
            }
            let image = buf.get(start..end)?;
            if names.iter().any(|n| {
                n.len() * 2 == image.len()
                    && n.iter().zip(image.as_chunks::<2>().0).all(|(&a, bytes)| {
                        let b = u16::from_le_bytes(*bytes);
                        a == b || (a < 128 && b < 128 && (a as u8).eq_ignore_ascii_case(&(b as u8)))
                    })
            }) {
                ids.insert((u32::try_from(e.pid).ok()?, e.sequence));
            }
        }
        if e.next == 0 {
            return Some(ids);
        }
        offset += size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_short_overlapping_or_out_of_range_records() {
        let mut row = vec![0u8; size_of::<Entry>()];
        assert!(parse(&row[1..], &[]).is_none());
        row[0] = 1;
        assert!(parse(&row, &[]).is_none());
        row[0] = 0;
        row[std::mem::offset_of!(Entry, length)] = 4;
        row[std::mem::offset_of!(Entry, capacity)] = 4;
        assert!(parse(&row, &[]).is_none());
    }

    #[test]
    #[ignore = "compare Windows basic and Toolhelp names for this test process"]
    fn local_rule_snapshot() {
        let me = std::env::current_exe().unwrap();
        let names = [me
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .encode_utf16()
            .collect()];
        let pid = std::process::id();
        let mut reader = Reader::default();
        let basic = reader.read(&names).unwrap();
        println!(
            "legacy={} bytes={} matches={}",
            reader.legacy,
            reader.buf.len() * 8,
            basic.len()
        );
        assert!(basic.iter().any(|&(p, _)| p == pid));
        assert!(super::super::fallback(&names).unwrap().contains(&(pid, 0)));
        let mut samples = [vec![], vec![]];
        for _ in 0..32 {
            let start = std::time::Instant::now();
            assert!(reader.read(&names).is_some());
            samples[0].push(start.elapsed().as_micros());
            let start = std::time::Instant::now();
            assert!(super::super::fallback(&names).is_some());
            samples[1].push(start.elapsed().as_micros());
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        for (name, times) in ["default", "toolhelp"].iter().zip(&mut samples) {
            times.sort_unstable();
            println!("{name}: median={} us p95={} us", times[16], times[30]);
        }
    }
}
