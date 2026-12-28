//! The battery-backed clock of the PC.

use x86_64::instructions::port::Port;

fn cmos(register: u8) -> u8 {
    // SAFETY: the CMOS index and data ports.  Bit 7 of the index masks NMIs; it stays 0.
    unsafe {
        Port::<u8>::new(0x70).write(register);
        Port::<u8>::new(0x71).read()
    }
}

/// Seconds since 1970 in the clock's own time zone, or 0 without a clock.
pub fn now() -> u64 {
    const FIELDS: [u8; 6] = [0x00, 0x02, 0x04, 0x07, 0x08, 0x09];
    let read = || FIELDS.map(cmos);
    // The registers change once a second; two equal readings are a whole one.
    let mut fields = read();
    for _ in 0..1000 {
        let again = read();
        if again == fields && cmos(0x0A) & 0x80 == 0 {
            break;
        }
        fields = again;
    }
    decode(fields, cmos(0x0B)).unwrap_or(0)
}

/// `fields`: second, minute, hour, day, month, year of the century.
pub fn decode(fields: [u8; 6], mode: u8) -> Option<u64> {
    let pm = fields[2] & 0x80 != 0 && mode & 0x02 == 0;
    let number = |b: u8| u64::from(if mode & 0x04 != 0 { b } else { (b >> 4) * 10 + (b & 0x0F) });
    let [second, minute, _, day, month, year] = fields.map(number);
    let mut hour = number(if mode & 0x02 == 0 { fields[2] & 0x7F } else { fields[2] });
    if mode & 0x02 == 0 {
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    if second > 59 || minute > 59 || hour > 23 || !(1..=31).contains(&day) || !(1..=12).contains(&month) || year > 99 {
        return None;
    }
    // Years counted from March 2000, so that a leap day ends its year.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year + 99, month + 9) };
    let from_march = (153 * m + 2) / 5 + day - 1;
    // 2000-03-01 is day 11017; January and February of 2000 lie before it.
    let days = if month > 2 {
        11_017 + 365 * y + y / 4 + from_march
    } else {
        // `y` was shifted up by a century minus the one year it lies back.
        11_017 + 365 * y + y / 4 + from_march - 36_525
    };
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}
