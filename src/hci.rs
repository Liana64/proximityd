use std::io;
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const BTPROTO_HCI: libc::c_int = 1;
const SOL_HCI: libc::c_int = 0;
const HCI_FILTER: libc::c_int = 2;
const HCI_COMMAND_PKT: u8 = 0x01;
const HCI_EVENT_PKT: u8 = 0x04;
const EVT_CMD_COMPLETE: u8 = 0x0e;
const ACL_LINK: u8 = 0x01;
const LE_LINK: u8 = 0x80;
const OP_READ_RSSI: u16 = 0x05 << 10 | 0x0005;
const STATUS_UNKNOWN_CONN: u8 = 0x02;
const HCI_LM_ENCRYPT: u32 = 0x0004;
const HCIGETCONNINFO: libc::c_ulong = 0x800448d5;

#[repr(C)]
struct SockaddrHci {
    hci_family: libc::sa_family_t,
    hci_dev: u16,
    hci_channel: u16,
}

#[repr(C)]
struct HciFilter {
    type_mask: u32,
    event_mask: [u32; 2],
    opcode: u16,
}

#[repr(C)]
#[derive(Default)]
struct ConnInfo {
    handle: u16,
    bdaddr: [u8; 6],
    kind: u8,
    out: u8,
    state: u16,
    link_mode: u32,
}

#[repr(C)]
struct ConnInfoReq {
    bdaddr: [u8; 6],
    kind: u8,
    info: ConnInfo,
}

pub enum Link {
    Rssi(i8),
    Down,
    Unencrypted,
}

pub struct Hci {
    fd: OwnedFd,
    bdaddr: [u8; 6],
    require_encryption: bool,
}

impl Hci {
    pub fn open(dev: u16, mac: &str, require_encryption: bool) -> io::Result<Self> {
        let raw = unsafe {
            libc::socket(
                libc::AF_BLUETOOTH,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                BTPROTO_HCI,
            )
        };
        check(raw)?;
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };

        let addr = SockaddrHci {
            hci_family: libc::AF_BLUETOOTH as libc::sa_family_t,
            hci_dev: dev,
            hci_channel: 0,
        };
        check(unsafe {
            libc::bind(
                fd.as_raw_fd(),
                std::ptr::from_ref(&addr).cast(),
                size_of::<SockaddrHci>() as libc::socklen_t,
            )
        })?;

        let filter = HciFilter {
            type_mask: 1 << HCI_EVENT_PKT,
            event_mask: [1 << EVT_CMD_COMPLETE, 0],
            opcode: OP_READ_RSSI.to_le(),
        };
        check(unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                SOL_HCI,
                HCI_FILTER,
                std::ptr::from_ref(&filter).cast(),
                size_of::<HciFilter>() as libc::socklen_t,
            )
        })?;

        let timeout = libc::timeval {
            tv_sec: 1,
            tv_usec: 0,
        };
        check(unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                std::ptr::from_ref(&timeout).cast(),
                size_of::<libc::timeval>() as libc::socklen_t,
            )
        })?;

        Ok(Self {
            fd,
            bdaddr: parse_bdaddr(mac)?,
            require_encryption,
        })
    }

    fn conn_info(&self) -> io::Result<ConnInfo> {
        let mut last = io::Error::from(io::ErrorKind::NotConnected);
        for kind in [LE_LINK, ACL_LINK] {
            let mut req = ConnInfoReq {
                bdaddr: self.bdaddr,
                kind,
                info: ConnInfo::default(),
            };
            if unsafe { libc::ioctl(self.fd.as_raw_fd(), HCIGETCONNINFO, &mut req) } >= 0 {
                return Ok(req.info);
            }
            last = io::Error::last_os_error();
        }
        Err(last)
    }

    pub fn probe(&self) -> io::Result<Link> {
        let info = match self.conn_info() {
            Ok(info) => info,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(Link::Down),
            Err(e) => return Err(e),
        };
        if self.require_encryption && info.link_mode & HCI_LM_ENCRYPT == 0 {
            return Ok(Link::Unencrypted);
        }
        self.read_rssi(info.handle)
    }

    fn drain(&self) {
        let mut buf = [0u8; 260];
        while unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                libc::MSG_DONTWAIT,
            )
        } > 0
        {}
    }

    fn read_rssi(&self, handle: u16) -> io::Result<Link> {
        self.drain();
        let opcode = OP_READ_RSSI.to_le_bytes();
        let bytes = handle.to_le_bytes();
        let cmd = [HCI_COMMAND_PKT, opcode[0], opcode[1], 2, bytes[0], bytes[1]];
        check(unsafe { libc::write(self.fd.as_raw_fd(), cmd.as_ptr().cast(), cmd.len()) } as i32)?;

        let mut buf = [0u8; 260];
        loop {
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            check(n as i32)?;
            if n >= 7
                && buf[0] == HCI_EVENT_PKT
                && buf[1] == EVT_CMD_COMPLETE
                && u16::from_le_bytes([buf[4], buf[5]]) == OP_READ_RSSI
            {
                match buf[6] {
                    0 if n >= 10 && u16::from_le_bytes([buf[7], buf[8]]) == handle => {
                        return Ok(Link::Rssi(buf[9] as i8))
                    }
                    0 => {}
                    STATUS_UNKNOWN_CONN => return Ok(Link::Down),
                    status => return Err(io::Error::other(format!("hci status {status:#04x}"))),
                }
            }
        }
    }
}

fn check(ret: libc::c_int) -> io::Result<()> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn parse_bdaddr(mac: &str) -> io::Result<[u8; 6]> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, format!("bad address {mac:?}"));
    let mut bdaddr = [0u8; 6];
    let mut octets = mac.split(':');
    for slot in bdaddr.iter_mut().rev() {
        *slot = octets
            .next()
            .and_then(|o| u8::from_str_radix(o, 16).ok())
            .ok_or_else(invalid)?;
    }
    octets.next().map_or(Ok(bdaddr), |_| Err(invalid()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bdaddr_is_little_endian() {
        assert_eq!(
            parse_bdaddr("AA:BB:CC:DD:EE:FF").unwrap(),
            [0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa]
        );
        assert!(parse_bdaddr("AA:BB").is_err());
        assert!(parse_bdaddr("AA:BB:CC:DD:EE:FF:00").is_err());
        assert!(parse_bdaddr("zz:BB:CC:DD:EE:FF").is_err());
    }
}
