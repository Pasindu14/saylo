use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_core::{PCWSTR, w};

#[derive(Clone, Default, PartialEq)]
pub struct Clock {
    pub time: String,
    pub date: String,
}

/// Current time and date in the user's own locale format, plus milliseconds until the next minute.
pub fn now() -> (Clock, u32) {
    let st = unsafe { GetLocalTime() };
    let mut buf = [0u16; 64];

    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut buf)) };
    let time = utf16(&buf, n);

    let n = unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&st), w!("ddd d"), Some(&mut buf), PCWSTR::null()) };
    let date = utf16(&buf, n);

    let elapsed = st.wSecond as u32 * 1000 + st.wMilliseconds as u32;
    // Small margin so the timer lands just after the minute flips, never just before.
    let wait = 60_000 - elapsed.min(59_999) + 40;
    (Clock { time, date }, wait)
}

fn utf16(buf: &[u16], len_with_nul: i32) -> String {
    let len = (len_with_nul.max(1) - 1) as usize;
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
}
