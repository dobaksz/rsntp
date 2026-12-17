#![cfg_attr(
    all(feature = "async", feature = "time"),
    doc = r##"
# rsntp

An [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905.txt) compliant Simple Network Time Protocol (SNTP) client
library for Rust.

`rsntp` provides an API to synchronize time with SNTPv4 time servers with the following features:
* Provides both a synchronous (blocking) and an (optional) asynchronous, `tokio` based API
* A synchronized clock (`SntpClock`, `AsyncSntpClock`) which can replace `SystemTime::now()`, and a low-level API
  which reports the clock offset for your own time keeping
* Custom clocks and UDP transports, e.g. for embedded systems or other async runtimes
* Optional support for the `time` crate
* IPv6 support

## Usage

Add this to your `Cargo.toml`:

```toml
[dependencies]
rsntp = "4.1.2"
```

`rsntp` has a high-level and a low-level API. The high-level API is `SntpClock`, a clock whose
`now()` can replace `SystemTime::now()`. Obtain the current time with the blocking API:

```no_run
use rsntp::SntpClock;
use std::time::SystemTime;

let clock = SntpClock::new();
clock.synchronize("pool.ntp.org").unwrap();

let now: SystemTime = clock.now();

println!("Current time is: {:?}", now);
```

You can also use the asynchronous API to do the same, with `AsyncSntpClock`:

```no_run
use rsntp::AsyncSntpClock;
use std::time::SystemTime;

async fn current_time() -> SystemTime {
  let clock = AsyncSntpClock::new();
  clock.synchronize("pool.ntp.org").await.unwrap();

  clock.now()
}
```

### Synchronized clock

`SntpClock` and `AsyncSntpClock` are built on the low-level API: they are created from a client
(`new()` uses `SntpClient::new()` / `AsyncSntpClient::new()`, `from()` takes any client) and
synchronize through it. The clock reads the client's wall clock once and follows the time with
the steady clock from then on; that is the local time of the clock. The client's wall clock is
replaced with it, so the client measures the offset against it.

The clock can be used as soon as it is created: until it is synchronized, it shows the local
time. How a synchronization is applied is set by its `SntpClockSyncPolicy`. Currently there is
one, `SntpClockSyncPolicy::Jump` (the default): each successful synchronization steps the clock to
the server time, forwards or backwards. To synchronize only once, call `synchronize()` once. A failed
synchronization returns the error and leaves the clock as it is, so it can be retried.

The clock does not allocate. It is synchronized through a shared reference, so it can be read
while a synchronization runs on another thread or in another task. Share it by reference, or put it
in a `static`, e.g. to synchronize it from a spawned `tokio` task:

```no_run
use rsntp::AsyncSntpClock;
use std::sync::LazyLock;

static CLOCK: LazyLock<AsyncSntpClock> = LazyLock::new(AsyncSntpClock::new);

async fn start_synchronization() {
  tokio::spawn(CLOCK.synchronize("pool.ntp.org"));
}
```

### Low-level API

If you do your own time keeping, use the clients directly. `synchronize()` returns a
`SynchronizationResult`: the clock offset of the local wall clock (the system clock by default)
against the server, the round trip delay and the server's metadata.

```no_run
use rsntp::SntpClient;

let client = SntpClient::new();
let result = client.synchronize("pool.ntp.org").unwrap();

let clock_offset = result.clock_offset();
let sign = if clock_offset.signum() < 0 { "-" } else { "" };

println!("Clock offset: {sign}{:?}", clock_offset.abs_as_std_duration());
println!("Round trip delay: {:?}", result.round_trip_delay());
```

The offset is only valid for the wall clock as it was during the synchronization: if the system
clock is set later, the offset no longer applies to it. `SntpClock` and `AsyncSntpClock` are not
affected by that.

## API changes in version 5.0

Time values are now computed with exact integer arithmetic in NTP resolution (2^-32 seconds)
instead of `f64`. `SntpDuration` and `SntpDateTime` are replaced by `NtpDuration` and `NtpDate`,
and the wire format timestamp is available as `NtpTimestamp`:

* `clock_offset()` and `round_trip_delay()` return `NtpDuration`. `signum()` and
  `abs_as_std_duration()` are still available, the latter can no longer fail. `as_secs_f64()` is
  removed, use `abs_as_std_duration()` with `signum()` instead. The conversion to
  `time::Duration` is now infallible (`From` instead of `TryInto`).
* `SynchronizationResult` only reports the measurement, `datetime()` is removed. To keep the
  synchronized time, use `SntpClock` (see [Synchronized clock](#synchronized-clock)): `now()`
  returns `SystemTime`, `now_ntp()` returns `NtpDate`, which has `into_system_time()`,
  `unix_timestamp()` and `into_offset_date_time()`. To do it yourself, add `clock_offset()` to a
  reading of the system clock.
* `Config`, `SntpClient` and `AsyncSntpClient` have type parameters for the
  clocks (see [Custom clocks](#custom-clocks)). They default to the clocks of the standard
  library, so code which does not name them keeps compiling.
* `SntpClient` and `AsyncSntpClient` have a third type parameter for the UDP transport (see
  [Custom transport](#custom-transport)). It defaults to the `std` and `tokio` based transports.
  The read timeout of the blocking client is reported as `std::io::ErrorKind::TimedOut` on all
  platforms (on Unix it used to be `WouldBlock`).

Support for the `chrono` crate was removed, because it is unmaintained. The `chrono` feature,
`SntpDateTime::into_chrono_datetime()`, `SntpDuration::into_chrono_duration()` and the
corresponding `TryInto` implementations are gone. If you still need `chrono` types, convert
through `std::time::SystemTime`, which `chrono` supports out of the box:

```ignore
let datetime: chrono::DateTime<chrono::Utc> = clock.now().into();
let clock_offset = chrono::Duration::from_std(result.clock_offset().abs_as_std_duration())?
    * result.clock_offset().signum();
```

## Support for the `time` crate

`SntpClock` and `SynchronizationResult` return time and date data in crate-independent types
(`NtpDate` and `NtpDuration`), which can be converted to `std::time` types. Conversion to the types of the `time`
crate can be enabled with the `time` feature:

```toml
[dependencies]
rsntp = { version = "4.1.2", features = ["time"] }
```

```no_run
use rsntp::SntpClock;

let clock = SntpClock::new();
clock.synchronize("pool.ntp.org").unwrap();

let utc_time = clock.now_ntp().into_offset_date_time().unwrap();

println!("UTC time is: {}", utc_time);
```

## Disabling asynchronous API

The asynchronous API is enabled by default, but you can disable it. Disabling it
has the advantage that it removes the dependency to `tokio`, which reduces
the amount of dependencies significantly. `AsyncSntpClient` is still available with a custom
transport (see [Custom transport](#custom-transport)).

```toml
[dependencies]
rsntp = { version = "4.1.2", default-features = false }
```

## System suspend

`SntpClock` reads the system clock only when it is created, and calculates the current time by
adding the time elapsed since then, measured with the steady clock (by default
`std::time::Instant`), so changes to the system clock do not affect it. However, on some platforms
(e.g. Linux and macOS) `std::time::Instant` does not advance while the system is suspended.
If the system was suspended, the clock falls behind by the duration of the suspension, so
synchronize it again after the system resumes.

The same applies if the system is suspended during synchronization: if the server reply arrives
before the suspension but is only read after resuming, the synchronization succeeds with a small
round trip delay, but the clock is still behind by the duration of the suspension.

## Custom clocks

By default, `rsntp` reads the system clock (`std::time::SystemTime`) when an `SntpClock` is
created and at the start of each synchronization of the low-level API (usually once, up to three
times if a read takes longer than 1 ms), and measures the elapsed time with the steady clock
(`std::time::Instant`).
Where those are not available or not usable, e.g. on embedded systems, you can provide your own
clocks by implementing the `WallClock` and `SteadyClock` traits.

The wall clock returns the current date as `NtpDate`. Its error is compensated by the clock
offset, so it only needs to be within about 68 years of the actual time: a system without a
real-time clock can return a fixed date.

The readings of the steady clock can be of any type, as long as subtracting two of them yields
the elapsed time as `std::time::Duration`. Rust does not allow implementing `Sub` for a raw
`u64`, so wrap the counter value into a newtype:

```no_run
use rsntp::{Config, NtpDate, SntpClient, SntpClock, SteadyClock, WallClock};
use std::ops::Sub;
use std::time::Duration;

# fn read_rtc_unix_secs() -> u64 { 1_700_000_000 }
# fn read_counter_nanos() -> u64 { 0 }
// read_counter_nanos() and read_rtc_unix_secs() stand for the hardware access of the board

/// A free-running nanosecond counter
#[derive(Clone)]
struct NanosecondCounter;

#[derive(Clone, Copy)]
struct Nanos(u64);

impl Sub for Nanos {
  type Output = Duration;

  fn sub(self, earlier: Nanos) -> Duration {
    Duration::from_nanos(self.0.saturating_sub(earlier.0))
  }
}

impl SteadyClock for NanosecondCounter {
  type Timestamp = Nanos;

  fn now(&self) -> Nanos {
    Nanos(read_counter_nanos())
  }
}

/// A real-time clock, which counts seconds since the Unix epoch
struct RealTimeClock;

impl WallClock for RealTimeClock {
  fn now(&self) -> NtpDate {
    NtpDate::from_unix_timestamp(Duration::from_secs(read_rtc_unix_secs()))
  }
}

let config = Config::default()
  .wall_clock(RealTimeClock)
  .steady_clock(NanosecondCounter);
let clock = SntpClock::from(SntpClient::with_config(config));
clock.synchronize("pool.ntp.org").unwrap();

let unix_timestamp_utc = clock.now_ntp().unix_timestamp().unwrap();
```

The clocks are set in the `Config` of the client, for the low-level API and for an `SntpClock` or
`AsyncSntpClock` created from the client alike (which reads the wall clock only once, when it is
created).

The custom clocks are not used for the timeout, that is measured by the transport (see
[Custom transport](#custom-transport)).

For a complete example see `examples/posix_clocks.rs`, which builds the clocks on the POSIX
`clock_gettime()`. On Linux its steady clock is `CLOCK_BOOTTIME`, which also counts while the
system is suspended.

## Custom transport

By default, the blocking client sends and receives the packets with `std::net::UdpSocket`, the
asynchronous client with `tokio::net::UdpSocket`. To use another network stack (e.g. on an
embedded system) or another async runtime, implement the `Transport` and `TransportSocket`
traits (blocking) or the `AsyncTransport` and `AsyncTransportSocket` traits (asynchronous), and
set the transport with `transport()` or `with_config_and_transport()` of the client.

For each synchronization the client opens a socket with the transport, sends one request and
waits for one reply. `open()` receives the server address passed to `synchronize()`, its type is
the type parameter of the transport trait: the default transports accept any `ToServerAddrs`, a
transport without name lookup can accept e.g. only `SocketAddr`. It also receives the
`TransportOptions` of the `Config` (bind address, whether to connect, timeout). A transport may
ignore the options it cannot apply, but `recv()` must give up after the timeout. Errors are
reported as `std::io::Error`, errors of other network stacks can be wrapped with
`std::io::Error::other()`.

```no_run
use rsntp::{SntpClient, Transport, TransportOptions, TransportSocket};
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

# fn udp_open(local_port: u16) -> io::Result<u32> { Ok(0) }
# fn udp_send(handle: u32, to: SocketAddr, data: &[u8]) -> io::Result<()> { Ok(()) }
# fn udp_receive(handle: u32, buffer: &mut [u8], timeout: Duration)
#   -> io::Result<(usize, SocketAddr)> { Ok((0, to_addr())) }
# fn to_addr() -> SocketAddr { "127.0.0.1:123".parse().unwrap() }
# fn udp_close(handle: u32) {}
// udp_open(), udp_send(), udp_receive() and udp_close() stand for the network stack of the board

/// A transport over the network stack of the board, which has no name lookup
struct BoardTransport;

struct BoardSocket {
  handle: u32,
  server: SocketAddr,
  timeout: Duration,
}

impl Transport<SocketAddr> for BoardTransport {
  type Socket = BoardSocket;

  fn open(&self, server: SocketAddr, options: &TransportOptions) -> io::Result<BoardSocket> {
    Ok(BoardSocket {
      handle: udp_open(options.bind_address.port())?,
      server,
      timeout: options.timeout,
    })
  }
}

impl TransportSocket for BoardSocket {
  fn send(&mut self, data: &[u8]) -> io::Result<()> {
    udp_send(self.handle, self.server, data)
  }

  // Returns the length of the reply and the address of its sender
  fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    udp_receive(self.handle, buffer, self.timeout)
  }
}

// The client drops the socket at the end of each synchronization
impl Drop for BoardSocket {
  fn drop(&mut self) {
    udp_close(self.handle);
  }
}

let client = SntpClient::new().transport(BoardTransport);
let server: SocketAddr = "192.0.2.1:123".parse().unwrap();
let result = client.synchronize(server).unwrap();
```

An `SntpClock` (or, from an asynchronous client, an `AsyncSntpClock`) created from such a client
synchronizes through its transport too.

For a complete example see `examples/posix_sockets.rs`, which builds a transport on POSIX
sockets, calling them through `libc`.

The asynchronous traits work the same way, their methods can be implemented with `async fn`.
Their futures are not required to be `Send`, so single-threaded runtimes can implement them. The
future of `AsyncSntpClient::synchronize()` borrows the client across await points, so it is
`Send` only if the futures and the socket of the transport, the server address and the steady
clock are `Send`, and the transport and the clocks are `Sync` (the default transport and clocks
are).
`AsyncSntpClient` is also available without the `async` feature, so a custom asynchronous
transport does not pull in `tokio`: create the client with
`AsyncSntpClient::with_config_and_transport()`.

## IPv6 support

`rsntp` supports IPv6, but for compatibility reasons, it binds its UDP socket to an
IPv4 address (0.0.0.0) by default. That might prevent synchronization with IPv6 servers.

To use IPv6, you need to set an IPv6 bind address:

```no_run
use rsntp::{Config, SntpClient, SntpClock};
use std::net::Ipv6Addr;

let config = Config::default().bind_address((Ipv6Addr::UNSPECIFIED, 0).into());
let client = SntpClient::with_config(config);

let clock = SntpClock::from(client);
clock.synchronize("2.pool.ntp.org").unwrap();
```
"##
)]

mod clock;
mod core_logic;
mod error;
mod ntp_time;
mod packet;
mod result;
mod sntp_clock;
mod to_server_addrs;
mod transport;

pub use clock::{StdSteadyClock, StdWallClock, SteadyClock, WallClock};
pub use error::{ConversionError, KissCode, ProtocolError, SynchronizationError};
pub use ntp_time::{NtpDate, NtpDuration, NtpTimestamp};
pub use packet::{LeapIndicator, ReferenceIdentifier};
pub use result::SynchronizationResult;
pub use sntp_clock::{AsyncSntpClock, SntpClock, SntpClockSyncPolicy};
pub use to_server_addrs::ToServerAddrs;
pub use transport::{
    AsyncTransport, AsyncTransportSocket, StdUdpSocket, StdUdpTransport, Transport,
    TransportOptions, TransportSocket,
};
#[cfg(feature = "async")]
pub use transport::{TokioUdpSocket, TokioUdpTransport};

use clock::LocalClock;
use core_logic::{Reply, Request};
use packet::Packet;
use std::default::Default;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

/// Client configuration
///
/// This is a struct that contains the configuration of a client. It uses a builder-like pattern
/// to set parameters. Its main aim is to be able to create client instances with non-default
/// configuration without making them mutable.
///
/// # Example
///
/// ```no_run
/// use rsntp::{Config, SntpClient};
/// use std::time::Duration;
///
/// let config = Config::default().bind_address("192.168.0.1:0".parse().unwrap()).timeout(Duration::from_secs(10));
/// let client = SntpClient::with_config(config);
/// ```
///
/// The type parameters are the clocks used for synchronization, by default the clocks of the
/// standard library. They can be replaced with [`wall_clock()`](Self::wall_clock) and
/// [`steady_clock()`](Self::steady_clock).
#[derive(Clone, Debug, Hash)]
pub struct Config<W = StdWallClock, S = StdSteadyClock> {
    bind_address: SocketAddr,
    timeout: Duration,
    connect_ip: bool,
    wall_clock: W,
    steady_clock: S,
}

impl<W, S> Config<W, S> {
    /// Set UDP bind address
    ///
    /// Sets the local address which is used to send/receive UDP packets. By default, it is
    /// "0.0.0.0:0" which means that IPv4 address and port are chosen automatically.
    ///
    /// To synchronize with IPv6 servers, you might need to set it to an IPv6 address.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    ///
    /// let config = Config::default().bind_address("192.168.0.1:0".parse().unwrap());
    /// let client = SntpClient::with_config(config);
    /// ```
    pub fn bind_address(self, address: SocketAddr) -> Self {
        Config {
            bind_address: address,
            ..self
        }
    }

    /// Sets synchronization timeout
    ///
    /// Sets the time the client waits for a reply after the request has been sent.
    /// Default is 3 seconds.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    /// use std::time::Duration;
    ///
    /// let config = Config::default().timeout(Duration::from_secs(10));
    /// let client = SntpClient::with_config(config);
    /// ```
    pub fn timeout(self, timeout: Duration) -> Self {
        Config { timeout, ..self }
    }

    /// Connect to the ip.
    ///
    /// Connect the socket to the address and allow only incomming messages from the address.
    /// default is true
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    /// use std::time::Duration;
    ///
    /// let config = Config::default().connect_ip(true);
    /// let client = SntpClient::with_config(config);
    /// ```
    pub fn connect_ip(self, connect_ip: bool) -> Self {
        Config { connect_ip, ..self }
    }

    /// Sets the wall clock
    ///
    /// The wall clock is read at the start of each synchronization: usually once, up to three
    /// times if a read takes longer than 1 ms. The default is [`StdWallClock`], which reads the
    /// system clock. See [`WallClock`] for details.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, NtpDate, SntpClient, WallClock};
    ///
    /// // A system without a real-time clock: the date only needs to be within 68 years
    /// struct FixedWallClock;
    ///
    /// impl WallClock for FixedWallClock {
    ///     fn now(&self) -> NtpDate {
    ///         NtpDate::UNIX_EPOCH
    ///     }
    /// }
    ///
    /// let config = Config::default().wall_clock(FixedWallClock);
    /// let client = SntpClient::with_config(config);
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    /// ```
    pub fn wall_clock<W2: WallClock>(self, wall_clock: W2) -> Config<W2, S> {
        Config {
            bind_address: self.bind_address,
            timeout: self.timeout,
            connect_ip: self.connect_ip,
            wall_clock,
            steady_clock: self.steady_clock,
        }
    }

    /// Sets the steady clock
    ///
    /// The steady clock measures the time elapsed during and after the synchronization. The
    /// default is [`StdSteadyClock`], which reads [`std::time::Instant`]. See [`SteadyClock`] for
    /// details.
    ///
    /// It does not affect the timeout, that is measured by the transport.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient, StdSteadyClock};
    ///
    /// let config = Config::default().steady_clock(StdSteadyClock);
    /// let client = SntpClient::with_config(config);
    /// ```
    pub fn steady_clock<S2: SteadyClock>(self, steady_clock: S2) -> Config<W, S2> {
        Config {
            bind_address: self.bind_address,
            timeout: self.timeout,
            connect_ip: self.connect_ip,
            wall_clock: self.wall_clock,
            steady_clock,
        }
    }

    fn transport_options(&self) -> TransportOptions {
        TransportOptions {
            bind_address: self.bind_address,
            connect: self.connect_ip,
            timeout: self.timeout,
        }
    }
}

impl Default for Config {
    /// Creates an instance with default configuration
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::Config;
    ///
    /// let config = Config::default();
    /// ```
    fn default() -> Config {
        Config {
            bind_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 0),
            timeout: Duration::from_secs(3),
            connect_ip: true,
            wall_clock: StdWallClock,
            steady_clock: StdSteadyClock,
        }
    }
}

/// Blocking client instance
///
/// This is the main entry point of the blocking API.
///
/// The first two type parameters are the clocks used for synchronization, by default the clocks
/// of the standard library. They are set in the [`Config`], see [`Config::wall_clock()`] and
/// [`Config::steady_clock()`]. The third one is the [`Transport`] which carries the packets. It
/// is set with [`transport()`](Self::transport) or
/// [`with_config_and_transport()`](Self::with_config_and_transport).
#[derive(Clone, Debug, Hash)]
pub struct SntpClient<W = StdWallClock, S = StdSteadyClock, T = StdUdpTransport> {
    config: Config<W, S>,
    transport: T,
}

impl SntpClient {
    /// Creates a new instance with default configuration
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// ```
    pub fn new() -> SntpClient {
        SntpClient::with_config(Config::default())
    }
}

impl<W: WallClock, S: SteadyClock> SntpClient<W, S> {
    /// Creates a new instance with the specified configuration
    ///
    /// It uses the default transport, [`StdUdpTransport`].
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    ///
    /// let client = SntpClient::with_config(Config::default());
    /// ```
    pub fn with_config(config: Config<W, S>) -> SntpClient<W, S> {
        SntpClient {
            config,
            transport: StdUdpTransport,
        }
    }
}

impl<W: WallClock, S: SteadyClock, T> SntpClient<W, S, T> {
    /// Creates a new instance with the specified configuration and transport
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient, StdUdpTransport};
    ///
    /// let client = SntpClient::with_config_and_transport(Config::default(), StdUdpTransport);
    /// ```
    pub fn with_config_and_transport(config: Config<W, S>, transport: T) -> SntpClient<W, S, T> {
        SntpClient { config, transport }
    }

    /// Sets the transport
    ///
    /// The transport sends the request to the server and receives the reply. The default is
    /// [`StdUdpTransport`]. See [`Transport`] for details.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{SntpClient, StdUdpTransport};
    ///
    /// let client = SntpClient::new().transport(StdUdpTransport);
    /// ```
    pub fn transport<T2>(self, transport: T2) -> SntpClient<W, S, T2> {
        SntpClient {
            config: self.config,
            transport,
        }
    }

    /// Synchronize with the server
    ///
    /// Sends a request to the server, waits for the reply, and processes it. This is a blocking call
    /// and can block for a long time. After sending the request, it waits for a timeout; if no
    /// reply is received, an error is returned.
    ///
    /// The server address can be of any type the transport accepts, the default transport
    /// accepts any [`ToServerAddrs`]. If the supplied server address resolves to multiple
    /// addresses, only the first one is used.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org");
    /// ```
    pub fn synchronize<A>(
        &self,
        server_address: A,
    ) -> Result<SynchronizationResult, SynchronizationError>
    where
        T: Transport<A>,
    {
        let mut socket = self
            .transport
            .open(server_address, &self.config.transport_options())?;

        let clock = LocalClock::start(&self.config.wall_clock, &self.config.steady_clock);
        let request = Request::new_with_transmit_time(clock.now());
        // Holds the request, then the reply; both may carry extension fields after the header
        let mut buffer = [0; Packet::MAX_LEN];

        socket.send(request.encode(&mut buffer))?;
        let (bytes_received, server_address) = socket.recv(&mut buffer)?;
        let reply_time = clock.now();

        Reply::from_received_bytes(request, &buffer, bytes_received, server_address, reply_time)?
            .process()
    }

    /// Sets synchronization timeout
    ///
    /// Sets the time the client waits for a reply after the request has been sent.
    /// Default is 3 seconds.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    /// use std::time::Duration;
    ///
    /// let mut client = SntpClient::new();
    /// client.set_timeout(Duration::from_secs(10));
    /// ```
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.config.timeout = timeout;
    }

    /// Set UDP bind address
    ///
    /// Sets the local address which is used to send/receive UDP packets. By default, it is
    /// "0.0.0.0:0" which means that IPv4 address and port are chosen automatically.
    ///
    /// To synchronize with IPv6 servers, you might need to set it to an IPv6 address.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let mut client = SntpClient::new();
    /// client.set_bind_address("192.168.0.1:0".parse().unwrap());
    /// ```
    pub fn set_bind_address(&mut self, address: SocketAddr) {
        self.config.bind_address = address;
    }

    /// Set the configuration
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    ///
    /// let client = SntpClient::new();
    /// let config = Config::default().bind_address("192.168.0.1:0".parse().unwrap());
    /// ```
    pub fn set_config(&mut self, config: Config<W, S>) {
        self.config = config
    }
}

impl Default for SntpClient {
    fn default() -> Self {
        SntpClient::new()
    }
}

/// Asynchronous client instance
///
/// This is the main entry point of the asynchronous API.
///
/// The first two type parameters are the clocks used for synchronization, by default the clocks
/// of the standard library. They are set in the [`Config`], see [`Config::wall_clock()`] and
/// [`Config::steady_clock()`]. The third one is the [`AsyncTransport`] which carries the packets.
/// It is set with [`transport()`](Self::transport) or
/// [`with_config_and_transport()`](Self::with_config_and_transport).
///
/// The default transport, the type parameter defaults, [`new()`](Self::new) and
/// [`with_config()`](Self::with_config) are only available when the `async` feature is enabled
/// (which is the default). Without it, the client can be used with a custom transport.
#[cfg(feature = "async")]
pub struct AsyncSntpClient<W = StdWallClock, S = StdSteadyClock, T = TokioUdpTransport> {
    config: Config<W, S>,
    transport: T,
}

/// Asynchronous client instance
///
/// This is the main entry point of the asynchronous API.
///
/// The first two type parameters are the clocks used for synchronization. They are set in the
/// [`Config`], see [`Config::wall_clock()`] and [`Config::steady_clock()`]. The third one is the
/// [`AsyncTransport`] which carries the packets. It is set with
/// [`with_config_and_transport()`](Self::with_config_and_transport).
///
/// The default transport `TokioUdpTransport`, the type parameter defaults, `new()` and
/// `with_config()` are only available when the `async` feature is enabled (which is the
/// default).
#[cfg(not(feature = "async"))]
pub struct AsyncSntpClient<W, S, T> {
    config: Config<W, S>,
    transport: T,
}

#[cfg(feature = "async")]
impl AsyncSntpClient {
    /// Creates a new instance with default configuration
    ///
    /// Only available when async feature is enabled (which is the default)
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::AsyncSntpClient;
    ///
    /// let client = AsyncSntpClient::new();
    /// ```
    pub fn new() -> AsyncSntpClient {
        AsyncSntpClient::with_config(Config::default())
    }
}

#[cfg(feature = "async")]
impl<W: WallClock, S: SteadyClock> AsyncSntpClient<W, S> {
    /// Creates a new instance with the specified configuration
    ///
    /// Only available when async feature is enabled (which is the default)
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, AsyncSntpClient};
    ///
    /// let client = AsyncSntpClient::with_config(Config::default());
    /// ```
    pub fn with_config(config: Config<W, S>) -> AsyncSntpClient<W, S> {
        AsyncSntpClient {
            config,
            transport: TokioUdpTransport,
        }
    }
}

impl<W: WallClock, S: SteadyClock, T> AsyncSntpClient<W, S, T> {
    /// Creates a new instance with the specified configuration and transport
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{AsyncSntpClient, Config, TokioUdpTransport};
    ///
    /// let client = AsyncSntpClient::with_config_and_transport(Config::default(), TokioUdpTransport);
    /// # }
    /// ```
    pub fn with_config_and_transport(
        config: Config<W, S>,
        transport: T,
    ) -> AsyncSntpClient<W, S, T> {
        AsyncSntpClient { config, transport }
    }

    /// Sets the transport
    ///
    /// The transport sends the request to the server and receives the reply. The default is
    /// `TokioUdpTransport`. See [`AsyncTransport`] for details.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{AsyncSntpClient, TokioUdpTransport};
    ///
    /// let client = AsyncSntpClient::new().transport(TokioUdpTransport);
    /// # }
    /// ```
    pub fn transport<T2>(self, transport: T2) -> AsyncSntpClient<W, S, T2> {
        AsyncSntpClient {
            config: self.config,
            transport,
        }
    }

    /// Synchronize with the server
    ///
    /// Sends a request to the server and processes the reply. If no reply is received within timeout,
    /// then an error is returned.
    ///
    /// The server address can be of any type the transport accepts, the default transport
    /// accepts any [`ToServerAddrs`]. If the supplied server address resolves to multiple
    /// addresses, only the first one is used.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{AsyncSntpClient, SynchronizationResult, SynchronizationError};
    ///
    /// async fn local_time() -> Result<SynchronizationResult, SynchronizationError> {
    ///   let client = AsyncSntpClient::new();
    ///
    ///   client.synchronize("pool.ntp.org").await
    /// }
    /// # }
    /// ```
    pub async fn synchronize<A>(
        &self,
        server_address: A,
    ) -> Result<SynchronizationResult, SynchronizationError>
    where
        T: AsyncTransport<A>,
    {
        let mut socket = self
            .transport
            .open(server_address, &self.config.transport_options())
            .await?;

        let clock = LocalClock::start(&self.config.wall_clock, &self.config.steady_clock);
        let request = Request::new_with_transmit_time(clock.now());
        // Holds the request, then the reply; both may carry extension fields after the header
        let mut buffer = [0; Packet::MAX_LEN];

        socket.send(request.encode(&mut buffer)).await?;
        let (bytes_received, server_address) = socket.recv(&mut buffer).await?;
        let reply_time = clock.now();

        Reply::from_received_bytes(request, &buffer, bytes_received, server_address, reply_time)?
            .process()
    }

    /// Sets synchronization timeout
    ///
    /// Sets the time which the client waits for a reply after the request has been sent.
    /// Default is 3 seconds.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::AsyncSntpClient;
    /// use std::time::Duration;
    ///
    /// let mut client = AsyncSntpClient::new();
    /// client.set_timeout(Duration::from_secs(10));
    /// # }
    /// ```
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.config.timeout = timeout;
    }

    /// Set UDP bind address
    ///
    /// Sets the local address which is used to send/receive UDP packets. By default, it is
    /// "0.0.0.0:0" which means that IPv4 address and port are chosen automatically.
    ///
    /// To synchronize with IPv6 servers, you might need to set it to an IPv6 address.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::AsyncSntpClient;
    ///
    /// let mut client = AsyncSntpClient::new();
    /// client.set_bind_address("192.168.0.1:0".parse().unwrap());
    /// # }
    /// ```
    pub fn set_bind_address(&mut self, address: SocketAddr) {
        self.config.bind_address = address;
    }

    /// Set the configuration
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{Config, AsyncSntpClient};
    ///
    /// let client = AsyncSntpClient::new();
    /// let config = Config::default().bind_address("192.168.0.1:0".parse().unwrap());
    /// # }
    /// ```
    pub fn set_config(&mut self, config: Config<W, S>) {
        self.config = config
    }
}

#[cfg(feature = "async")]
impl Default for AsyncSntpClient {
    fn default() -> Self {
        AsyncSntpClient::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::io;
    use std::time::Instant;

    #[test]
    fn blocking_client_synchronizes_through_custom_transport() {
        // A server whose clock is 10 s ahead, replying instantly
        struct MockTransport;
        struct MockSocket {
            reply: Option<[u8; 72]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                server: SocketAddr,
                options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                assert_eq!(server, "192.0.2.1:123".parse().unwrap());
                assert_eq!(
                    *options,
                    TransportOptions {
                        bind_address: "127.0.0.1:0".parse().unwrap(),
                        connect: false,
                        timeout: Duration::from_secs(7),
                    }
                );
                Ok(MockSocket { reply: None })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                // Only the header is sent, not the whole buffer
                assert_eq!(data.len(), 48);
                // The transmit timestamp of the request (T1), in 2^-32 s since the era start
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time.wrapping_add(10 << 32).to_be_bytes();
                // The header followed by a 24-byte MAC, which the client ignores
                let mut reply = [0xab; 72];
                reply[..48].fill(0);
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[12..16].copy_from_slice(b"GPS\0");
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                // Room for a reply with extension fields
                assert_eq!(buffer.len(), 1024);
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        let config = Config::default()
            .bind_address("127.0.0.1:0".parse().unwrap())
            .connect_ip(false)
            .timeout(Duration::from_secs(7));
        let client = SntpClient::with_config_and_transport(config, MockTransport);

        let steady_time = Instant::now();
        let result = client
            .synchronize("192.0.2.1:123".parse::<SocketAddr>().unwrap())
            .unwrap();
        let elapsed = steady_time.elapsed();

        // offset = (2 * (T2 - T1) - delay) / 2, rounded towards zero
        let delay = result.round_trip_delay();
        assert!(delay >= NtpDuration::ZERO);
        assert!(delay.abs_as_std_duration() <= elapsed);
        assert_eq!(
            result.clock_offset(),
            NtpDuration::from_raw((2 * (10 << 32) - delay.to_raw()) / 2)
        );
        assert_eq!(result.stratum(), 1);
        assert_eq!(result.reference_identifier().to_string(), "GPS");
    }

    #[test]
    fn client_accepts_reply_length_beyond_buffer() {
        // recv() copies a valid 48-byte reply, but returns a length beyond the buffer (as if it
        // returned the length of a datagram it truncated instead of the bytes copied)
        struct MockTransport;
        struct MockSocket {
            reply: Option<[u8; Packet::HEADER_LEN]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                _server: SocketAddr,
                _options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                Ok(MockSocket { reply: None })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let mut reply = [0u8; Packet::HEADER_LEN];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&data[40..48]);
                reply[40..48].copy_from_slice(&data[40..48]);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((buffer.len() + 20, "192.0.2.1:123".parse().unwrap()))
            }
        }

        let client = SntpClient::new().transport(MockTransport);
        let result = client
            .synchronize("192.0.2.1:123".parse::<SocketAddr>().unwrap())
            .unwrap();

        assert_eq!(result.stratum(), 1);
    }

    #[test]
    fn blocking_client_returns_transport_error() {
        struct MockTransport;
        struct MockSocket;

        impl Transport<&str> for MockTransport {
            type Socket = MockSocket;

            fn open(&self, _server: &str, _options: &TransportOptions) -> io::Result<MockSocket> {
                Ok(MockSocket)
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, _data: &[u8]) -> io::Result<()> {
                Ok(())
            }

            fn recv(&mut self, _buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                Err(io::Error::new(io::ErrorKind::TimedOut, "no reply"))
            }
        }

        let client = SntpClient::new().transport(MockTransport);
        let error = client.synchronize("mock.server").unwrap_err();

        assert!(matches!(
            error,
            SynchronizationError::IOError(ref io_error) if io_error.kind() == io::ErrorKind::TimedOut
        ));
    }

    #[test]
    fn async_client_synchronizes_through_custom_transport() {
        // A server whose clock is 10 s behind, replying instantly
        struct MockTransport;
        struct MockSocket {
            reply: Option<[u8; 64]>,
        }

        impl AsyncTransport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            async fn open(
                &self,
                server: SocketAddr,
                options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                assert_eq!(server, "[2001:db8::1]:123".parse().unwrap());
                assert!(options.connect);
                Ok(MockSocket { reply: None })
            }
        }

        impl AsyncTransportSocket for MockSocket {
            async fn send(&mut self, data: &[u8]) -> io::Result<()> {
                // Only the header is sent, not the whole buffer
                assert_eq!(data.len(), 48);
                // The transmit timestamp of the request (T1), in 2^-32 s since the era start
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time.wrapping_sub(10 << 32).to_be_bytes();
                // The header followed by a 16-byte extension field (RFC 7822), which the client
                // ignores
                let mut reply = [0u8; 64];
                reply[48..52].copy_from_slice(&[0x01, 0x04, 0x00, 0x10]);
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 2; // stratum
                reply[12..16].copy_from_slice(&[1, 2, 3, 4]);
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                // Room for a reply with extension fields
                assert_eq!(buffer.len(), 1024);
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "[2001:db8::1]:123".parse().unwrap()))
            }
        }

        let client = AsyncSntpClient::with_config_and_transport(Config::default(), MockTransport);

        let steady_time = Instant::now();
        let future =
            std::pin::pin!(client.synchronize("[2001:db8::1]:123".parse::<SocketAddr>().unwrap()));
        // The mock never blocks, so a single poll completes the synchronization
        let result =
            match future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
                std::task::Poll::Ready(result) => result.unwrap(),
                std::task::Poll::Pending => panic!("mock transport future is pending"),
            };
        let elapsed = steady_time.elapsed();

        // offset = (2 * (T2 - T1) - delay) / 2, rounded towards zero
        let delay = result.round_trip_delay();
        assert!(delay >= NtpDuration::ZERO);
        assert!(delay.abs_as_std_duration() <= elapsed);
        assert_eq!(
            result.clock_offset(),
            NtpDuration::from_raw((-2 * (10 << 32) - delay.to_raw()) / 2)
        );
        assert_eq!(result.stratum(), 2);
    }
}
