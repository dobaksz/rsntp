use crate::ntp_time::NtpDuration;
use crate::packet::{LeapIndicator, ReferenceIdentifier};

/// Results of a synchronization (low-level API)
///
/// It is the measurement of a single request-reply exchange with the server: the offset of the
/// local clock against the server, the round trip delay and the server's metadata. It does not keep
/// time itself. To get the current time, add [`clock_offset()`](Self::clock_offset) to a reading of
/// the wall clock the measurement was made against, or use [`SntpClock`](crate::SntpClock), which
/// does that for you.
#[derive(Clone, Debug)]
pub struct SynchronizationResult {
    clock_offset: NtpDuration,
    round_trip_delay: NtpDuration,
    reference_identifier: ReferenceIdentifier,
    leap_indicator: LeapIndicator,
    stratum: u8,
}

impl SynchronizationResult {
    pub(crate) fn new(
        clock_offset: NtpDuration,
        round_trip_delay: NtpDuration,
        reference_identifier: ReferenceIdentifier,
        leap_indicator: LeapIndicator,
        stratum: u8,
    ) -> SynchronizationResult {
        SynchronizationResult {
            clock_offset,
            round_trip_delay,
            reference_identifier,
            leap_indicator,
            stratum,
        }
    }

    /// Returns with the offset between server and local clock.
    ///
    /// It is the server time minus the local time, a signed duration: a negative value means the
    /// local clock is ahead. The local clock is the wall clock of the client's [`Config`] (by
    /// default the system clock), as read at the start of the synchronization, so the server time
    /// is that wall clock's reading plus the offset (as long as the wall clock is not adjusted).
    ///
    /// [`Config`]: crate::Config
    ///
    /// # Example
    ///
    /// Print the clock offset and the corrected system time:
    /// ```no_run
    /// use rsntp::{NtpDate, SntpClient};
    /// use std::time::SystemTime;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    ///
    /// let clock_offset = result.clock_offset();
    /// let sign = if clock_offset.signum() < 0 { "-" } else { "" };
    ///
    /// println!("Clock offset: {sign}{:?}", clock_offset.abs_as_std_duration());
    ///
    /// let now = NtpDate::from_system_time(SystemTime::now()) + clock_offset;
    /// println!("Current time: {:?}", now.into_system_time().unwrap());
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

    #[test]
    fn synchronization_result_returns_durations() {
        let result = SynchronizationResult::new(
            NtpDuration::from_raw(-5),
            NtpDuration::from_raw(7),
            ReferenceIdentifier::Empty,
            LeapIndicator::NoWarning,
            1,
        );

        assert_eq!(result.clock_offset(), NtpDuration::from_raw(-5));
        assert_eq!(result.round_trip_delay(), NtpDuration::from_raw(7));
    }
}
