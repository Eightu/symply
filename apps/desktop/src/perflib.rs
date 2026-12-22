//! Fixed-size local PerfLib v2 queries. Each handle stays on its opening thread.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{Win32::System::Performance::*, core::GUID};

const UNAVAILABLE: &str = "不可用";

#[repr(C, align(8))]
struct Counter<const L: usize> {
    id: PERF_COUNTER_IDENTIFIER,
    name: [u16; L],
}

impl<const L: usize> Counter<L> {
    fn new(set: GUID, counter: u32, name: [u16; L]) -> Self {
        Self {
            id: PERF_COUNTER_IDENTIFIER {
                CounterSetGuid: set,
                Size: size_of::<Self>() as u32,
                CounterId: counter,
                ..Default::default()
            },
            name,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Block {
    header: PERF_COUNTER_HEADER,
    data: PERF_COUNTER_DATA,
    value: u64,
}

impl Block {
    fn valid(&self, width: u32) -> bool {
        self.header.dwStatus == 0
            && self.header.dwType == PERF_SINGLE_COUNTER
            && self.header.dwSize as usize == size_of::<Self>()
            && self.data.dwDataSize == width
            && self.data.dwSize == 16
    }
}

#[repr(C)]
struct Response<const N: usize> {
    header: PERF_DATA_HEADER,
    blocks: [Block; N],
}

impl<const N: usize> Response<N> {
    fn empty() -> Self {
        Self {
            header: PERF_DATA_HEADER::default(),
            blocks: [Block::default(); N],
        }
    }

    fn decode(&self, bytes: u32, width: u32) -> Option<[u64; N]> {
        if bytes as usize != size_of::<Self>()
            || self.header.dwTotalSize != bytes
            || self.header.dwNumCounters as usize != N
            || !self.blocks.iter().all(|b| b.valid(width))
        {
            return None;
        }
        // DWORD values occupy the low bytes of a padded 8-byte slot on Windows.
        Some(self.blocks.map(|b| {
            if width == 4 {
                b.value as u32 as u64
            } else {
                b.value
            }
        }))
    }
}

pub struct Query<const N: usize> {
    query: *mut c_void,
    width: u32,
}

impl<const N: usize> Query<N> {
    // Both providers expose instance 0. Require its exact name too, and use
    // the UTF-16 length padded to a multiple of four code units for PerfLib.
    pub fn open<const L: usize>(
        set: GUID,
        instance: &str,
        counters: [u32; N],
        width: u32,
    ) -> Result<Self, &'static str> {
        let mut name = [0; L];
        if instance.encode_utf16().count() >= L || !matches!(width, 4 | 8) {
            return Err(UNAVAILABLE);
        }
        for (dst, src) in name.iter_mut().zip(instance.encode_utf16()) {
            *dst = src;
        }
        let mut query = null_mut();
        // SAFETY: null selects the local machine. A successful call transfers
        // one live query to Query, including on subsequent setup failures.
        if unsafe { PerfOpenQueryHandle(null(), &mut query) } != 0 {
            return Err(UNAVAILABLE);
        }
        let meter = Self { query, width };
        let mut ids = counters.map(|id| Counter::new(set, id, name));
        let size = size_of_val(&ids) as u32;
        let mut used = 0;
        // SAFETY: contiguous, writable, 8-byte aligned identifier blocks with
        // terminated UTF-16 names. Windows copies them during PerfAddCounters.
        let added = unsafe { PerfAddCounters(query, ids.as_mut_ptr().cast(), size) };
        if added != 0 || ids.iter().any(|c| c.id.Status != 0) {
            return Err(UNAVAILABLE);
        }
        // SAFETY: same buffer capacity and live query. Confirm the order of
        // returned data before interpreting the fixed-size response below.
        let status =
            unsafe { PerfQueryCounterInfo(query, ids.as_mut_ptr().cast(), size, &mut used) };
        if status != 0
            || used != size
            || ids.iter().enumerate().any(|(i, c)| {
                c.id.Status != 0
                    || c.id.Size as usize != size_of::<Counter<L>>()
                    || c.id.InstanceId != 0
                    || c.name != name
                    || c.id.Index != i as u32
                    || c.id.CounterId != counters[i]
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(meter)
    }

    pub fn read(&mut self) -> Option<[u64; N]> {
        let mut response = Response::<N>::empty();
        let mut used = 0;
        // SAFETY: this thread owns the query. Response is an initialized C
        // layout containing only integers, with its exact capacity passed in.
        let status = unsafe {
            PerfQueryCounterData(
                self.query,
                std::ptr::from_mut(&mut response).cast(),
                size_of::<Response<N>>() as u32,
                &mut used,
            )
        };
        if status == 0 {
            response.decode(used, self.width)
        } else {
            None
        }
    }
}

impl<const N: usize> Drop for Query<N> {
    fn drop(&mut self) {
        // SAFETY: the query was opened successfully and is closed exactly once.
        unsafe {
            PerfCloseQueryHandle(self.query);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_truncated_wrong_or_failed_counters() {
        let mut response = Response::<2>::empty();
        let size = size_of::<Response<2>>() as u32;
        response.header.dwTotalSize = size;
        response.header.dwNumCounters = 2;
        for block in &mut response.blocks {
            block.header.dwType = PERF_SINGLE_COUNTER;
            block.header.dwSize = 32;
            block.data.dwSize = 16;
            block.data.dwDataSize = 8;
            block.value = 1234;
        }
        assert!(response.decode(size, 8).is_some());
        assert!(response.decode(size - 1, 8).is_none());
        response.blocks[1].header.dwStatus = 3;
        assert!(response.decode(size, 8).is_none());
        response.blocks[1].header.dwStatus = 0;
        response.blocks[0].data.dwDataSize = 4;
        assert!(response.decode(size, 8).is_none());
    }

    #[test]
    fn thermal_dword_ignores_padding_and_rejects_wrong_count() {
        let mut r = Response::<1>::empty();
        let size = size_of_val(&r) as u32;
        r.header.dwTotalSize = size;
        r.header.dwNumCounters = 1;
        let block = &mut r.blocks[0];
        block.header.dwType = PERF_SINGLE_COUNTER;
        block.header.dwSize = 32;
        block.data.dwSize = 16;
        block.data.dwDataSize = 4;
        block.value = (123u64 << 32) + 3332;
        assert_eq!(r.decode(size, 4), Some([3332]));
        assert_eq!(r.decode(size, 8), None);
        r.header.dwNumCounters = 2;
        assert_eq!(r.decode(size, 4), None);
    }
}
