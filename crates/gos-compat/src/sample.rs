//! The two smallest programs that say something, one for each system.  The
//! kernel runs them while it starts to see that the sandbox works.

use alloc::vec;
use alloc::vec::Vec;

pub const LINUX_TEXT: &str = "hello from Linux\n";
pub const WINDOWS_TEXT: &str = "hello from Windows\r\n";

struct Image(Vec<u8>);

impl Image {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.0[at..at + bytes.len()].copy_from_slice(bytes);
    }
    fn put_all(&mut self, at: usize, values: &[(usize, u32)]) {
        for (offset, v) in values {
            self.put(at + offset, &v.to_le_bytes());
        }
    }
}

/// `write(1, text)`, then `exit_group(0)`.
pub fn linux() -> Vec<u8> {
    const BASE: u32 = 0x40_0000;
    let mut f = Image(vec![0; 0x100]);
    f.put(0, b"\x7FELF\x02\x01\x01");
    f.put(16, &[2, 0, 62, 0, 1]);
    f.put_all(0, &[(24, BASE + 0x80), (32, 64), (52, 64 | 56 << 16), (56, 1)]);
    // One segment: the whole file, to read and to execute.
    f.put_all(64, &[(0, 1), (4, 5), (16, BASE), (24, BASE), (32, 0x100), (40, 0x100), (48, 0x1000)]);
    #[rustfmt::skip]
    f.put(0x80, &[
        0xB8, 1, 0, 0, 0,                                // mov eax, 1
        0xBF, 1, 0, 0, 0,                                // mov edi, 1
        0xBE, 0xC0, 0, 0x40, 0,                          // mov esi, text
        0xBA, LINUX_TEXT.len() as u8, 0, 0, 0,           // mov edx, length
        0x0F, 0x05,                                      // syscall
        0xB8, 231, 0, 0, 0,                              // mov eax, 231
        0x31, 0xFF,                                      // xor edi, edi
        0x0F, 0x05,                                      // syscall
    ]);
    f.put(0xC0, LINUX_TEXT.as_bytes());
    f.0
}

/// `WriteFile(GetStdHandle(-11), text)`, then `ExitProcess(0)`.
pub fn windows() -> Vec<u8> {
    let mut f = Image(vec![0; 0x400]);
    f.put(0, b"MZ");
    f.put(0x3C, &[0x40]);
    f.put(0x40, b"PE\0\0\x64\x86\x01\0");
    f.put(0x40 + 20, &[0xF0, 0, 0x22, 0]);
    // The optional header; entry point and section at 0x1000.
    f.put(0x58, &[0x0B, 2]);
    f.put_all(0x58, &[(16, 0x1000), (24, 0x4000_0000), (28, 1), (32, 0x1000), (36, 0x200), (40, 6), (48, 6), (56, 0x2000), (60, 0x200)]);
    f.put_all(0x58, &[(68, 3), (72, 0x10_0000), (80, 0x1000), (88, 0x10_0000), (96, 0x1000), (108, 16)]);
    // Imports.
    f.put_all(0x58, &[(120, 0x1100), (124, 40)]);
    f.put(0x148, b".text");
    f.put_all(0x148, &[(8, 0x200), (12, 0x1000), (16, 0x200), (20, 0x200), (36, 0xE000_0020)]);
    #[rustfmt::skip]
    f.put(0x200, &[
        0x48, 0x83, 0xEC, 0x38,                          // sub rsp, 56
        0xB9, 0xF5, 0xFF, 0xFF, 0xFF,                    // mov ecx, -11
        0xFF, 0x15, 0x31, 1, 0, 0,                       // call [GetStdHandle]
        0x48, 0x89, 0xC1,                                // mov rcx, rax
        0x48, 0x8D, 0x15, 0xA7, 1, 0, 0,                 // lea rdx, text
        0x41, 0xB8, WINDOWS_TEXT.len() as u8, 0, 0, 0,   // mov r8d, length
        0x4C, 0x8D, 0x4C, 0x24, 0x30,                    // lea r9, [rsp+48]
        0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0,        // mov qword [rsp+32], 0
        0xFF, 0x15, 0x15, 1, 0, 0,                       // call [WriteFile]
        0x31, 0xC9,                                      // xor ecx, ecx
        0xFF, 0x15, 0x15, 1, 0, 0,                       // call [ExitProcess]
    ]);
    // The import table: one library, its names at 0x1160, addresses at 0x1140.
    f.put_all(0x300, &[(0, 0x1160), (12, 0x1130), (16, 0x1140)]);
    f.put(0x330, b"KERNEL32.dll");
    for (i, (at, name)) in [(0x1180, "GetStdHandle"), (0x1190, "WriteFile"), (0x11A0, "ExitProcess")].into_iter().enumerate() {
        f.put_all(0x340 + 8 * i, &[(0, at), (0x20, at)]);
        f.put(at as usize - 0xE00 + 2, name.as_bytes());
    }
    f.put(0x3C0, WINDOWS_TEXT.as_bytes());
    f.0
}
