#![cfg_attr(
    all(feature = "async", feature = "time"),
    doc = r##"
# rsntp

An [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905.txt) compliant Simple Network Time Protocol (SNTP) client
library for Rust.

`rsntp` provides an API to synchronize time with SNTPv4 time servers with the following features:
* Provides both a synchronous (blocking) and an (optional) asynchronous, `tokio` based API
* Optional support for the `time` crate
* IPv6 support

## Usage

Add this to your `Cargo.toml`:

```toml
[dependencies]
rsntp = "4.1.2"
```

Obtain the current time with the blocking API:

```no_run
use rsntp::SntpClient;
use std::time::SystemTime;

let client = SntpClient::new();
let result = client.synchronize("pool.ntp.org").unwrap();

let now: SystemTime = result.datetime().into_system_time().unwrap();

println!("Current time is: {:?}", now);
```

You can also use the asynchronous API to do the same:

```no_run
use rsntp::AsyncSntpClient;
use std::time::SystemTime;

async fn current_time() -> SystemTime {
  let client = AsyncSntpClient::new();
  let result = client.synchronize("pool.ntp.org").await.unwrap();

  result.datetime().into_system_time().unwrap()
}
```

## API changes in version 5.0

Time values are now computed with exact integer arithmetic in NTP resolution (2^-32 seconds)
instead of `f64`. `SntpDuration` and `SntpDateTime` are replaced by `NtpDuration` and `NtpDate`,
and the wire format timestamp is available as `NtpTimestamp`:

* `clock_offset()` and `round_trip_delay()` return `NtpDuration`. `signum()` and
  `abs_as_std_duration()` are still available, the latter can no longer fail. `as_secs_f64()` is
  removed, use `abs_as_std_duration()` with `signum()` instead. The conversion to
  `time::Duration` is now infallible (`From` instead of `TryInto`).
* `datetime()` returns `NtpDate`, the synchronized time at the moment of the call. Call
  `datetime()` again to get a later time, instead of converting the same value again.
  `into_system_time()`, `unix_timestamp()` and `into_offset_date_time()` are still available.
* `Config`, `SntpClient`, `AsyncSntpClient` and `SynchronizationResult` have type parameters for the
  clocks (see [Custom clocks](#custom-clocks)). They default to the clocks of the standard
  library, so code which does not name them keeps compiling.

Support for the `chrono` crate was removed, because it is unmaintained. The `chrono` feature,
`SntpDateTime::into_chrono_datetime()`, `SntpDuration::into_chrono_duration()` and the
corresponding `TryInto` implementations are gone. If you still need `chrono` types, convert
through `std::time::SystemTime`, which `chrono` supports out of the box:

```ignore
let datetime: chrono::DateTime<chrono::Utc> = result.datetime().into_system_time()?.into();
let clock_offset = chrono::Duration::from_std(result.clock_offset().abs_as_std_duration())?
    * result.clock_offset().signum();
```

## Support for the `time` crate

`SynchronizationResult` returns time and date data in crate-independent types (`NtpDate` and
`NtpDuration`), which can be converted to `std::time` types. Conversion to the types of the `time`
crate can be enabled with the `time` feature:

```toml
[dependencies]
rsntp = { version = "4.1.2", features = ["time"] }
```

```no_run
use rsntp::SntpClient;

let client = SntpClient::new();
let result = client.synchronize("pool.ntp.org").unwrap();

let utc_time = result
  .datetime()
  .into_offset_date_time()
  .unwrap();

println!("UTC time is: {}", utc_time);
```

## Disabling asynchronous API

The asynchronous API is enabled by default, but you can disable it. Disabling it
has the advantage that it removes the dependency to `tokio`, which reduces
the amount of dependencies significantly.

```toml
[dependencies]
rsntp = { version = "4.1.2", default-features = false }
```

## System suspend

`SynchronizationResult::datetime()` calculates the current time by adding the time elapsed since
synchronization to the synchronized time. The elapsed time is measured with the steady clock
(by default `std::time::Instant`), so changes to the system clock do not affect it. However, on
some platforms (e.g. Linux and macOS) `std::time::Instant` does not advance while the system is
suspended.
If the system was suspended after synchronization, `datetime()` falls behind by the duration of
the suspension, so synchronize again after the system resumes.

The same applies if the system is suspended during synchronization: if the server reply arrives
before the suspension but is only read after resuming, the synchronization succeeds with a small
round trip delay, but `datetime()` is already behind by the duration of the suspension.

## Custom clocks

By default, `rsntp` reads the system clock (`std::time::SystemTime`) at the start of each
synchronization (usually once, up to three times if a read takes longer than 1 ms), and measures
the elapsed time with the steady clock (`std::time::Instant`).
Where those are not available or not usable, e.g. on embedded systems, you can provide your own
clocks by implementing the `WallClock` and `SteadyClock` traits.

The wall clock returns the current date as `NtpDate`. Its error is compensated by the clock
offset, so it only needs to be within about 68 years of the actual time: a system without a
real-time clock can return a fixed date.

The readings of the steady clock can be of any type, as long as subtracting two of them yields
the elapsed time as `std::time::Duration`. Rust does not allow implementing `Sub` for a raw
`u64`, so wrap the counter value into a newtype:

```no_run
use rsntp::{Config, NtpDate, SntpClient, SteadyClock, WallClock};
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
let client = SntpClient::with_config(config);
let result = client.synchronize("pool.ntp.org").unwrap();

let unix_timestamp_utc = result.datetime().unix_timestamp().unwrap();
```

The custom clocks are not used for the timeout, that is still measured by the operating system
(or by `tokio` in the asynchronous API).

For a complete example see `examples/posix_clocks.rs`, which builds the clocks on the POSIX
`clock_gettime()`. On Linux its steady clock is `CLOCK_BOOTTIME`, which also counts while the
system is suspended.

## IPv6 support

`rsntp` supports IPv6, but for compatibility reasons, it binds its UDP socket to an
IPv4 address (0.0.0.0) by default. That might prevent synchronization with IPv6 servers.

To use IPv6, you need to set an IPv6 bind address:

```no_run
use rsntp::{Config, SntpClient};
use std::net::Ipv6Addr;

let config = Config::default().bind_address((Ipv6Addr::UNSPECIFIED, 0).into());
let client = SntpClient::with_config(config);

let result = client.synchronize("2.pool.ntp.org").unwrap();

let unix_timestamp_utc = result.datetime().unix_timestamp();
```
"##
)]

mod clock;
mod core_logic;
mod error;
mod ntp_time;
mod packet;
mod result;
mod to_server_addrs;

pub use clock::{StdSteadyClock, StdWallClock, SteadyClock, WallClock};
pub use error::{ConversionError, KissCode, ProtocolError, SynchronizationError};
pub use ntp_time::{NtpDate, NtpDuration, NtpTimestamp};
pub use packet::{LeapIndicator, ReferenceIdentifier};
pub use result::SynchronizationResult;
pub use to_server_addrs::ToServerAddrs;

use clock::Clock;
use core_logic::{Reply, Request};
use packet::Packet;
use std::default::Default;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

#[cfg(feature = "async")]
use tokio::time::timeout;

const SNTP_PORT: u16 = 123;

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
    /// It does not affect the timeout, that is measured by the operating system (or by `tokio`
    /// in the asynchronous API).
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
/// The type parameters are the clocks used for synchronization, by default the clocks of the
/// standard library. They are set in the [`Config`], see [`Config::wall_clock()`] and
/// [`Config::steady_clock()`].
#[derive(Clone, Debug, Hash)]
pub struct SntpClient<W = StdWallClock, S = StdSteadyClock> {
    config: Config<W, S>,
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
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient};
    ///
    /// let client = SntpClient::with_config(Config::default());
    /// ```
    pub fn with_config(config: Config<W, S>) -> SntpClient<W, S> {
        SntpClient { config }
    }

    /// Synchronize with the server
    ///
    /// Sends a request to the server, waits for the reply, and processes it. This is a blocking call
    /// and can block for a long time. After sending the request, it waits for a timeout; if no
    /// reply is received, an error is returned.
    ///
    /// If the supplied server address resolves to multiple addresses, only the first one is used.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org");
    /// ```
    pub fn synchronize<A: ToServerAddrs>(
        &self,
        server_address: A,
    ) -> Result<SynchronizationResult<S>, SynchronizationError> {
        let socket = std::net::UdpSocket::bind(self.config.bind_address)?;
        let remote_address = server_address.to_server_addrs(SNTP_PORT);

        socket.set_read_timeout(Some(self.config.timeout))?;
        if self.config.connect_ip {
            socket.connect(&remote_address)?;
        }

        let clock = Clock::start(&self.config.wall_clock, &self.config.steady_clock);
        let request = Request::new_with_transmit_time(clock.now());
        let mut receive_buffer = [0; Packet::ENCODED_LEN];

        if self.config.connect_ip {
            socket.send(&request.as_bytes())?;
        } else {
            socket.send_to(&request.as_bytes(), &remote_address)?;
        }
        let (bytes_received, server_address) = socket.recv_from(&mut receive_buffer)?;
        let reply_time = clock.now();

        let reply = Reply::new_with_reply_time(
            request,
            Packet::from_bytes(&receive_buffer[..bytes_received], server_address)?,
            reply_time,
            clock,
        );

        reply.process()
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
/// Only available when async feature is enabled (which is the default)
///
/// This is the main entry point of the asynchronous API.
///
/// The type parameters are the clocks used for synchronization, by default the clocks of the
/// standard library. They are set in the [`Config`], see [`Config::wall_clock()`] and
/// [`Config::steady_clock()`].
#[cfg(feature = "async")]
pub struct AsyncSntpClient<W = StdWallClock, S = StdSteadyClock> {
    config: Config<W, S>,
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
        AsyncSntpClient { config }
    }

    /// Synchronize with the server
    ///
    /// Only available when async feature is enabled (which is the default)
    ///
    /// Sends a request to the server and processes the reply. If no reply is received within timeout,
    /// then an error is returned. If the supplied server address resolves to multiple addresses,
    /// only the first one is used.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{AsyncSntpClient, SynchronizationResult, SynchronizationError};
    ///
    /// async fn local_time() -> Result<SynchronizationResult, SynchronizationError> {
    ///   let client = AsyncSntpClient::new();
    ///   
    ///   client.synchronize("pool.ntp.org").await
    /// }
    /// ```
    pub async fn synchronize<A: ToServerAddrs>(
        &self,
        server_address: A,
    ) -> Result<SynchronizationResult<S>, SynchronizationError> {
        let mut receive_buffer = [0; Packet::ENCODED_LEN];
        let remote_address = server_address.to_server_addrs(SNTP_PORT);

        let socket = tokio::net::UdpSocket::bind(self.config.bind_address).await?;
        if self.config.connect_ip {
            socket.connect(&remote_address).await?;
        }

        let clock = Clock::start(&self.config.wall_clock, &self.config.steady_clock);
        let request = Request::new_with_transmit_time(clock.now());

        if self.config.connect_ip {
            socket.send(&request.as_bytes()).await?;
        } else {
            socket.send_to(&request.as_bytes(), &remote_address).await?;
        }

        let result_future = timeout(self.config.timeout, socket.recv_from(&mut receive_buffer));

        let (bytes_received, server_address) = result_future.await.map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Timeout while waiting for server reply",
            )
        })??;
        let reply_time = clock.now();

        let reply = Reply::new_with_reply_time(
            request,
            Packet::from_bytes(&receive_buffer[..bytes_received], server_address)?,
            reply_time,
            clock,
        );

        reply.process()
    }

    /// Sets synchronization timeout
    ///
    /// Sets the time which the client waits for a reply after the request has been sent.
    /// Default is 3 seconds.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::AsyncSntpClient;
    /// use std::time::Duration;
    ///
    /// let mut client = AsyncSntpClient::new();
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
    /// use rsntp::AsyncSntpClient;
    ///
    /// let mut client = AsyncSntpClient::new();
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
    /// use rsntp::{Config, AsyncSntpClient};
    ///
    /// let client = AsyncSntpClient::new();
    /// let config = Config::default().bind_address("192.168.0.1:0".parse().unwrap());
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
