use crate::clock::{LocalClock, StdSteadyClock, SteadyClock, WallClock};
use crate::error::SynchronizationError;
use crate::ntp_time::{NtpDate, NtpDuration};
use crate::result::SynchronizationResult;
#[cfg(feature = "async")]
use crate::transport::TokioUdpTransport;
use crate::transport::{AsyncTransport, StdUdpTransport, Transport};
use crate::{AsyncSntpClient, Config, SntpClient};
use std::sync::{PoisonError, RwLock};
use std::time::SystemTime;

/// How a [`SntpClock`] or an [`AsyncSntpClock`] applies the result of a synchronization
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SntpClockSyncPolicy {
    /// Each successful synchronization steps the clock to the server time at once
    ///
    /// The clock jumps by the difference between its time and the server time, forwards or
    /// backwards. To synchronize the clock only once, call `synchronize()` once.
    #[default]
    Jump,
}

/// The synchronization state shared by [`SntpClock`] and [`AsyncSntpClock`]
///
/// The local time of a synchronized clock is the wall clock of its client, a [`LocalClock`], so
/// the clock offsets the client measures are relative to exactly the clock they are applied to.
struct SyncState {
    offset: RwLock<Option<NtpDuration>>,
    policy: SntpClockSyncPolicy,
}

impl SyncState {
    fn new() -> SyncState {
        SyncState {
            offset: RwLock::new(None),
            policy: SntpClockSyncPolicy::default(),
        }
    }

    /// Starts the local time from the clocks of `config`, and returns the config with it as the
    /// wall clock
    fn local_config<W: WallClock, S: SteadyClock>(
        config: Config<W, S>,
    ) -> Config<LocalClock<S>, S> {
        let local_clock = LocalClock::start(&config.wall_clock, &config.steady_clock);
        config.wall_clock(local_clock)
    }

    fn now<S: SteadyClock>(&self, local_clock: &LocalClock<S>) -> SystemTime {
        self.now_ntp(local_clock)
            .into_system_time()
            .expect("the time of the clock is out of the range of SystemTime")
    }

    fn now_ntp<S: SteadyClock>(&self, local_clock: &LocalClock<S>) -> NtpDate {
        // The local clock is read under the guard, so a synchronization cannot apply a new offset
        // between reading it and reading the offset
        let offset = self.offset.read().unwrap_or_else(PoisonError::into_inner);
        local_clock.now() + offset.unwrap_or(NtpDuration::ZERO)
    }

    fn offset(&self) -> Option<NtpDuration> {
        // Writers only store a value, they cannot panic while holding the lock
        *self.offset.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(&self, result: &SynchronizationResult) {
        match self.policy {
            SntpClockSyncPolicy::Jump => {
                *self.offset.write().unwrap_or_else(PoisonError::into_inner) =
                    Some(result.clock_offset());
            }
        }
    }
}

impl std::fmt::Debug for SyncState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncState")
            .field("offset", &self.offset())
            .field("policy", &self.policy)
            .finish()
    }
}

/// A clock synchronized with SNTP (high-level, blocking API)
///
/// It tells the current time like [`SystemTime::now()`], but its time is corrected by
/// synchronizing it with an SNTP server. It can be used right after it is created: until the first
/// successful synchronization it shows the local time. How it applies a synchronization is set by
/// its [`SntpClockSyncPolicy`]; with the default, [`SntpClockSyncPolicy::Jump`], it steps to the
/// server time. [`AsyncSntpClock`] is the same clock, synchronized asynchronously.
///
/// It is built on the low-level API: it is created from an [`SntpClient`] and synchronizes
/// through its [`synchronize()`](SntpClient::synchronize). When it is created, it reads the
/// client's wall clock (by default the system clock) once, and follows the time from there on
/// with the steady clock (by default [`std::time::Instant`]). That is the local time of the clock;
/// the client's wall clock is replaced with it, so the client measures the clock offset against
/// it. Later changes to the system clock do not affect it. See
/// [System suspend](crate#system-suspend) for a limitation of [`std::time::Instant`].
///
/// The type parameters are the transport and the steady clock of the client.
///
/// The clock does not allocate. It is synchronized through a shared reference, so it can be read
/// while a synchronization is in progress, e.g. on another thread. To share it, pass references to
/// it, or put it in a `static`. It is `Send` and `Sync` if the transport, the steady clock and the
/// readings of the steady clock are (the default ones are).
///
/// # Example
///
/// ```no_run
/// use rsntp::SntpClock;
/// use std::time::SystemTime;
///
/// let clock = SntpClock::new();
/// clock.synchronize("pool.ntp.org").unwrap();
///
/// let now: SystemTime = clock.now();
/// ```
pub struct SntpClock<T = StdUdpTransport, S: SteadyClock = StdSteadyClock> {
    state: SyncState,
    client: SntpClient<LocalClock<S>, S, T>,
}

/// A clock synchronized with SNTP (high-level, asynchronous API)
///
/// The same as [`SntpClock`], but it is created from an [`AsyncSntpClient`] and
/// [`synchronize()`](Self::synchronize) is asynchronous. See [`SntpClock`] for details.
///
/// The type parameters are the transport and the steady clock of the client. The default
/// transport `TokioUdpTransport`, [`new()`](Self::new) and [`Default`] are only available when
/// the `async` feature is enabled (which is the default); without it, create the clock from an
/// [`AsyncSntpClient`] with a custom transport.
///
/// # Example
///
/// A clock in a `static`, synchronized by a spawned task:
///
/// ```no_run
/// # #[cfg(feature = "async")] {
/// use rsntp::AsyncSntpClock;
/// use std::sync::LazyLock;
///
/// static CLOCK: LazyLock<AsyncSntpClock> = LazyLock::new(AsyncSntpClock::new);
///
/// async fn start_synchronization() {
///     tokio::spawn(CLOCK.synchronize("pool.ntp.org"));
/// }
/// # }
/// ```
#[cfg(feature = "async")]
pub struct AsyncSntpClock<T = TokioUdpTransport, S: SteadyClock = StdSteadyClock> {
    state: SyncState,
    client: AsyncSntpClient<LocalClock<S>, S, T>,
}

/// A clock synchronized with SNTP (high-level, asynchronous API)
///
/// The same as [`SntpClock`], but it is created from an [`AsyncSntpClient`] and
/// [`synchronize()`](Self::synchronize) is asynchronous. See [`SntpClock`] for details.
///
/// The type parameters are the transport and the steady clock of the client. The default
/// transport `TokioUdpTransport`, `new()` and `Default` are only available when the `async`
/// feature is enabled (which is the default); without it, create the clock from an
/// [`AsyncSntpClient`] with a custom transport.
#[cfg(not(feature = "async"))]
pub struct AsyncSntpClock<T, S: SteadyClock = StdSteadyClock> {
    state: SyncState,
    client: AsyncSntpClient<LocalClock<S>, S, T>,
}

// The client is an internal detail, so it is left out of the debug output
impl<T, S: SteadyClock> std::fmt::Debug for SntpClock<T, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SntpClock")
            .field("offset", &self.state.offset())
            .field("policy", &self.state.policy)
            .finish()
    }
}

impl<T, S: SteadyClock> std::fmt::Debug for AsyncSntpClock<T, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncSntpClock")
            .field("offset", &self.state.offset())
            .field("policy", &self.state.policy)
            .finish()
    }
}

impl SntpClock {
    /// Creates a clock with the default client, [`SntpClient::new()`]
    ///
    /// It shows the system time until it is synchronized.
    ///
    /// # Example
    ///
    /// ```
    /// use rsntp::SntpClock;
    ///
    /// let clock = SntpClock::new();
    /// assert!(!clock.is_synchronized());
    /// ```
    pub fn new() -> SntpClock {
        SntpClock::from(SntpClient::new())
    }
}

impl Default for SntpClock {
    fn default() -> Self {
        SntpClock::new()
    }
}

#[cfg(feature = "async")]
impl AsyncSntpClock {
    /// Creates a clock with the default client, [`AsyncSntpClient::new()`]
    ///
    /// Only available when the `async` feature is enabled (which is the default). It shows the
    /// system time until it is synchronized.
    ///
    /// # Example
    ///
    /// ```
    /// use rsntp::AsyncSntpClock;
    ///
    /// let clock = AsyncSntpClock::new();
    /// assert!(!clock.is_synchronized());
    /// ```
    pub fn new() -> AsyncSntpClock {
        AsyncSntpClock::from(AsyncSntpClient::new())
    }
}

#[cfg(feature = "async")]
impl Default for AsyncSntpClock {
    fn default() -> Self {
        AsyncSntpClock::new()
    }
}

impl<W: WallClock, S: SteadyClock, T> From<SntpClient<W, S, T>> for SntpClock<T, S> {
    /// Creates a clock which synchronizes through the client
    ///
    /// The wall clock of the client is read now, and replaced with the local time of the clock.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::{Config, SntpClient, SntpClock};
    /// use std::time::Duration;
    ///
    /// let client = SntpClient::with_config(Config::default().timeout(Duration::from_secs(10)));
    /// let clock = SntpClock::from(client);
    /// clock.synchronize("pool.ntp.org").unwrap();
    /// ```
    fn from(client: SntpClient<W, S, T>) -> Self {
        SntpClock {
            state: SyncState::new(),
            client: SntpClient::with_config_and_transport(
                SyncState::local_config(client.config),
                client.transport,
            ),
        }
    }
}

impl<W: WallClock, S: SteadyClock, T> From<AsyncSntpClient<W, S, T>> for AsyncSntpClock<T, S> {
    /// Creates a clock which synchronizes through the client
    ///
    /// The wall clock of the client is read now, and replaced with the local time of the clock.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{AsyncSntpClient, AsyncSntpClock, Config};
    /// use std::time::Duration;
    ///
    /// async fn synchronized_clock() -> AsyncSntpClock {
    ///     let config = Config::default().timeout(Duration::from_secs(10));
    ///     let clock = AsyncSntpClock::from(AsyncSntpClient::with_config(config));
    ///     clock.synchronize("pool.ntp.org").await.unwrap();
    ///     clock
    /// }
    /// # }
    /// ```
    fn from(client: AsyncSntpClient<W, S, T>) -> Self {
        AsyncSntpClock {
            state: SyncState::new(),
            client: AsyncSntpClient::with_config_and_transport(
                SyncState::local_config(client.config),
                client.transport,
            ),
        }
    }
}

impl<T, S: SteadyClock> SntpClock<T, S> {
    /// Sets the synchronization policy
    ///
    /// # Example
    ///
    /// ```
    /// use rsntp::{SntpClock, SntpClockSyncPolicy};
    ///
    /// let clock = SntpClock::new().sync_policy(SntpClockSyncPolicy::Jump);
    /// ```
    pub fn sync_policy(mut self, policy: SntpClockSyncPolicy) -> Self {
        self.state.policy = policy;
        self
    }

    /// Returns with the current time
    ///
    /// It is a replacement for [`SystemTime::now()`]: the synchronized time, or the local time if
    /// the clock has not been synchronized yet.
    ///
    /// # Panics
    ///
    /// If the time is out of the range of [`SystemTime`]. That can only happen with a custom wall
    /// clock or server far off the actual time; use [`now_ntp()`](Self::now_ntp) to handle it.
    ///
    /// # Example
    ///
    /// ```
    /// use rsntp::SntpClock;
    /// use std::time::SystemTime;
    ///
    /// let clock = SntpClock::new();
    /// let now: SystemTime = clock.now();
    /// ```
    pub fn now(&self) -> SystemTime {
        self.state.now(&self.client.config.wall_clock)
    }

    /// Returns with the current time as [`NtpDate`]
    ///
    /// The same time as [`now()`](Self::now), in NTP resolution. It can be converted to other
    /// types, e.g. to `time::OffsetDateTime` with the `time` feature.
    ///
    /// # Example
    ///
    /// ```
    /// use rsntp::SntpClock;
    ///
    /// let clock = SntpClock::new();
    /// let unix_timestamp = clock.now_ntp().unix_timestamp().unwrap();
    /// ```
    pub fn now_ntp(&self) -> NtpDate {
        self.state.now_ntp(&self.client.config.wall_clock)
    }

    /// Returns whether the clock has been synchronized successfully
    pub fn is_synchronized(&self) -> bool {
        self.state.offset().is_some()
    }

    /// Synchronizes the clock with the server
    ///
    /// It calls the client's [`synchronize()`](SntpClient::synchronize), so the server address
    /// can be of any type the transport accepts; the default transport accepts any
    /// [`ToServerAddrs`](crate::ToServerAddrs).
    ///
    /// On success the clock is adjusted according to its [`SntpClockSyncPolicy`], and the
    /// measurement is returned, with the clock offset relative to the local time of the clock
    /// (without previous synchronizations). On failure the clock stays as it is.
    ///
    /// The clock can be read while it is synchronized, e.g. on another thread.
    ///
    /// # Example
    ///
    /// Synchronize in the background, while the clock is already in use:
    ///
    /// ```no_run
    /// use rsntp::SntpClock;
    ///
    /// let clock = SntpClock::new();
    ///
    /// std::thread::scope(|scope| {
    ///     scope.spawn(|| clock.synchronize("pool.ntp.org"));
    ///
    ///     println!("Local time: {:?}", clock.now());
    /// });
    ///
    /// println!("Synchronized time: {:?}", clock.now());
    /// ```
    pub fn synchronize<A>(
        &self,
        server_address: A,
    ) -> Result<SynchronizationResult, SynchronizationError>
    where
        T: Transport<A>,
    {
        let result = self.client.synchronize(server_address)?;
        self.state.apply(&result);
        Ok(result)
    }
}

impl<T, S: SteadyClock> AsyncSntpClock<T, S> {
    /// Sets the synchronization policy
    ///
    /// # Example
    ///
    /// ```
    /// # #[cfg(feature = "async")] {
    /// use rsntp::{AsyncSntpClock, SntpClockSyncPolicy};
    ///
    /// let clock = AsyncSntpClock::new().sync_policy(SntpClockSyncPolicy::Jump);
    /// # }
    /// ```
    pub fn sync_policy(mut self, policy: SntpClockSyncPolicy) -> Self {
        self.state.policy = policy;
        self
    }

    /// Returns with the current time
    ///
    /// See [`SntpClock::now()`].
    pub fn now(&self) -> SystemTime {
        self.state.now(&self.client.config.wall_clock)
    }

    /// Returns with the current time as [`NtpDate`]
    ///
    /// See [`SntpClock::now_ntp()`].
    pub fn now_ntp(&self) -> NtpDate {
        self.state.now_ntp(&self.client.config.wall_clock)
    }

    /// Returns whether the clock has been synchronized successfully
    pub fn is_synchronized(&self) -> bool {
        self.state.offset().is_some()
    }

    /// Synchronizes the clock with the server
    ///
    /// It calls the client's [`synchronize()`](AsyncSntpClient::synchronize), otherwise it is
    /// the same as [`SntpClock::synchronize()`]. The clock can be read while it is synchronized,
    /// e.g. in another task.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # #[cfg(feature = "async")] {
    /// use rsntp::AsyncSntpClock;
    /// use std::time::SystemTime;
    ///
    /// async fn current_time() -> SystemTime {
    ///     let clock = AsyncSntpClock::new();
    ///     clock.synchronize("pool.ntp.org").await.unwrap();
    ///     clock.now()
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
        let result = self.client.synchronize(server_address).await?;
        self.state.apply(&result);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{AsyncTransportSocket, TransportOptions, TransportSocket};
    use crate::Config;
    use std::cell::Cell;
    use std::future::Future;
    use std::io;
    use std::net::SocketAddr;
    use std::ops::Sub;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn unsynchronized_clock_shows_local_time() {
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        #[derive(Clone)]
        struct Counter(Rc<Cell<u64>>);

        impl SteadyClock for Counter {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                Nanos(self.0.get())
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let counter = Rc::new(Cell::new(5_000_000_000));
        let config = Config::default()
            .wall_clock(FixedWallClock(date))
            .steady_clock(Counter(counter.clone()));
        let clock = SntpClock::from(SntpClient::with_config(config));

        assert_eq!(clock.now_ntp(), date);

        counter.set(counter.get() + 3_000_000_000);

        assert_eq!(clock.now_ntp(), date + NtpDuration::from_secs(3));
        assert_eq!(
            clock.now(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_003)
        );
        assert!(!clock.is_synchronized());
    }

    #[test]
    fn synchronization_jumps_to_server_time() {
        // A server whose clock is ahead by the seconds in the cell (None: it never replies),
        // replying instantly
        struct MockTransport(Rc<Cell<Option<i32>>>);
        struct MockSocket {
            offset: Option<i32>,
            reply: Option<[u8; 48]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                _server: SocketAddr,
                _options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                Ok(MockSocket {
                    offset: self.0.get(),
                    reply: None,
                })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let Some(offset) = self.offset else {
                    return Ok(());
                };
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time
                    .wrapping_add_signed(i64::from(offset) << 32)
                    .to_be_bytes();
                let mut reply = [0u8; 48];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let Some(reply) = self.reply.take() else {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no reply"));
                };
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        // The steady clock stands still, so the round trip delay is zero
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        #[derive(Clone)]
        struct FixedSteadyClock;

        impl SteadyClock for FixedSteadyClock {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                Nanos(1_000_000_000)
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let server_offset = Rc::new(Cell::new(Some(10)));
        let config = Config::default()
            .wall_clock(FixedWallClock(date))
            .steady_clock(FixedSteadyClock);
        let clock = SntpClock::from(
            SntpClient::with_config(config).transport(MockTransport(server_offset.clone())),
        );
        let server = "192.0.2.1:123".parse::<SocketAddr>().unwrap();

        let result = clock.synchronize(server).unwrap();

        assert_eq!(result.clock_offset(), NtpDuration::from_secs(10));
        assert_eq!(result.round_trip_delay(), NtpDuration::ZERO);
        assert!(clock.is_synchronized());
        assert_eq!(clock.now_ntp(), date + NtpDuration::from_secs(10));
        assert_eq!(
            clock.now(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_010)
        );

        // The offset is measured against the local time, not the synchronized one, and replaces
        // the previous offset
        server_offset.set(Some(-5));
        let result = clock.synchronize(server).unwrap();

        assert_eq!(result.clock_offset(), NtpDuration::from_secs(-5));
        assert_eq!(clock.now_ntp(), date - NtpDuration::from_secs(5));
    }

    #[test]
    fn failed_synchronization_keeps_the_clock() {
        // A server whose clock is ahead by the seconds in the cell (None: it never replies),
        // replying instantly
        struct MockTransport(Rc<Cell<Option<i32>>>);
        struct MockSocket {
            offset: Option<i32>,
            reply: Option<[u8; 48]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                _server: SocketAddr,
                _options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                Ok(MockSocket {
                    offset: self.0.get(),
                    reply: None,
                })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let Some(offset) = self.offset else {
                    return Ok(());
                };
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time
                    .wrapping_add_signed(i64::from(offset) << 32)
                    .to_be_bytes();
                let mut reply = [0u8; 48];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let Some(reply) = self.reply.take() else {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no reply"));
                };
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        // The steady clock stands still, so the round trip delay is zero
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        #[derive(Clone)]
        struct FixedSteadyClock;

        impl SteadyClock for FixedSteadyClock {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                Nanos(1_000_000_000)
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let server_offset = Rc::new(Cell::new(None));
        let config = Config::default()
            .wall_clock(FixedWallClock(date))
            .steady_clock(FixedSteadyClock);
        let clock = SntpClock::from(
            SntpClient::with_config(config).transport(MockTransport(server_offset.clone())),
        );
        let server = "192.0.2.1:123".parse::<SocketAddr>().unwrap();

        assert!(clock.synchronize(server).is_err());
        assert!(!clock.is_synchronized());
        assert_eq!(clock.now_ntp(), date);

        server_offset.set(Some(10));
        clock.synchronize(server).unwrap();
        server_offset.set(None);
        assert!(clock.synchronize(server).is_err());

        assert!(clock.is_synchronized());
        assert_eq!(clock.now_ntp(), date + NtpDuration::from_secs(10));
    }

    #[test]
    fn pause_while_starting_does_not_skew_the_clock() {
        // A server whose clock is 10 s ahead of the true time (1_000_000 s plus the counter), replying
        // instantly
        struct MockTransport(Rc<Cell<u64>>);
        struct MockSocket {
            counter: Rc<Cell<u64>>,
            offset: i32,
            reply: Option<[u8; 48]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                _server: SocketAddr,
                _options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                Ok(MockSocket {
                    counter: self.0.clone(),
                    offset: 10,
                    reply: None,
                })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = {
                    let _ = transmit_time;
                    let counter_secs = (self.counter.get() / 1_000_000_000) as i32;
                    (NtpDate::UNIX_EPOCH
                        + NtpDuration::from_secs(1_000_000 + counter_secs + self.offset))
                    .timestamp()
                    .to_raw()
                    .to_be_bytes()
                };
                let mut reply = [0u8; 48];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        // Counts nanoseconds of the true time; the read number `pause_at` is delayed by 2 s, as if
        // the thread was paused just before it
        #[derive(Clone)]
        struct PausingCounter {
            nanos: Rc<Cell<u64>>,
            reads: Rc<Cell<u32>>,
            pause_at: u32,
        }

        impl SteadyClock for PausingCounter {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() == self.pause_at {
                    self.nanos.set(self.nanos.get() + 2_000_000_000);
                }
                Nanos(self.nanos.get())
            }
        }

        // Shows the true time exactly
        struct TrueWallClock(Rc<Cell<u64>>);

        impl WallClock for TrueWallClock {
            fn now(&self) -> NtpDate {
                let counter_secs = (self.0.get() / 1_000_000_000) as i32;
                NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000 + counter_secs)
            }
        }

        // The pause hits the sampling of the clock when it is created, or when the client starts
        // the synchronization, but not the round trip
        for pause_at in 1..=5 {
            let nanos = Rc::new(Cell::new(0));
            let config = Config::default()
                .wall_clock(TrueWallClock(nanos.clone()))
                .steady_clock(PausingCounter {
                    nanos: nanos.clone(),
                    reads: Rc::new(Cell::new(0)),
                    pause_at,
                });
            let clock = SntpClock::from(
                SntpClient::with_config(config).transport(MockTransport(nanos.clone())),
            );
            let server = "192.0.2.1:123".parse::<SocketAddr>().unwrap();

            for _ in 0..2 {
                clock.synchronize(server).unwrap();

                let counter_secs = (nanos.get() / 1_000_000_000) as i32;
                assert_eq!(
                    clock.now_ntp(),
                    NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000 + counter_secs + 10),
                    "pause at read {pause_at}"
                );
            }
        }
    }

    #[test]
    fn concurrent_read_does_not_mix_old_reading_with_new_offset() {
        // A server whose clock is ahead by the seconds in the atomic, replying
        // instantly
        struct MockTransport(Arc<AtomicI32>);
        struct MockSocket {
            offset: i32,
            reply: Option<[u8; 48]>,
        }

        impl Transport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            fn open(
                &self,
                _server: SocketAddr,
                _options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                Ok(MockSocket {
                    offset: self.0.load(Ordering::SeqCst),
                    reply: None,
                })
            }
        }

        impl TransportSocket for MockSocket {
            fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time
                    .wrapping_add_signed(i64::from(self.offset) << 32)
                    .to_be_bytes();
                let mut reply = [0u8; 48];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 1; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        // Stands still; when armed, the next read signals that it has been made, then waits for
        // a signal to return (or for a timeout)
        type Gate = Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>;

        #[derive(Clone)]
        struct GatedClock(Arc<Mutex<Gate>>);

        impl SteadyClock for GatedClock {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                let gate = self.0.lock().unwrap().take();
                if let Some((reading, proceed)) = gate {
                    reading.send(()).unwrap();
                    let _ = proceed.recv_timeout(Duration::from_millis(200));
                }
                Nanos(0)
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let gate = Arc::new(Mutex::new(None));
        let server_offset = Arc::new(AtomicI32::new(1));
        let config = Config::default()
            .wall_clock(FixedWallClock(date))
            .steady_clock(GatedClock(gate.clone()));
        let clock = SntpClock::from(
            SntpClient::with_config(config).transport(MockTransport(server_offset.clone())),
        );
        let clock = &clock;
        let server = "192.0.2.1:123".parse::<SocketAddr>().unwrap();

        clock.synchronize(server).unwrap();
        server_offset.store(11, Ordering::SeqCst);

        let (reading_sender, reading_receiver) = mpsc::channel();
        let (proceed_sender, proceed_receiver) = mpsc::channel();
        *gate.lock().unwrap() = Some((reading_sender, proceed_receiver));

        std::thread::scope(|scope| {
            let reader = scope.spawn(|| clock.now_ntp());
            reading_receiver.recv().unwrap();

            // The reader has read the steady clock, synchronize to +11 s meanwhile. It cannot
            // apply the new offset while the reader holds the offset, so it does not finish
            // before the reader times out.
            let (done_sender, done_receiver) = mpsc::channel();
            scope.spawn(move || {
                clock.synchronize(server).unwrap();
                done_sender.send(()).unwrap();
            });
            let _ = done_receiver.recv_timeout(Duration::from_millis(200));
            let _ = proceed_sender.send(());

            // The reading is combined with the offset that was valid when it was made
            assert_eq!(reader.join().unwrap(), date + NtpDuration::from_secs(1));
        });

        assert_eq!(clock.now_ntp(), date + NtpDuration::from_secs(11));
    }

    #[test]
    fn asynchronous_synchronization_jumps_to_server_time() {
        // A server whose clock is 10 s behind, replying instantly
        struct MockTransport;
        struct MockSocket {
            reply: Option<[u8; 48]>,
        }

        impl AsyncTransport<SocketAddr> for MockTransport {
            type Socket = MockSocket;

            async fn open(
                &self,
                _server: SocketAddr,
                options: &TransportOptions,
            ) -> io::Result<MockSocket> {
                // The settings of the client are kept
                assert_eq!(options.timeout, Duration::from_secs(7));
                Ok(MockSocket { reply: None })
            }
        }

        impl AsyncTransportSocket for MockSocket {
            async fn send(&mut self, data: &[u8]) -> io::Result<()> {
                let transmit_time = u64::from_be_bytes(data[40..48].try_into().unwrap());
                let server_time = transmit_time.wrapping_sub(10 << 32).to_be_bytes();
                let mut reply = [0u8; 48];
                reply[0] = 0x24; // LI 0, version 4, mode 4 (server)
                reply[1] = 2; // stratum
                reply[24..32].copy_from_slice(&data[40..48]);
                reply[32..40].copy_from_slice(&server_time);
                reply[40..48].copy_from_slice(&server_time);
                self.reply = Some(reply);
                Ok(())
            }

            async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                let reply = self.reply.take().expect("recv before send");
                buffer[..reply.len()].copy_from_slice(&reply);
                Ok((reply.len(), "192.0.2.1:123".parse().unwrap()))
            }
        }

        // The steady clock stands still, so the round trip delay is zero
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        #[derive(Clone)]
        struct FixedSteadyClock;

        impl SteadyClock for FixedSteadyClock {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                Nanos(1_000_000_000)
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let config = Config::default()
            .timeout(Duration::from_secs(7))
            .wall_clock(FixedWallClock(date))
            .steady_clock(FixedSteadyClock);
        let clock = AsyncSntpClock::from(AsyncSntpClient::with_config_and_transport(
            config,
            MockTransport,
        ));

        let future =
            std::pin::pin!(clock.synchronize("192.0.2.1:123".parse::<SocketAddr>().unwrap()));
        // The mock never blocks, so a single poll completes the synchronization
        let result =
            match future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
                std::task::Poll::Ready(result) => result.unwrap(),
                std::task::Poll::Pending => panic!("mock transport future is pending"),
            };

        assert_eq!(result.clock_offset(), NtpDuration::from_secs(-10));
        assert_eq!(result.stratum(), 2);
        assert!(clock.is_synchronized());
        assert_eq!(clock.now_ntp(), date - NtpDuration::from_secs(10));
    }

    #[test]
    fn default_clock_follows_steady_clock() {
        let clock = SntpClock::new();

        let now_1 = clock.now_ntp();
        std::thread::sleep(Duration::from_millis(10));
        let now_2 = clock.now_ntp();

        assert!(
            now_2.checked_duration_since(now_1).unwrap() >= NtpDuration::from_raw((1 << 32) / 100)
        );
    }
}
