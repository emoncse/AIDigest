//! Readiness and shutdown notifications for systemd (`Type=notify` units).
//!
//! systemd names its notification socket in `NOTIFY_SOCKET`. The gateway says
//! when it is serving, so that `systemctl start` returns only then and fails if
//! the gateway exits first, and when it begins to shut down, with how long that
//! may take. Outside systemd the variable is unset and nothing is sent.

use std::ffi::OsStr;
use std::io;
use std::time::Duration;

/// The gateway accepts connections. `status` shows in `systemctl status`.
pub fn ready(status: &str) {
    notify(&format!("READY=1\nSTATUS={status}"));
}

/// The gateway is draining connections and may need `within` to finish.
/// systemd waits that long even where it exceeds the unit's `TimeoutStopSec=`.
pub fn stopping(within: Duration) {
    notify(&format!("STOPPING=1\nEXTEND_TIMEOUT_USEC={}\nSTATUS=Draining connections", within.as_micros()));
}

fn notify(state: &str) {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    if let Err(error) = send(&socket, state) {
        tracing::warn!(%error, "could not notify systemd");
    }
}

/// Sends `state` as one datagram to the socket at `address`: a path, or an
/// abstract socket name written with a leading `@`.
#[cfg(unix)]
fn send(address: &OsStr, state: &str) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};

    let socket_address = match address.as_bytes() {
        [b'/', ..] => SocketAddr::from_pathname(address)?,
        #[cfg(target_os = "linux")]
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name)?,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("NOTIFY_SOCKET `{}` is not a Unix socket address", address.display()),
            ));
        }
    };
    UnixDatagram::unbound()?.send_to_addr(state.as_bytes(), &socket_address)?;
    Ok(())
}

#[cfg(not(unix))]
fn send(_address: &OsStr, _state: &str) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::os::unix::net::UnixDatagram;

    use super::*;

    fn receive(socket: &UnixDatagram) -> String {
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut buffer = [0_u8; 256];
        let length = socket.recv(&mut buffer).unwrap();
        String::from_utf8(buffer[..length].to_vec()).unwrap()
    }

    #[test]
    fn a_state_reaches_a_socket_at_a_path() {
        let path = std::env::temp_dir().join(format!("aidigest-notify-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let socket = UnixDatagram::bind(&path).unwrap();

        send(path.as_os_str(), "READY=1\nSTATUS=Listening").unwrap();
        assert_eq!(receive(&socket), "READY=1\nSTATUS=Listening");
        std::fs::remove_file(&path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_state_reaches_an_abstract_socket() {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::SocketAddr;

        let name = format!("aidigest-notify-{}", std::process::id());
        let socket = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();

        send(OsStr::new(&format!("@{name}")), "STOPPING=1").unwrap();
        assert_eq!(receive(&socket), "STOPPING=1");
    }

    #[test]
    fn other_addresses_are_refused() {
        for address in ["", "notify.sock", "vsock:2:1234"] {
            let error = send(OsStr::new(address), "READY=1").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{address:?}");
        }
    }
}
