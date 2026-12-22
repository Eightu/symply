//! System channel only. No log writes, shell commands, ETW sessions or hardware access.
use crate::telemetry::{Event, Snapshot};
use chrono::{DateTime, Local, Utc};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::Arc,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, GetLastError,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::{
            EventLog::*,
            Threading::{
                CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    },
    core::w,
};

const PROVIDER: &str = "Microsoft-Windows-WHEA-Logger";
const LIMIT: usize = 512;
const BAD_DATA: u32 = 13;

fn field<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children().find(|n| n.has_tag_name(name))?.text()
}

fn timestamp(system: roxmltree::Node<'_, '_>) -> Option<i64> {
    let date = system
        .children()
        .find(|n| n.has_tag_name("TimeCreated"))?
        .attribute("SystemTime")?;
    Some(DateTime::parse_from_rfc3339(date).ok()?.timestamp())
}

// Only retain allowlisted numeric fields. XML, host, path, raw CPER and SID never enter the UI.
fn parse(xml: &str) -> Option<Event> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    let system = root.children().find(|n| n.has_tag_name("System"))?;
    if system
        .children()
        .find(|n| n.has_tag_name("Provider"))?
        .attribute("Name")?
        != PROVIDER
    {
        return None;
    }
    let id = field(system, "EventID")?.parse().ok()?;
    let record = field(system, "EventRecordID")?.parse().ok()?;
    let time = timestamp(system)?;
    let clock = DateTime::<Utc>::from_timestamp(time, 0)?
        .with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S %:z")
        .to_string();
    let number = |name: &str| -> Option<u32> {
        let mut fields = root
            .children()
            .filter(|n| n.has_tag_name("EventData"))
            .flat_map(|n| n.children())
            .filter(|n| {
                n.has_tag_name("Data")
                    && n.attribute("Name")
                        .is_some_and(|s| s.eq_ignore_ascii_case(name))
            });
        let field = fields.next()?;
        if fields.next().is_some() || field.children().count() != 1 {
            return None;
        }
        let raw = field.text()?.trim();
        if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()
        } else {
            if !raw.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            raw.parse().ok()
        }
    };
    let source = match id {
        18 | 19 | 28 | 29 => "处理器",
        16 | 17 | 24..=27 | 40..=45 => "设备",
        22 | 23 | 46..=49 => "内存",
        _ => "其他",
    };
    // Event manifest pairs, not the generic Event Log warning/error level.
    let severity = match id {
        2 | 17 | 19 | 21 | 23 | 25 | 27 | 28 | 41 | 43 | 45 | 47 | 49 => "已更正",
        1 | 16 | 18 | 20 | 22 | 24 | 26 | 29 | 40 | 42 | 44 | 46 | 48 => "未更正",
        _ => "未分类",
    };
    let apic = number("ApicId").filter(|value| *value != u32::MAX);
    let mut parts = vec![];
    if let Some(bank) = number("MCABank") {
        parts.push(format!("MCA Bank {bank}"))
    }
    if let Some(kind) = number("ErrorType") {
        parts.push(format!("ErrorType {kind}"))
    }
    if parts.is_empty() {
        parts.push("未提供更多可识别字段".to_owned())
    }
    Some(Event {
        time,
        clock,
        id,
        record,
        source,
        severity,
        apic,
        detail: parts.join("  ·  "),
    })
}

// Evt handles are thread-affine and require EvtClose, not CloseHandle.
struct Log(EVT_HANDLE);
impl Drop for Log {
    fn drop(&mut self) {
        // SAFETY: each nonzero handle is wrapped exactly once on the owning thread.
        unsafe {
            EvtClose(self.0);
        }
    }
}
impl Log {
    fn checked(h: EVT_HANDLE) -> Result<Self, u32> {
        if h == 0 {
            // SAFETY: immediately after the failing Event Log call.
            Err(unsafe { GetLastError() })
        } else {
            Ok(Self(h))
        }
    }
    fn query(xpath: *const u16, direction: u32) -> Result<Self, u32> {
        // SAFETY: callers supply static NUL-terminated literals; session 0 is local.
        Self::checked(unsafe { EvtQuery(0, w!("System"), xpath, EvtQueryChannelPath | direction) })
    }
    fn next(&self) -> Result<Option<Self>, u32> {
        let mut h = 0;
        let mut n = 0;
        // SAFETY: one writable result slot and count; no pointer is retained.
        unsafe {
            if EvtNext(self.0, 1, &mut h, 3000, 0, &mut n) == 0 {
                return match GetLastError() {
                    ERROR_NO_MORE_ITEMS => Ok(None),
                    e => Err(e),
                };
            }
        }
        Self::checked(h).map(Some)
    }
    fn xml(&self, buf: &mut Vec<u16>) -> Result<String, u32> {
        loop {
            let mut bytes = 0;
            // SAFETY: capacity passed in bytes covers initialized UTF-16 storage.
            unsafe {
                if EvtRender(
                    0,
                    self.0,
                    EvtRenderEventXml,
                    (buf.len() * 2) as u32,
                    buf.as_mut_ptr().cast(),
                    &mut bytes,
                    null_mut(),
                ) != 0
                {
                    let units = buf.get(..bytes as usize / 2).ok_or(BAD_DATA)?;
                    return String::from_utf16(units.strip_suffix(&[0]).unwrap_or(units))
                        .map_err(|_| BAD_DATA);
                }
                let err = GetLastError();
                if err != ERROR_INSUFFICIENT_BUFFER
                    || bytes > 1024 * 1024
                    || bytes as usize <= buf.len() * 2
                {
                    return Err(err);
                }
            }
            buf.resize((bytes as usize).div_ceil(2), 0);
        }
    }
}

// The most recent retained kernel start is a boundary for comparison only.
// A missing record, a cleared channel or conflicting clocks cannot certify history.
pub fn last_start() -> Option<(i64, u64)> {
    let entry = Log::query(
        w!("*[System[Provider[@Name='Microsoft-Windows-Kernel-General'] and EventID=12]]"),
        EvtQueryReverseDirection,
    )
    .ok()?
    .next()
    .ok()??;
    let xml = entry.xml(&mut vec![0; 4096]).ok()?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let system = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("System"))?;
    Some((
        timestamp(system)?,
        field(system, "EventRecordID")?.parse().ok()?,
    ))
}

fn history() -> Result<Snapshot, u32> {
    let mut buf = vec![0; 4096];
    let oldest = Log::query(w!("*"), EvtQueryForwardDirection)?
        .next()?
        .ok_or(ERROR_NO_MORE_ITEMS)?;
    let xml = oldest.xml(&mut buf)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|_| BAD_DATA)?;
    let first = doc
        .descendants()
        .find(|n| n.has_tag_name("System"))
        .and_then(timestamp)
        .ok_or(BAD_DATA)?;
    let query = Log::query(
        w!(
            "*[System[Provider[@Name='Microsoft-Windows-WHEA-Logger'] and TimeCreated[timediff(@SystemTime) <= 604800000]]]"
        ),
        EvtQueryReverseDirection,
    )?;
    let mut rows = Vec::new();
    let mut partial = false;
    for i in 0..=LIMIT {
        let Some(row) = query.next()? else { break };
        if i == LIMIT {
            partial = true;
            break;
        }
        match row.xml(&mut buf).ok().and_then(|xml| parse(&xml)) {
            Some(entry) => rows.push(entry),
            None => partial = true,
        }
    }
    Ok(Snapshot::new(Utc::now().timestamp(), first, rows, partial))
}

fn signal() -> Result<OwnedHandle, u32> {
    // SAFETY: unnamed auto-reset event; ownership transfers only on success.
    unsafe {
        let h = CreateEventW(null(), 0, 0, null());
        if h.is_null() {
            return Err(GetLastError());
        }
        Ok(OwnedHandle::from_raw_handle(h))
    }
}
fn subscribe(notify: &OwnedHandle) -> Result<Log, u32> {
    // SAFETY: both literals are static NUL-terminated UTF-16 strings.
    unsafe {
        follow(
            notify,
            w!("System"),
            w!("*[System[Provider[@Name='Microsoft-Windows-WHEA-Logger']]]"),
        )
    }
}

// SAFETY: channel and xpath must point to NUL-terminated strings for the duration of EvtSubscribe.
unsafe fn follow(notify: &OwnedHandle, channel: *const u16, xpath: *const u16) -> Result<Log, u32> {
    // SAFETY: the caller keeps the event alive until Log is dropped. There is no callback.
    let subscription = Log::checked(unsafe {
        EvtSubscribe(
            0,
            notify.as_raw_handle(),
            channel,
            xpath,
            0,
            null(),
            None,
            EvtSubscribeToFutureEvents | EvtSubscribeStrict,
        )
    })?;
    // Windows only arms the signal after the initial enumeration reaches
    // ERROR_NO_MORE_ITEMS. History is queried next, including any rows drained here.
    for _ in 0..=LIMIT {
        if subscription.next()?.is_none() {
            return Ok(subscription);
        }
    }
    Err(ERROR_MORE_DATA)
}

pub struct Monitor(Arc<OwnedHandle>);
impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: the worker owns another reference until the wait has returned.
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }
}
impl Monitor {
    pub fn start(mut send: impl FnMut(Snapshot) + Send + 'static) -> Result<Self, u32> {
        let stop = Arc::new(signal()?);
        let cancel = stop.clone();
        std::thread::Builder::new()
            .name("whea".into())
            .spawn(move || {
                if let Err(e) = watch(&cancel, &mut send) {
                    send(Snapshot::failure(e))
                }
            })
            .map_err(|_| 8u32)?;
        Ok(Self(stop))
    }
}

// Subscribe *before* each bounded history read. A notification invalidates the whole
// snapshot. Replacing the subscription and replaying the window also covers events
// arriving in the handover gap, clears and a burst of duplicate notifications.
fn watch(stop: &OwnedHandle, send: &mut impl FnMut(Snapshot)) -> Result<(), u32> {
    loop {
        let ready = signal()?;
        let subscription = subscribe(&ready);
        let mut snapshot = history()?;
        snapshot.listening = subscription.is_ok();
        let timeout = snapshot.next_change().unwrap_or(INFINITE);
        send(snapshot);
        if subscription.is_err() {
            return Ok(());
        }
        let handles = [stop.as_raw_handle(), ready.as_raw_handle()];
        // SAFETY: both events remain owned here for the whole wait. Cancellation has priority.
        let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) };
        match result {
            WAIT_OBJECT_0 => return Ok(()),
            WAIT_TIMEOUT => {}
            1 => {
                // Bound work under an event storm; never poll an idle channel.
                // SAFETY: stop lives through this wait.
                if unsafe { WaitForSingleObject(handles[0], 1000) } == WAIT_OBJECT_0 {
                    return Ok(());
                }
            }
            // SAFETY: immediately following a failed wait.
            _ => return Err(unsafe { GetLastError() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_only() {
        let xml = r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event"><System><Provider Name="Microsoft-Windows-WHEA-Logger"/><EventID>19</EventID><EventRecordID>801</EventRecordID><TimeCreated SystemTime="2025-01-01T00:00:00.0000000Z"/><Computer>secret</Computer></System><EventData><Data Name="ApicId">0x2A</Data><Data Name="MCABank">6</Data><Data Name="RawData">secret</Data></EventData></Event>"#;
        let e = parse(xml).unwrap();
        assert_eq!(
            (e.time, e.record, e.apic, e.severity),
            (1735689600, 801, Some(42), "已更正")
        );
        assert!(!format!("{e:?}").contains("secret"));
        for raw in [
            "0xffffffff",
            "4294967296",
            "+4",
            "-1",
            "0x+1",
            "0x",
            "",
            "0X100000000",
        ] {
            assert_eq!(parse(&xml.replace("0x2A", raw)).unwrap().apic, None);
        }
        let duplicate = xml.replace("0x2A", r#"11</Data><Data Name="apicid">12"#);
        assert_eq!(parse(&duplicate).unwrap().apic, None);
        assert_eq!(
            parse(&xml.replace("EventData", "UserData")).unwrap().apic,
            None
        );
        assert_eq!(parse(&xml.replace("0x2A", "0")).unwrap().apic, Some(0));
        let unknown = parse(&xml.replace(">19<", ">9000<").replace("0x2A", "bad")).unwrap();
        assert_eq!((unknown.severity, unknown.apic), ("未分类", None));
        assert!(parse(&xml.replace(PROVIDER, "other")).is_none());
        assert!(parse("<broken").is_none());
        for (id, source, level) in [
            (2, "其他", "已更正"),
            (17, "设备", "已更正"),
            (18, "处理器", "未更正"),
            (26, "设备", "未更正"),
            (28, "处理器", "已更正"),
            (29, "处理器", "未更正"),
            (47, "内存", "已更正"),
            (3, "其他", "未分类"),
        ] {
            let input = xml
                .replace(">19<", &format!(">{id}<"))
                .replace("ApicId", "not-a-field");
            let event = parse(&input).unwrap();
            assert_eq!(
                (event.source, event.severity, event.apic),
                (source, level, None)
            );
        }
    }

    #[test]
    #[ignore = "reads local WHEA history, kernel start and current processor topology"]
    fn local_association() {
        let snapshot = history().unwrap();
        let started = std::time::Instant::now();
        let index = crate::association::Index::local();
        let lookup = started.elapsed();
        let selected = crate::telemetry::select(&snapshot.rows, snapshot.now, 2, 0, 0);
        let mapped = crate::association::analyze(&selected, Some(&index));
        assert_eq!(mapped.rows.len(), selected.len());
        println!("lookup={lookup:?} {}", mapped.summary);
        for core in &mapped.cores {
            println!(
                "{} current={} reference={} {}",
                core.name, core.current, core.reference, core.threads
            );
        }
        for (event, row) in selected.iter().zip(&mapped.rows) {
            println!(
                "event={} apic={} {} {}",
                event.id, row.apic, row.location, row.basis
            );
        }
    }

    #[test]
    #[ignore = "reads local Windows System log, without generating hardware errors"]
    fn local_subscription() {
        let ready = signal().unwrap();
        let _sub = subscribe(&ready).unwrap();
        let snapshot = history().unwrap();
        println!(
            "coverage={} partial={} windows={:?}",
            snapshot.now - snapshot.first,
            snapshot.partial,
            crate::telemetry::WINDOWS.map(|range| snapshot
                .rows
                .iter()
                .filter(|e| e.time >= snapshot.now - range)
                .count())
        );
        assert!(snapshot.rows.len() <= LIMIT);
        // Retained records must be enumerated immediately. The event object
        // only notifies about records arriving after this subscription.
        if !snapshot.rows.is_empty() {
            let replay = signal().unwrap();
            // SAFETY: this pull subscription borrows the event until the log is dropped.
            let log = Log::checked(unsafe {
                EvtSubscribe(
                    0, replay.as_raw_handle(), w!("System"),
                    w!("*[System[Provider[@Name='Microsoft-Windows-WHEA-Logger'] and TimeCreated[timediff(@SystemTime) <= 604800000]]]"),
                    0, null(), None, EvtSubscribeStartAtOldestRecord | EvtSubscribeStrict,
                )
            }).unwrap();
            let record = log.next().unwrap().expect("expected retained event");
            let xml = record.xml(&mut vec![0; 4096]).unwrap();
            assert!(parse(&xml).is_some());
            println!("retained WHEA event enumerated and parsed");
        }
        let stop = signal().unwrap();
        // SAFETY: local event remains alive for the test.
        unsafe {
            SetEvent(stop.as_raw_handle());
        }
        let mut delivered = 0;
        watch(&stop, &mut |s| {
            assert!(s.listening);
            delivered += 1
        })
        .unwrap();
        assert_eq!(delivered, 1);
        // The actual worker must leave its wait promptly after a tray pause.
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = Monitor::start(move |s| {
            let _ = tx.send(s.listening);
        })
        .unwrap();
        let timeout = std::time::Duration::from_secs(5);
        assert!(rx.recv_timeout(timeout).unwrap());
        drop(worker);
        assert!(matches!(
            rx.recv_timeout(timeout),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}

#[test]
#[ignore = "Windows only: launches Get-Date once and requires the Windows PowerShell event channel"]
fn native_notification() {
    let notify = signal().unwrap();
    // SAFETY: this test observes engine-start notifications only, never their payload.
    let subscription = unsafe {
        follow(
            &notify,
            w!("Windows PowerShell"),
            w!("*[System[EventID=400]]"),
        )
    }
    .unwrap();
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    )
    .creation_flags(0x08000000)
    .args(["-NoProfile", "-NonInteractive", "-Command", "Get-Date"])
    .stdout(std::process::Stdio::null())
    .status()
    .unwrap();
    assert!(status.success());
    // SAFETY: notify is live for the duration of this wait.
    assert_eq!(
        unsafe { WaitForSingleObject(notify.as_raw_handle(), 12000) },
        WAIT_OBJECT_0
    );
    assert!(subscription.next().unwrap().is_some());
}
