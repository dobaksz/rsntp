[![](https://img.shields.io/crates/v/rsntp)](https://crates.io/crates/rsntp)
[![Rust](https://github.com/dobaksz/rsntp/actions/workflows/rust.yml/badge.svg?branch=master)](https://github.com/dobaksz/rsntp/actions/workflows/rust.yml)

# rsntp

An [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905.txt) compliant Simple Network Time Protocol (SNTP) client
library for Rust.

`rsntp` provides an API to synchronize time with SNTPv4 time servers with the following features:
* Provides both a synchronous (blocking) and an (optional) asynchronous, `tokio` based API
* Custom clocks and UDP transports, e.g. for embedded systems or other async runtimes
* Optional support for the `time` crate
* IPv6 support

## Usage

Add this to your `Cargo.toml`:

```toml
[dependencies]
rsntp = "4.1.2"
```

Obtain the current time with the blocking API:

```rust
use rsntp::SntpClient;
use std::time::SystemTime;

let client = SntpClient::new();
let result = client.synchronize("pool.ntp.org").unwrap();

let now: SystemTime = result.datetime().into_system_time().unwrap();

println!("Current time is: {:?}", now);
```

You can also use the asynchronous API to do the same:

```rust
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
* `SntpClient` and `AsyncSntpClient` have a third type parameter for the UDP transport (see
  [Custom transport](#custom-transport)). It defaults to the `std` and `tokio` based transports.
  The read timeout of the blocking client is reported as `std::io::ErrorKind::TimedOut` on all
  platforms (on Unix it used to be `WouldBlock`).

Support for the `chrono` crate was removed, because it is unmaintained. The `chrono` feature,
`SntpDateTime::into_chrono_datetime()`, `SntpDuration::into_chrono_duration()` and the
corresponding `TryInto` implementations are gone. If you still need `chrono` types, convert
through `std::time::SystemTime`, which `chrono` supports out of the box:

```rust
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

```rust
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
the amount of dependencies significantly. `AsyncSntpClient` is still available with a custom
transport (see [Custom transport](#custom-transport)).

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

```rust
use rsntp::{Config, NtpDate, SntpClient, SteadyClock, WallClock};
use std::ops::Sub;
use std::time::Duration;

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

```rust
use rsntp::{SntpClient, Transport, TransportOptions, TransportSocket};
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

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

```rust
use rsntp::{Config, SntpClient};
use std::net::Ipv6Addr;

let config = Config::default().bind_address((Ipv6Addr::UNSPECIFIED, 0).into());
let client = SntpClient::with_config(config);

let result = client.synchronize("2.pool.ntp.org").unwrap();

let unix_timestamp_utc = result.datetime().unix_timestamp();
```
