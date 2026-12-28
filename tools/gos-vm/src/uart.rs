//! Polled 16550 UART. The kernel never enables UART interrupts, so none are
//! generated.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LSR_DATA_READY: u8 = 0x01;
const LSR_TX_EMPTY: u8 = 0x60;
const LCR_DLAB: u8 = 0x80;

#[derive(Default)]
pub struct Uart {
    ier: u8,
    lcr: u8,
    mcr: u8,
    scratch: u8,
    divisor: [u8; 2],
    rx: Arc<Mutex<VecDeque<u8>>>,
    tx: Option<Sender<u8>>,
}

impl Uart {
    /// Transmitted bytes go to `sink` from a separate thread, so slow host I/O
    /// never stalls the guest.
    pub fn with_sink(sink: impl FnMut(&[u8]) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || drain(rx, sink));
        Uart { tx: Some(tx), ..Uart::default() }
    }

    /// Serve this port to one TCP client at a time. Output is discarded while
    /// nobody is connected.
    pub fn tcp(addr: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let client: Arc<Mutex<Option<TcpStream>>> = Arc::default();
        let writer = client.clone();
        let uart = Uart::with_sink(move |bytes| {
            let mut slot = writer.lock().unwrap();
            if slot.as_mut().is_some_and(|s| s.write_all(bytes).is_err()) {
                *slot = None;
            }
        });
        let rx = uart.rx.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let Ok(mut reader) = stream.try_clone() else { continue };
                *client.lock().unwrap() = Some(stream);
                let mut buf = [0u8; 1024];
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    rx.lock().unwrap().extend(&buf[..n]);
                }
                *client.lock().unwrap() = None;
            }
        });
        Ok(uart)
    }

    pub fn read(&mut self, reg: u16) -> u8 {
        let dlab = self.lcr & LCR_DLAB != 0;
        match reg {
            0 | 1 if dlab => self.divisor[reg as usize],
            0 => self.rx.lock().unwrap().pop_front().unwrap_or(0),
            1 => self.ier,
            2 => 0x01, // no interrupt pending
            3 => self.lcr,
            4 => self.mcr,
            5 => {
                let ready = !self.rx.lock().unwrap().is_empty();
                LSR_TX_EMPTY | if ready { LSR_DATA_READY } else { 0 }
            }
            6 => 0xB0, // carrier, DSR and CTS asserted
            _ => self.scratch,
        }
    }

    pub fn write(&mut self, reg: u16, val: u8) {
        let dlab = self.lcr & LCR_DLAB != 0;
        match reg {
            0 | 1 if dlab => self.divisor[reg as usize] = val,
            0 if self.mcr & 0x10 != 0 => self.rx.lock().unwrap().push_back(val), // loopback
            0 => {
                if let Some(tx) = &self.tx {
                    let _ = tx.send(val);
                }
            }
            1 => self.ier = val,
            3 => self.lcr = val,
            4 => self.mcr = val,
            7 => self.scratch = val,
            _ => {}
        }
    }
}

fn drain(rx: Receiver<u8>, mut sink: impl FnMut(&[u8])) {
    let mut buf = Vec::with_capacity(4096);
    while let Ok(first) = rx.recv() {
        buf.push(first);
        while buf.len() < 4096 {
            match rx.try_recv() {
                Ok(b) => buf.push(b),
                Err(_) => break,
            }
        }
        sink(&buf);
        buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisor_latch_does_not_leak_into_output() {
        let (tx, rx) = mpsc::channel();
        let mut u = Uart::with_sink(move |b| tx.send(b.to_vec()).unwrap());
        u.write(3, 0x80);
        u.write(0, 0x01);
        u.write(1, 0x00);
        u.write(3, 0x03);
        u.write(0, b'G');
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), b"G");
        assert_eq!(u.read(5), LSR_TX_EMPTY);
    }

    #[test]
    fn tcp_round_trip() {
        // Reserve a free port, then hand it over.
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut u = Uart::tcp(addr).unwrap();
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(b"k").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while u.read(5) & LSR_DATA_READY == 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(u.read(0), b'k');
        u.write(0, b'!');
        let mut got = [0];
        c.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"!");
    }
}
