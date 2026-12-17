//! Transports which carry the SNTP packets between the client and the server

use crate::to_server_addrs::ToServerAddrs;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

/// The default SNTP port, used by the default transports when the server address has no port
pub(crate) const SNTP_PORT: u16 = 123;

/// Options of a synchronization which are passed to the transport
///
/// They are taken from the [`Config`](crate::Config) of the client. A custom transport may ignore
/// the options it cannot apply (e.g. the bind address), except for the timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TransportOptions {
    /// The local address to bind to, see [`Config::bind_address()`](crate::Config::bind_address)
    pub bind_address: SocketAddr,
    /// Whether the socket should be connected to the server, so it only accepts replies from it,
    /// see [`Config::connect_ip()`](crate::Config::connect_ip)
    pub connect: bool,
    /// The time to wait for the reply after the request has been sent,
    /// see [`Config::timeout()`](crate::Config::timeout)
    pub timeout: Duration,
}

/// A blocking transport, which opens a socket to an SNTP server
///
/// This is the transport of [`SntpClient`](crate::SntpClient), set with
/// [`SntpClient::transport()`](crate::SntpClient::transport). The default is [`StdUdpTransport`].
///
/// The type parameter is the type of the server address the transport accepts, the one passed
/// to [`SntpClient::synchronize()`](crate::SntpClient::synchronize). The transport resolves it,
/// so a transport which cannot do a name lookup can implement e.g. only
/// `Transport<SocketAddr>`.
///
/// For each synchronization the client opens a socket, sends one request with
/// [`TransportSocket::send()`] and waits for one reply with [`TransportSocket::recv()`].
pub trait Transport<A> {
    /// The socket opened for a synchronization
    type Socket: TransportSocket;

    /// Opens a socket to the server
    ///
    /// It resolves the server address, binds the socket, and if `options.connect` is set,
    /// connects it to the server. It is called once at the start of each synchronization.
    fn open(&self, server: A, options: &TransportOptions) -> io::Result<Self::Socket>;
}

/// A socket opened by a blocking [`Transport`]
pub trait TransportSocket {
    /// Sends the request datagram to the server
    ///
    /// `data` is the whole datagram. It is the 48-byte NTP header now, but it may be longer when
    /// extension fields are sent, so the transport must not assume a fixed length.
    fn send(&mut self, data: &[u8]) -> io::Result<()>;

    /// Waits for the reply datagram
    ///
    /// Copies the datagram into `buffer` and returns the number of bytes copied and the address of
    /// its sender. The buffer is large enough for replies with extension fields (currently
    /// 1024 bytes), so the whole datagram must be copied, not only the 48-byte NTP header. A
    /// datagram longer than `buffer` is truncated to it; if the returned length exceeds the buffer
    /// anyway, the client treats it as such a truncated datagram.
    ///
    /// If no reply is received within the timeout of the [`TransportOptions`], it returns an
    /// error, preferably of kind [`io::ErrorKind::TimedOut`].
    fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)>;
}

/// An asynchronous transport, which opens a socket to an SNTP server
///
/// This is the asynchronous counterpart of [`Transport`], the transport of
/// [`AsyncSntpClient`](crate::AsyncSntpClient). The default is `TokioUdpTransport` (only
/// available when the `async` feature is enabled).
///
/// The returned futures are not required to be `Send`, so transports of single-threaded
/// runtimes can implement it. The methods can be implemented with `async fn`.
///
/// The future returned by `AsyncSntpClient::synchronize()` borrows the client and holds the
/// socket and the clock readings across await points, so it is `Send` only if the futures of
/// the transport, its socket, the server address and the steady clock (with its readings) are
/// `Send`, and the client (its transport and clocks) is `Sync`. The default transport with the
/// default clocks fulfils this.
pub trait AsyncTransport<A> {
    /// The socket opened for a synchronization
    type Socket: AsyncTransportSocket;

    /// Opens a socket to the server
    ///
    /// It resolves the server address, binds the socket, and if `options.connect` is set,
    /// connects it to the server. It is called once at the start of each synchronization.
    fn open(
        &self,
        server: A,
        options: &TransportOptions,
    ) -> impl Future<Output = io::Result<Self::Socket>>;
}

/// A socket opened by an [`AsyncTransport`]
pub trait AsyncTransportSocket {
    /// Sends the request datagram to the server
    ///
    /// `data` is the whole datagram. It is the 48-byte NTP header now, but it may be longer when
    /// extension fields are sent, so the transport must not assume a fixed length.
    fn send(&mut self, data: &[u8]) -> impl Future<Output = io::Result<()>>;

    /// Waits for the reply datagram
    ///
    /// Copies the datagram into `buffer` and returns the number of bytes copied and the address of
    /// its sender. The buffer is large enough for replies with extension fields (currently
    /// 1024 bytes), so the whole datagram must be copied, not only the 48-byte NTP header. A
    /// datagram longer than `buffer` is truncated to it; if the returned length exceeds the buffer
    /// anyway, the client treats it as such a truncated datagram.
    ///
    /// If no reply is received within the timeout of the [`TransportOptions`], it returns an
    /// error, preferably of kind [`io::ErrorKind::TimedOut`].
    fn recv(&mut self, buffer: &mut [u8]) -> impl Future<Output = io::Result<(usize, SocketAddr)>>;
}

/// The default blocking transport, which uses [`std::net::UdpSocket`]
///
/// Server names are resolved with [`std::net::ToSocketAddrs`], the timeout is the read timeout
/// of the socket. A timeout is reported as [`io::ErrorKind::TimedOut`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdUdpTransport;

/// The socket of [`StdUdpTransport`]
#[derive(Debug)]
pub struct StdUdpSocket<R> {
    socket: std::net::UdpSocket,
    remote: R,
    connected: bool,
}

impl<A: ToServerAddrs> Transport<A> for StdUdpTransport {
    type Socket = StdUdpSocket<A::Return>;

    fn open(&self, server: A, options: &TransportOptions) -> io::Result<Self::Socket> {
        let socket = std::net::UdpSocket::bind(options.bind_address)?;
        let remote = server.to_server_addrs(SNTP_PORT);

        socket.set_read_timeout(Some(options.timeout))?;
        if options.connect {
            socket.connect(&remote)?;
        }

        Ok(StdUdpSocket {
            socket,
            remote,
            connected: options.connect,
        })
    }
}

impl<R: std::net::ToSocketAddrs> TransportSocket for StdUdpSocket<R> {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if self.connected {
            self.socket.send(data)?;
        } else {
            self.socket.send_to(data, &self.remote)?;
        }
        Ok(())
    }

    fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        // On some platforms (e.g. Unix) the read timeout is reported as `WouldBlock`
        self.socket.recv_from(buffer).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Timeout while waiting for server reply",
                )
            } else {
                error
            }
        })
    }
}

/// The default asynchronous transport, which uses [`tokio::net::UdpSocket`]
///
/// Only available when async feature is enabled (which is the default)
///
/// Server names are resolved with [`tokio::net::ToSocketAddrs`], the timeout is measured with
/// [`tokio::time::timeout()`].
#[cfg(feature = "async")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TokioUdpTransport;

/// The socket of [`TokioUdpTransport`]
///
/// Only available when async feature is enabled (which is the default)
#[cfg(feature = "async")]
#[derive(Debug)]
pub struct TokioUdpSocket<R> {
    socket: tokio::net::UdpSocket,
    remote: R,
    connected: bool,
    timeout: Duration,
}

#[cfg(feature = "async")]
impl<A: ToServerAddrs> AsyncTransport<A> for TokioUdpTransport {
    type Socket = TokioUdpSocket<A::Return>;

    async fn open(&self, server: A, options: &TransportOptions) -> io::Result<Self::Socket> {
        let remote = server.to_server_addrs(SNTP_PORT);

        let socket = tokio::net::UdpSocket::bind(options.bind_address).await?;
        if options.connect {
            socket.connect(&remote).await?;
        }

        Ok(TokioUdpSocket {
            socket,
            remote,
            connected: options.connect,
            timeout: options.timeout,
        })
    }
}

#[cfg(feature = "async")]
impl<R: tokio::net::ToSocketAddrs> AsyncTransportSocket for TokioUdpSocket<R> {
    async fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if self.connected {
            self.socket.send(data).await?;
        } else {
            self.socket.send_to(data, &self.remote).await?;
        }
        Ok(())
    }

    async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        tokio::time::timeout(self.timeout, self.socket.recv_from(buffer))
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Timeout while waiting for server reply",
                )
            })?
    }
}

#[cfg(test)]
mod tests {
    use crate::{Config, SntpClient, SynchronizationError};
    use std::io;
    use std::net::UdpSocket;
    use std::time::Duration;

    #[test]
    fn std_transport_synchronizes_over_loopback() {
        for connect in [true, false] {
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            // If the request never arrives, the server thread fails instead of hanging the test
            server
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let server_address = server.local_addr().unwrap();
            let server_thread = std::thread::spawn(move || {
                let mut request = [0u8; 1024];
                let (request_len, client_address) = server.recv_from(&mut request).unwrap();
                assert_eq!(request_len, 48);
                // The header followed by a 24-byte MAC, which the client ignores. Some platforms
                // (e.g. Windows) fail instead of truncating a datagram longer than the buffer.
                let mut reply = [0xab; 72];
                reply[..48].fill(0);
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&request[40..48]);
                reply[32..40].copy_from_slice(&request[40..48]);
                reply[40..48].copy_from_slice(&request[40..48]);
                server.send_to(&reply, client_address).unwrap();
            });

            let config = Config::default()
                .bind_address("127.0.0.1:0".parse().unwrap())
                .connect_ip(connect);
            let result = SntpClient::with_config(config)
                .synchronize(server_address)
                .unwrap();
            server_thread.join().unwrap();

            assert_eq!(result.stratum(), 1);
        }
    }

    #[test]
    fn std_transport_times_out() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();

        let config = Config::default()
            .bind_address("127.0.0.1:0".parse().unwrap())
            .timeout(Duration::from_millis(50));
        let error = SntpClient::with_config(config)
            .synchronize(server.local_addr().unwrap())
            .unwrap_err();

        assert!(matches!(
            error,
            SynchronizationError::IOError(ref io_error) if io_error.kind() == io::ErrorKind::TimedOut
        ));
    }

    #[cfg(feature = "async")]
    #[test]
    fn tokio_transport_synchronizes_over_loopback() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        for connect in [true, false] {
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            // If the request never arrives, the server thread fails instead of hanging the test
            server
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let server_address = server.local_addr().unwrap();
            let server_thread = std::thread::spawn(move || {
                let mut request = [0u8; 1024];
                let (request_len, client_address) = server.recv_from(&mut request).unwrap();
                assert_eq!(request_len, 48);
                // The header followed by a 24-byte MAC, which the client ignores. Some platforms
                // (e.g. Windows) fail instead of truncating a datagram longer than the buffer.
                let mut reply = [0xab; 72];
                reply[..48].fill(0);
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&request[40..48]);
                reply[32..40].copy_from_slice(&request[40..48]);
                reply[40..48].copy_from_slice(&request[40..48]);
                server.send_to(&reply, client_address).unwrap();
            });

            let config = Config::default()
                .bind_address("127.0.0.1:0".parse().unwrap())
                .connect_ip(connect);
            let client = crate::AsyncSntpClient::with_config(config);
            let future = client.synchronize(server_address);
            // The default transport keeps the future `Send`, so it can be spawned on a
            // multi-threaded runtime
            let _: &(dyn std::future::Future<Output = _> + Send) = &future;
            let result = runtime.block_on(future).unwrap();
            server_thread.join().unwrap();

            assert_eq!(result.stratum(), 1);
        }
    }

    #[cfg(feature = "async")]
    #[test]
    fn tokio_transport_times_out() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();

        let config = Config::default()
            .bind_address("127.0.0.1:0".parse().unwrap())
            .timeout(Duration::from_millis(50));
        let client = crate::AsyncSntpClient::with_config(config);
        let error = runtime
            .block_on(client.synchronize(server.local_addr().unwrap()))
            .unwrap_err();

        assert!(matches!(
            error,
            SynchronizationError::IOError(ref io_error) if io_error.kind() == io::ErrorKind::TimedOut
        ));
    }
}
