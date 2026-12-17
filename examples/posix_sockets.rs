//! Synchronization with a custom transport built on POSIX sockets
//!
//! The transport calls `socket()`, `bind()`, `connect()`, `send()` and `recv()` through `libc`
//! instead of using `std::net::UdpSocket`, and uses the `SO_RCVTIMEO` socket option for the
//! timeout. To keep it short, it supports only IPv4, always connects the socket to the server
//! (it ignores `Config::connect_ip()`), and has no name lookup: it accepts only `SocketAddr`
//! server addresses, so `main()` resolves the server name before the synchronization.

#[cfg(unix)]
mod posix {
    use rsntp::{Transport, TransportOptions, TransportSocket};
    use std::io;
    use std::mem;
    use std::net::SocketAddr;

    /// Converts an IPv4 socket address to its C representation
    fn to_sockaddr(address: SocketAddr) -> io::Result<libc::sockaddr_in> {
        let SocketAddr::V4(address) = address else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "only IPv4 is supported",
            ));
        };

        // SAFETY: sockaddr_in is plain old data, all zeroes is a valid value
        let mut sockaddr: libc::sockaddr_in = unsafe { mem::zeroed() };
        sockaddr.sin_family = libc::AF_INET as libc::sa_family_t;
        sockaddr.sin_port = address.port().to_be();
        // The octets are in network byte order already
        sockaddr.sin_addr.s_addr = u32::from_ne_bytes(address.ip().octets());
        Ok(sockaddr)
    }

    /// Returns the error of a failed call, which returns -1
    fn check(result: libc::c_int) -> io::Result<()> {
        if result == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// A transport over POSIX UDP sockets
    pub struct PosixUdpTransport;

    /// A UDP socket connected to the server, which is closed when dropped
    pub struct PosixUdpSocket {
        fd: libc::c_int,
        server: SocketAddr,
    }

    impl Drop for PosixUdpSocket {
        fn drop(&mut self) {
            // SAFETY: the socket owns the file descriptor, it is closed only here
            unsafe { libc::close(self.fd) };
        }
    }

    impl Transport<SocketAddr> for PosixUdpTransport {
        type Socket = PosixUdpSocket;

        fn open(
            &self,
            server: SocketAddr,
            options: &TransportOptions,
        ) -> io::Result<PosixUdpSocket> {
            let bind_address = to_sockaddr(options.bind_address)?;
            let server_address = to_sockaddr(server)?;
            // A zero SO_RCVTIMEO would mean waiting forever
            if options.timeout.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the timeout must not be zero",
                ));
            }
            let timeout = libc::timeval {
                tv_sec: options.timeout.as_secs() as libc::time_t,
                tv_usec: options.timeout.subsec_micros() as libc::suseconds_t,
            };

            // SAFETY: plain system call without pointers
            let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
            check(fd)?;
            // From here on, dropping the socket closes the file descriptor, also on errors
            let socket = PosixUdpSocket { fd, server };

            // SAFETY: the pointers and the lengths describe valid values of the given types
            unsafe {
                check(libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_RCVTIMEO,
                    &timeout as *const libc::timeval as *const libc::c_void,
                    mem::size_of::<libc::timeval>() as libc::socklen_t,
                ))?;
                check(libc::bind(
                    fd,
                    &bind_address as *const libc::sockaddr_in as *const libc::sockaddr,
                    mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                ))?;
                check(libc::connect(
                    fd,
                    &server_address as *const libc::sockaddr_in as *const libc::sockaddr,
                    mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                ))?;
            }

            Ok(socket)
        }
    }

    impl TransportSocket for PosixUdpSocket {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            // SAFETY: the pointer and the length describe the data slice
            let sent = unsafe { libc::send(self.fd, data.as_ptr().cast(), data.len(), 0) };
            if sent == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
            // A datagram longer than the buffer is truncated, recv() returns the bytes copied
            // SAFETY: the pointer and the length describe the buffer
            let received =
                unsafe { libc::recv(self.fd, buffer.as_mut_ptr().cast(), buffer.len(), 0) };
            if received == -1 {
                let error = io::Error::last_os_error();
                // SO_RCVTIMEO reports the timeout as EAGAIN / EWOULDBLOCK
                if error.kind() == io::ErrorKind::WouldBlock {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no reply"));
                }
                return Err(error);
            }

            // The socket is connected, so the reply comes from the server
            Ok((received as usize, self.server))
        }
    }
}

#[cfg(unix)]
fn main() {
    use std::net::{SocketAddr, ToSocketAddrs};

    // The transport has no name lookup and supports only IPv4
    let server = ("pool.ntp.org", 123)
        .to_socket_addrs()
        .unwrap()
        .find(SocketAddr::is_ipv4)
        .expect("pool.ntp.org has no IPv4 address");

    let client = rsntp::SntpClient::new().transport(posix::PosixUdpTransport);
    let clock = rsntp::SntpClock::from(client);
    let time_info = clock.synchronize(server).unwrap();

    println!("Server: {server}");
    println!(
        "Synchronized UTC UNIX timestamp: {}",
        clock.now_ntp().unix_timestamp().unwrap().as_secs()
    );
    println!("Stratum: {}", time_info.stratum());
}

#[cfg(not(unix))]
fn main() {
    eprintln!("This example uses POSIX sockets, it runs only on Unix-like systems");
}
