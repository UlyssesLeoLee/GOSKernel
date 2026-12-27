//! CMOS clock, showing the host's local time.

#[derive(Default)]
pub struct Rtc {
    index: u8,
}

impl Rtc {
    pub fn read(&self, port: u16) -> u8 {
        if port == 0x70 {
            return 0xFF; // write-only
        }
        let [second, minute, hour, day, month, year] = local_time();
        match self.index {
            0x00 => second,
            0x02 => minute,
            0x04 => hour,
            0x07 => day,
            0x08 => month,
            0x09 => year,
            0x0A => 0x26, // running, no update in progress
            0x0B => 0x06, // binary, 24 hours
            0x0D => 0x80, // battery good
            _ => 0,
        }
    }

    pub fn write(&mut self, port: u16, val: u8) {
        if port == 0x70 {
            self.index = val & 0x7F;
        }
    }
}

/// Second, minute, hour, day, month, year of the century.
#[cfg(windows)]
fn local_time() -> [u8; 6] {
    // SAFETY: fills in the structure it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    [t.wSecond, t.wMinute, t.wHour, t.wDay, t.wMonth, t.wYear % 100].map(|v| v as u8)
}

#[cfg(unix)]
fn local_time() -> [u8; 6] {
    // SAFETY: `localtime_r` reads `now` and fills in `t`.
    let t = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        t
    };
    [t.tm_sec, t.tm_min, t.tm_hour, t.tm_mday, t.tm_mon + 1, t.tm_year % 100].map(|v| v as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_present() {
        let mut rtc = Rtc::default();
        let mut field = |index| {
            rtc.write(0x70, index);
            rtc.read(0x71)
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let year = 1970 + now / 31_556_952;
        assert!([year % 100, (year + 1) % 100, (year + 99) % 100].contains(&field(0x09).into()));
        assert!((1..=12).contains(&field(0x08)) && (1..=31).contains(&field(0x07)) && field(0x04) < 24);
        assert_eq!(field(0x0A) & 0x80, 0);
    }
}
