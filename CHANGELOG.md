# Changlelog

## Unreleased
- High-level API, built on the low-level API: `SntpClock` (blocking) and `AsyncSntpClock` (asynchronous), a synchronized clock whose `now()` returns `SystemTime` and can replace `SystemTime::now()` (`now_ntp()` returns `NtpDate`). It is created from a client (`new()`, or `From` an `SntpClient` / `AsyncSntpClient`), reads the client's wall clock once, follows the time with the steady clock (unaffected by system clock changes), and synchronizes through the client, shows the local time until synchronized with `synchronize()`, and can be read while a synchronization runs. It does not allocate; share it by reference or in a `static`. `SntpClockSyncPolicy` sets how a synchronization is applied; `SntpClockSyncPolicy::Jump` (the default) steps the clock to the server time.
- **Breaking:** `SynchronizationResult` is the low-level measurement only (clock offset, round trip delay, server metadata): `datetime()` is removed. Use `SntpClock`, or add `clock_offset()` to a reading of the wall clock
- **Breaking:** time values are computed with exact integer arithmetic in NTP resolution (2^-32 s) instead of `f64`. `SntpDuration` is replaced by `NtpDuration` and `SntpDateTime` by `NtpDate`; `NtpTimestamp` (the wire format) is added. `NtpDuration::abs_as_std_duration()` and the conversion to `time::Duration` can no longer fail; `as_secs_f64()` is removed, use `abs_as_std_duration()` with `signum()` instead
- Clock offset and round trip delay use RFC 5905 era-independent timestamp differences, so they are correct across the 2036 NTP era rollover; `NtpTimestamp::to_date_near()` resolves the era of a wire timestamp
- The `time` feature requires `time` 0.3.55 or later: earlier versions narrow the seconds to `i64` before their range check, so converting an out-of-range `NtpDate` to `OffsetDateTime` could wrap around to a valid date instead of failing
- Replies whose timestamps would overflow the round trip delay are rejected with the new `ProtocolError::TimestampOverflow`
- **Breaking:** removed `chrono` support, as the crate is unmaintained: the `chrono` feature (previously enabled by default), `SntpDateTime::into_chrono_datetime()`, `SntpDuration::into_chrono_duration()` and the `chrono` `TryInto` implementations are gone. Use `into_system_time()` or the optional `time` feature instead
- System time is read only at the start of each synchronization (usually once, up to three times if a read takes longer than 1 ms), elapsed time is measured with the steady clock, so system clock changes no longer affect the result
- Custom clocks, e.g. for embedded systems: the wall clock (`WallClock` trait, default `StdWallClock` reading `SystemTime`) and the steady clock (`SteadyClock` trait, default `StdSteadyClock` reading `Instant`) can be set with `Config::wall_clock()` / `Config::steady_clock()`. Steady clock readings can be of any type whose difference is a `Duration`. `NtpDate::from_unix_timestamp()` is added
- **Breaking:** `Config`, `SntpClient` and `AsyncSntpClient` have type parameters for the clocks. They default to the std clocks, so code which does not name them keeps compiling
- Custom UDP transports, e.g. for embedded network stacks or other async runtimes: the `Transport` / `TransportSocket` (blocking) and `AsyncTransport` / `AsyncTransportSocket` (asynchronous) traits, set with `transport()` or `with_config_and_transport()` of the clients. The existing implementations are the defaults: `StdUdpTransport` and `TokioUdpTransport`. `Config`'s bind address, `connect_ip` and timeout are passed to the transport as `TransportOptions`
- **Breaking:** `SntpClient` and `AsyncSntpClient` have a third type parameter for the transport, defaulting to `StdUdpTransport` / `TokioUdpTransport`. `synchronize()` accepts any server address type the transport accepts (any `ToServerAddrs` for the default transports)
- `AsyncSntpClient` is available without the `async` feature (which now only adds the `tokio` based default transport, the type parameter defaults, `new()` and `with_config()`), so a custom asynchronous transport does not need `tokio`
- Replies longer than the 48-byte NTP header (with extension fields or a MAC) are received whole into a 1024-byte buffer and their header is used; previously the receive buffer was 48 bytes, so on platforms which fail instead of truncating a longer datagram (e.g. Windows) such replies were an error
- **Breaking:** the read timeout of the blocking client is reported as `std::io::ErrorKind::TimedOut` on all platforms (on Unix it used to be `WouldBlock`)

## 4.1.2
- Fixed leap indicator values, LastMinuteHas59Seconds and LastMinuteHas61Seconds were swapped
- Fixed formatting of IPv6 addresses
- Reject server replies with stratum greater than 16 and/or leap alarm

## 4.1.1
- Allow responses from NTPv3 servers

## 4.1.0
- Possible to use "non-connected" UDP sockets to receive multicast replies
- Fix parsing issue with IPv6 address strings in ToServerAddrs

## 4.0.0
- Correct typo in SynchronizationError (might break compilation)
- Helper function to check for Kiss-o'-death
- SntpDateTime is now convertible to SystemTime

## 3.0.2
- Added Default trait implementation for Config struct
- Documentation corrections

## 3.0.1
- Minor documentation corrections

## 3.0.0
- Core code made idependent of `chrono` crate, `chrono` feature is added to disable support for that crate
- Added support for returning results in `time` crate format

## 2.1.0
- New configuration API, which allows to set instance config without making it mutable

## 2.0.0
- Use tokio 1.0

## 1.0.3
- Proper IPv6 release
- Small documentation improvements

## 1.0.2
- ToServerAddrs is implmented for (String, u16)
- Fixed error handling cases related to socket handling

## 1.0.1
- Minor fix,corrected README

## 1.0.0
- New unified API with extending addressing support
- Methods to set default bind address

## 0.3.2
- Fix under/overflow on timestamps before 1970

## 0.3.1
- Fixed versions in documentation

## 0.3.0
- Method to set timeout, small fixes

## 0.2.0
- Added optional asynchronous API

## 0.1.0
- Initial release