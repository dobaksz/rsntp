use crate::clock::{Clock, StdSteadyClock, SteadyClock};
use crate::ntp_time::{NtpDate, NtpDuration};
use crate::packet::{LeapIndicator, ReferenceIdentifier};

/// Results of a synchronization.
///
/// If you just simply need a fairly accurate SNTP time then check the `datetime()` method. Other methods
/// provide more detailed information about the outcome of the synchronization and might need deeper
/// knwoledge about  SNTP protocol internals.
///
/// The type parameter is the [`SteadyClock`] of the client, which [`datetime()`](Self::datetime)
/// uses to measure the time elapsed since the synchronization.
#[derive(Clone)]
pub struct SynchronizationResult<S: SteadyClock = StdSteadyClock> {
    clock_offset: NtpDuration,
    round_trip_delay: NtpDuration,
    reference_identifier: ReferenceIdentifier,
    leap_indicator: LeapIndicator,
    stratum: u8,
    clock: Clock<S>,
}

// The clock is an internal detail, so it is left out of the debug output
impl<S: SteadyClock> std::fmt::Debug for SynchronizationResult<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SynchronizationResult")
            .field("clock_offset", &self.clock_offset)
            .field("round_trip_delay", &self.round_trip_delay)
            .field("reference_identifier", &self.reference_identifier)
            .field("leap_indicator", &self.leap_indicator)
            .field("stratum", &self.stratum)
            .finish()
    }
}

impl<S: SteadyClock> SynchronizationResult<S> {
    pub(crate) fn new(
        clock_offset: NtpDuration,
        round_trip_delay: NtpDuration,
        reference_identifier: ReferenceIdentifier,
        leap_indicator: LeapIndicator,
        stratum: u8,
        clock: Clock<S>,
    ) -> SynchronizationResult<S> {
        SynchronizationResult {
            clock_offset,
            round_trip_delay,
            reference_identifier,
            leap_indicator,
            stratum,
            clock,
        }
    }

    /// Returns with the offset between server and local clock.
    ///
    /// It is a signed duration, negative value means the local clock is ahead.
    ///
    /// # Example
    ///
    /// Print the synchronized local time using clock offset:
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// let clock_offset = result.clock_offset();
    /// let sign = if clock_offset.signum() < 0 { "-" } else { "" };
    ///
    /// println!("Clock offset: {sign}{:?}", clock_offset.abs_as_std_duration());
    /// ```
    pub fn clock_offset(&self) -> NtpDuration {
        self.clock_offset
    }

    /// Returns with the round trip delay
    ///
    /// The time is needed for SNTP packets to travel back and forth between the host and the server:
    /// the time elapsed locally between sending the request and receiving the reply, minus the
    /// processing time reported by the server.
    ///
    /// It is a signed value and it can be negative, when the server reports a processing time longer
    /// than the local round trip. That can happen with very short round trips, e.g. when the server
    /// adds noise below its precision to its timestamps or its clock is stepped while processing the
    /// request. Keep the sign when displaying or converting it.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    /// let round_trip_delay = result.round_trip_delay();
    /// let sign = if round_trip_delay.signum() < 0 { "-" } else { "" };
    ///
    /// println!("RTT: {sign}{:?}", round_trip_delay.abs_as_std_duration());
    /// ```
    pub fn round_trip_delay(&self) -> NtpDuration {
        self.round_trip_delay
    }

    /// Returns with the server reference identifier.
    ///
    /// This identifies the synchronizaion source of the server. For primary servers (startum = 1) this is a four
    /// byte ASCII string, for secondary IPv4 servers (startum >= 2) this is an IP address, for secondary IPv6
    /// servers this contains first 32 bits of an MD5 hash of an IPv6 address.
    ///   
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// println!("Server reference identifier: {}", result.reference_identifier());
    /// ```
    pub fn reference_identifier(&self) -> &ReferenceIdentifier {
        &self.reference_identifier
    }

    /// Returns with the current UTC date and time, based on the synchronized SNTP timestamp.
    ///
    /// This is the current UTC date and time, calculated by adding the clock offset to the local time.
    /// The local time is the time of the synchronization plus the time elapsed since then, measured
    /// with the steady clock, so changes to the wall clock after synchronization do not affect it.
    ///
    /// The time is calculated when this method is called, so calling it again later returns with
    /// a later time.
    ///
    /// # Example
    ///
    /// Calcuating synchronized local time:
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// let unix_timetamp_utc = result.datetime().unix_timestamp().unwrap();
    /// ```
    pub fn datetime(&self) -> NtpDate {
        self.clock.now() + self.clock_offset
    }

    /// Returns with the leap indicator
    ///
    /// This is the leap indicator returned by the server. It is a warning of an impending leap second to be
    /// inserted/deleted in the last minute of the current day.
    ///
    /// It is set before 23:59 on the day of insertion and reset after 00:00 on the following day. This causes
    /// the number of seconds (rollover interval) in the day of insertion to be increased or decreased by one.
    ///
    /// # Example
    ///
    /// Printing leap indicator:
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// println!("Leap indicator: {:?}", result.leap_indicator());
    /// ```
    pub fn leap_indicator(&self) -> LeapIndicator {
        self.leap_indicator
    }

    /// Returns with the server stratum
    ///
    /// NTP uses a hierarchical, semi-layered system of time sources. Each level of this hierarchy is
    /// termed a stratum and is assigned a number starting with zero for the reference clock at the top.
    /// A server synchronized to a stratum n server runs at stratum n + 1
    ///
    /// Values defined as:
    /// *  1 - Primary reference (e.g., calibrated atomic clock, radio clock, etc...)
    /// *  2..15 - Secondary reference (via NTP, calculated as the stratum of system peer plus one)
    /// *  16 - Unsynchronized
    /// *  16..255 - Reserved
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// assert!(result.stratum() >= 1);
    /// ```
    pub fn stratum(&self) -> u8 {
        self.stratum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Sub;
    use std::time::{Duration, Instant, SystemTime};

    #[test]
    fn synchronization_result_datetime_follows_steady_clock() {
        let system_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let steady_time = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
        let result = SynchronizationResult::new(
            NtpDuration::from_secs(5),
            NtpDuration::from_raw(1 << 28),
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(system_time),
                steady_time,
            ),
        );

        let timestamp = result.datetime().unix_timestamp().unwrap();
        let elapsed = steady_time.elapsed();

        assert!(timestamp >= Duration::from_secs(1_000_015));
        assert!(timestamp <= Duration::from_secs(1_000_005) + elapsed);
    }

    #[test]
    fn synchronization_result_datetime_applies_negative_offset() {
        let system_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let steady_time = Instant::now();
        let result = SynchronizationResult::new(
            -NtpDuration::from_secs(3600),
            NtpDuration::ZERO,
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(system_time),
                steady_time,
            ),
        );

        let converted = result.datetime().into_system_time().unwrap();
        let elapsed = steady_time.elapsed();

        let expected = system_time - Duration::from_secs(3600);
        assert!(converted >= expected);
        assert!(converted <= expected + elapsed);
    }

    #[test]
    fn synchronization_result_datetime_advances_between_calls() {
        let result = SynchronizationResult::new(
            NtpDuration::ZERO,
            NtpDuration::ZERO,
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
            Clock::new(StdSteadyClock, NtpDate::UNIX_EPOCH, Instant::now()),
        );

        let datetime_1 = result.datetime();
        std::thread::sleep(Duration::from_millis(10));
        let datetime_2 = result.datetime();

        assert!(
            datetime_2.checked_duration_since(datetime_1).unwrap()
                >= NtpDuration::from_raw((1 << 32) / 100)
        );
    }

    #[test]
    fn synchronization_result_datetime_uses_custom_steady_clock() {
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                Duration::from_nanos(self.0 - earlier.0)
            }
        }

        #[derive(Clone)]
        struct FixedSteadyClock(Nanos);

        impl SteadyClock for FixedSteadyClock {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let result = SynchronizationResult::new(
            NtpDuration::from_secs(5),
            NtpDuration::ZERO,
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
            Clock::new(
                FixedSteadyClock(Nanos(3_000_000_000)),
                date,
                Nanos(1_000_000_000),
            ),
        );

        assert_eq!(result.datetime(), date + NtpDuration::from_secs(7));
    }

    #[test]
    fn synchronization_result_returns_durations() {
        let result = SynchronizationResult::new(
            NtpDuration::from_raw(-5),
            NtpDuration::from_raw(7),
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
            Clock::new(StdSteadyClock, NtpDate::UNIX_EPOCH, Instant::now()),
        );

        assert_eq!(result.clock_offset(), NtpDuration::from_raw(-5));
        assert_eq!(result.round_trip_delay(), NtpDuration::from_raw(7));
    }
}
