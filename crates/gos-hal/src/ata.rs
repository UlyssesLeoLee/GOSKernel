//! ATA disk on the primary channel, by programmed I/O with 28-bit addresses.

use x86_64::instructions::port::Port;

const DATA: u16 = 0x1F0;
const COUNT: u16 = 0x1F2;
const LBA_LOW: u16 = 0x1F3;
const DRIVE: u16 = 0x1F6;
const STATUS: u16 = 0x1F7;
const CONTROL: u16 = 0x3F6;
const PIC_SLAVE_MASK: u16 = 0xA1;

const BUSY: u8 = 0x80;
const REQUEST: u8 = 0x08;
const FAILED: u8 = 0x21; // device fault or error

/// About a second on hardware, where one port read takes a microsecond.
const PATIENCE: u32 = 1_000_000;

pub const SECTOR: usize = 512;

fn inb(port: u16) -> u8 {
    // SAFETY: the ports named above; reading them touches no memory.
    unsafe { Port::new(port).read() }
}

fn outb(port: u16, value: u8) {
    // SAFETY: as in `inb`.
    unsafe { Port::new(port).write(value) }
}

pub struct Ata {
    slave: bool,
    sectors: u32,
}

impl Ata {
    /// Find a disk on the primary channel.
    pub fn open(slave: bool) -> Option<Self> {
        outb(CONTROL, 0x02); // this driver polls
        outb(PIC_SLAVE_MASK, inb(PIC_SLAVE_MASK) | 0x40);
        let mut disk = Ata { slave, sectors: 0 };
        disk.command(0, 0xEC)?;
        if inb(LBA_LOW + 1) != 0 || inb(LBA_LOW + 2) != 0 {
            return None; // a CD drive, not a disk
        }
        let mut id = [0; SECTOR];
        disk.receive(&mut id)?;
        disk.sectors = u32::from_le_bytes([id[120], id[121], id[122], id[123]]);
        (disk.sectors > 0).then_some(disk)
    }

    pub fn sectors(&self) -> u32 {
        self.sectors
    }

    /// Status once the drive is done, or `None` on failure or absence.
    fn wait(&self) -> Option<u8> {
        for _ in 0..PATIENCE {
            match inb(STATUS) {
                0 | 0xFF => return None,
                s if s & BUSY != 0 => core::hint::spin_loop(),
                s => return (s & FAILED == 0).then_some(s),
            }
        }
        None
    }

    fn command(&self, lba: u32, command: u8) -> Option<()> {
        outb(DRIVE, 0xE0 | u8::from(self.slave) << 4 | (lba >> 24) as u8 & 0x0F);
        // The new drive's status is valid 400 ns after selecting it.
        let status = (0..5).map(|_| inb(STATUS)).last()?;
        if status == 0 || status == 0xFF {
            return None;
        }
        self.wait()?;
        outb(COUNT, 1);
        for (i, byte) in lba.to_le_bytes().into_iter().take(3).enumerate() {
            outb(LBA_LOW + i as u16, byte);
        }
        outb(STATUS, command);
        Some(())
    }

    fn receive(&self, data: &mut [u8; SECTOR]) -> Option<()> {
        (self.wait()? & REQUEST != 0).then_some(())?;
        let mut port = Port::<u32>::new(DATA);
        for word in data.chunks_exact_mut(4) {
            // SAFETY: the drive has announced 512 bytes.
            word.copy_from_slice(&unsafe { port.read() }.to_le_bytes());
        }
        Some(())
    }

    pub fn read(&mut self, lba: u32, data: &mut [u8; SECTOR]) -> bool {
        lba < self.sectors && self.command(lba, 0x20).and_then(|()| self.receive(data)).is_some()
    }

    pub fn write(&mut self, lba: u32, data: &[u8; SECTOR]) -> bool {
        let sent = || {
            self.command(lba, 0x30)?;
            (self.wait()? & REQUEST != 0).then_some(())?;
            let mut port = Port::<u32>::new(DATA);
            for word in data.chunks_exact(4) {
                // SAFETY: the drive waits for 512 bytes.
                unsafe { port.write(u32::from_le_bytes([word[0], word[1], word[2], word[3]])) };
            }
            self.wait()
        };
        lba < self.sectors && sent().is_some()
    }

    /// Empty the drive's own cache.
    pub fn flush(&mut self) -> bool {
        self.command(0, 0xE7).and_then(|()| self.wait()).is_some()
    }
}
