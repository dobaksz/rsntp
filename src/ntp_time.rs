//! NTP time representations with exact integer arithmetic
//!
//! All types count in units of 2^-32 seconds (the resolution of the NTP wire format).

use crate::error::ConversionError;
use std::ops::{Add, Neg, Sub};
use std::time::{Duration, SystemTime};

const NANOS_PER_SEC: i128 = 1_000_000_000;

/// A timestamp in the NTP wire format
///
/// This is the 64-bit timestamp format used in NTP packets: 32 bits of seconds and 32 bits of
/// fraction since the beginning of an NTP era. The era itself is not part of the timestamp, it
/// wraps around every 2^32 seconds (about 136 years, the first rollover happens in 2036).
///
/// Subtracting two timestamps yields the signed difference between them, taken modulo the era
/// length as described in RFC 5905, so it is correct regardless of the era of the timestamps as
/// long as they are less than 2^31 seconds (about 68 years) apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct NtpTimestamp(u64);

impl NtpTimestamp {
    /// The zero timestamp, which has a special meaning in NTP packets (unknown or not set)
    pub const ZERO: NtpTimestamp = NtpTimestamp(0);

    /// Creates a timestamp from its raw 64-bit wire representation
    pub const fn from_raw(raw: u64) -> NtpTimestamp {
        NtpTimestamp(raw)
    }

    /// Returns with the raw 64-bit wire representation of the timestamp
    pub const fn to_raw(self) -> u64 {
        self.0
    }

    /// Checks if the timestamp is zero
    pub const fn is_zero(&self) -> bool {
        self.0 == 0
    }

    pub(crate) fn from_be_bytes(bytes: [u8; 8]) -> NtpTimestamp {
        NtpTimestamp(u64::from_be_bytes(bytes))
    }

    pub(crate) fn to_be_bytes(self) -> [u8; 8] {
        self.0.to_be_bytes()
    }

    /// Resolves the era of the timestamp by choosing the date closest to `pivot`
    ///
    /// The returned date has this timestamp as its wire representation and lies in the
    /// half-open interval `[pivot - 2^31 s, pivot + 2^31 s)`. This works on either side of an
    /// era boundary and for negative eras too.
    ///
    /// # Panics
    ///
    /// Panics if the result is not representable, which is only possible when `pivot` is within
    /// 2^31 seconds of the limits of [`NtpDate`].
    pub fn to_date_near(self, pivot: NtpDate) -> NtpDate {
        pivot + (self - pivot.timestamp())
    }
}

impl Sub for NtpTimestamp {
    type Output = NtpDuration;

    /// Returns with the signed difference of the timestamps, modulo the era length
    fn sub(self, rhs: NtpTimestamp) -> NtpDuration {
        NtpDuration(self.0.wrapping_sub(rhs.0) as i64)
    }
}

/// A full NTP date: an NTP timestamp with its era
///
/// Represents a point in time as a signed number of 2^-32 seconds since the NTP prime epoch
/// (1900-01-01 00:00 UTC). Dates before the prime epoch belong to negative eras.
///
/// It can be converted to [`SystemTime`], to a Unix timestamp, and if the `time` feature is
/// enabled, to [`time::OffsetDateTime`](https://docs.rs/time/0.3/time/struct.OffsetDateTime.html).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct NtpDate(i128);

impl NtpDate {
    /// The Unix epoch, 1970-01-01 00:00 UTC
    pub const UNIX_EPOCH: NtpDate = NtpDate(2_208_988_800 << 32);

    /// Creates a date from an era number and a timestamp within that era
    pub const fn from_era_and_timestamp(era: i64, timestamp: NtpTimestamp) -> NtpDate {
        NtpDate(((era as i128) << 64) + timestamp.0 as i128)
    }

    /// Returns with the NTP era of the date
    ///
    /// Era 0 starts at 1900-01-01 00:00 UTC, era 1 starts in 2036.
    pub const fn era(&self) -> i64 {
        (self.0 >> 64) as i64
    }

    /// Returns with the wire format timestamp of the date, i.e. the date without its era
    pub const fn timestamp(&self) -> NtpTimestamp {
        NtpTimestamp(self.0 as u64)
    }

    /// Converts a [`SystemTime`] to an NTP date
    ///
    /// Sub-nanosecond precision is not available, the result is rounded down to the closest
    /// representable date.
    pub fn from_system_time(system_time: SystemTime) -> NtpDate {
        let unix_nanos = match system_time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(duration) => duration.as_nanos() as i128,
            Err(err) => -(err.duration().as_nanos() as i128),
        };

        // Nanoseconds to NTP time units, rounding towards negative infinity
        NtpDate(NtpDate::UNIX_EPOCH.0 + (unix_nanos << 32).div_euclid(NANOS_PER_SEC))
    }

    /// Returns with the signed number of nanoseconds since the Unix epoch, rounded to the nearest
    fn unix_nanos(&self) -> Result<i128, ConversionError> {
        self.0
            .checked_sub(NtpDate::UNIX_EPOCH.0)
            // NTP time units to nanoseconds, rounding to the nearest nanosecond
            .and_then(|units| units.checked_mul(NANOS_PER_SEC))
            .and_then(|value| value.checked_add(1 << 31))
            .map(|value| value >> 32)
            .ok_or(ConversionError::Overflow)
    }

    /// Converts the date to [`SystemTime`]
    ///
    /// The date is rounded to the nearest nanosecond. Fails if the date is out of the range
    /// of [`SystemTime`].
    pub fn into_system_time(self) -> Result<SystemTime, ConversionError> {
        let unix_nanos = self.unix_nanos()?;
        let abs_duration = nanos_to_std_duration(unix_nanos.unsigned_abs())?;

        if unix_nanos >= 0 {
            SystemTime::UNIX_EPOCH.checked_add(abs_duration)
        } else {
            SystemTime::UNIX_EPOCH.checked_sub(abs_duration)
        }
        .ok_or(ConversionError::Overflow)
    }

    /// Returns with the duration since the Unix epoch, i.e. the Unix timestamp
    ///
    /// The date is rounded to the nearest nanosecond. Fails if the date is before the Unix epoch
    /// or the duration is not representable.
    pub fn unix_timestamp(&self) -> Result<Duration, ConversionError> {
        // Checked before rounding: a date less than half a nanosecond before the epoch would
        // round to zero
        if *self < NtpDate::UNIX_EPOCH {
            return Err(ConversionError::Overflow);
        }

        // Not negative, as rounding a non-negative value to the nearest nanosecond keeps it so
        nanos_to_std_duration(self.unix_nanos()? as u128)
    }

    /// Converts the date to [`time::OffsetDateTime`] (in UTC)
    ///
    /// Convenience wrapper for [`TryFrom<NtpDate>`] to avoid type annotations.
    #[cfg(feature = "time")]
    pub fn into_offset_date_time(self) -> Result<time::OffsetDateTime, ConversionError> {
        self.try_into()
    }

    /// Adds a duration, returns with `None` on overflow
    pub fn checked_add(self, duration: NtpDuration) -> Option<NtpDate> {
        self.0.checked_add(duration.0 as i128).map(NtpDate)
    }

    /// Subtracts a duration, returns with `None` on overflow
    pub fn checked_sub(self, duration: NtpDuration) -> Option<NtpDate> {
        self.0.checked_sub(duration.0 as i128).map(NtpDate)
    }

    /// Returns with the signed duration from `earlier` to `self`
    ///
    /// Returns with `None` if the difference is not representable by [`NtpDuration`], i.e. it is
    /// outside of `[-2^31 s, 2^31 s)` (about ±68 years).
    pub fn checked_duration_since(self, earlier: NtpDate) -> Option<NtpDuration> {
        let difference = self.0.checked_sub(earlier.0)?;

        i64::try_from(difference).ok().map(NtpDuration)
    }
}

fn nanos_to_std_duration(nanos: u128) -> Result<Duration, ConversionError> {
    let secs =
        u64::try_from(nanos / NANOS_PER_SEC as u128).map_err(|_| ConversionError::Overflow)?;

    Ok(Duration::new(secs, (nanos % NANOS_PER_SEC as u128) as u32))
}

impl Add<NtpDuration> for NtpDate {
    type Output = NtpDate;

    /// # Panics
    ///
    /// Panics on overflow, use [`NtpDate::checked_add`] to handle it.
    fn add(self, rhs: NtpDuration) -> NtpDate {
        self.checked_add(rhs)
            .expect("overflow when adding a duration to an NTP date")
    }
}

impl Sub<NtpDuration> for NtpDate {
    type Output = NtpDate;

    /// # Panics
    ///
    /// Panics on overflow, use [`NtpDate::checked_sub`] to handle it.
    fn sub(self, rhs: NtpDuration) -> NtpDate {
        self.checked_sub(rhs)
            .expect("overflow when subtracting a duration from an NTP date")
    }
}

impl TryFrom<NtpDate> for SystemTime {
    type Error = ConversionError;

    fn try_from(date: NtpDate) -> Result<SystemTime, ConversionError> {
        date.into_system_time()
    }
}

#[cfg(feature = "time")]
impl TryFrom<NtpDate> for time::OffsetDateTime {
    type Error = ConversionError;

    fn try_from(date: NtpDate) -> Result<time::OffsetDateTime, ConversionError> {
        time::OffsetDateTime::from_unix_timestamp_nanos(date.unix_nanos()?)
            .map_err(|_| ConversionError::Overflow)
    }
}

/// A signed duration in NTP resolution
///
/// Stored as a signed 64-bit fixed-point number with 32 bits of fraction, so it can represent
/// durations in the range of `[-2^31 s, 2^31 s)` (about ±68 years) with a resolution of 2^-32
/// seconds. This is the range in which NTP timestamp differences are unambiguous.
///
/// Arithmetic operators panic on overflow, use the `checked_*` methods to handle it.
///
/// If the `time` feature is enabled then it can be converted to
/// [`time::Duration`](https://docs.rs/time/0.3/time/struct.Duration.html).
#[derive(Clone, Copy, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct NtpDuration(i64);

// Shows the signed duration (rounded to nanoseconds) instead of the raw fixed-point value
impl std::fmt::Debug for NtpDuration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };

        write!(f, "NtpDuration({sign}{:?})", self.abs_as_std_duration())
    }
}

impl NtpDuration {
    /// The zero duration
    pub const ZERO: NtpDuration = NtpDuration(0);

    /// The smallest (most negative) representable duration, -2^31 seconds
    pub const MIN: NtpDuration = NtpDuration(i64::MIN);

    /// The largest representable duration, 2^31 seconds minus 2^-32 seconds
    pub const MAX: NtpDuration = NtpDuration(i64::MAX);

    /// Creates a duration from its raw fixed-point representation (in units of 2^-32 seconds)
    pub const fn from_raw(raw: i64) -> NtpDuration {
        NtpDuration(raw)
    }

    /// Returns with the raw fixed-point representation (in units of 2^-32 seconds)
    pub const fn to_raw(self) -> i64 {
        self.0
    }

    /// Creates a duration from whole seconds
    pub const fn from_secs(secs: i32) -> NtpDuration {
        NtpDuration((secs as i64) << 32)
    }

    /// Returns with the sign of the duration
    ///
    /// Returns with `-1` if the duration is negative, `1` otherwise (including zero).
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    /// let clock_offset_abs = result.clock_offset().abs_as_std_duration().as_secs_f64();
    /// let clock_offset = clock_offset_abs * result.clock_offset().signum() as f64;
    ///
    /// println!("Clock offset: {} seconds", clock_offset);
    /// ```
    pub fn signum(&self) -> i32 {
        if self.0 < 0 {
            -1
        } else {
            1
        }
    }

    /// Returns with the absolute value of the duration
    ///
    /// As [`std::time::Duration`] cannot store signed values, the returned duration is the
    /// absolute value, rounded to the nearest nanosecond.
    ///
    /// ```no_run
    /// use rsntp::SntpClient;
    ///
    /// let client = SntpClient::new();
    /// let result = client.synchronize("pool.ntp.org").unwrap();
    /// let clock_offset_abs = result.clock_offset().abs_as_std_duration().as_secs_f64();
    /// let clock_offset = clock_offset_abs * result.clock_offset().signum() as f64;
    ///
    /// println!("Clock offset: {} seconds", clock_offset);
    /// ```
    pub fn abs_as_std_duration(&self) -> Duration {
        let abs = self.0.unsigned_abs();
        let fraction = abs & 0xffff_ffff;
        let nanos = (fraction * NANOS_PER_SEC as u64 + (1 << 31)) >> 32;

        // nanos can be 1_000_000_000 after rounding, Duration::new carries it into the seconds
        Duration::new(abs >> 32, nanos as u32)
    }

    /// Converts the duration to [`time::Duration`]
    ///
    /// The duration is rounded to the nearest nanosecond.
    #[cfg(feature = "time")]
    pub fn into_time_duration(self) -> time::Duration {
        self.into()
    }

    /// Adds two durations, returns with `None` on overflow
    pub fn checked_add(self, rhs: NtpDuration) -> Option<NtpDuration> {
        self.0.checked_add(rhs.0).map(NtpDuration)
    }

    /// Subtracts two durations, returns with `None` on overflow
    pub fn checked_sub(self, rhs: NtpDuration) -> Option<NtpDuration> {
        self.0.checked_sub(rhs.0).map(NtpDuration)
    }

    /// Negates the duration, returns with `None` on overflow (for [`NtpDuration::MIN`])
    pub fn checked_neg(self) -> Option<NtpDuration> {
        self.0.checked_neg().map(NtpDuration)
    }

    /// Returns with the clock offset `((t2 + t3) - (t1 + t4)) / 2` of an NTP exchange
    ///
    /// `t1` is the client transmit, `t2` the server receive, `t3` the server transmit and `t4` the
    /// client receive timestamp. The offset is the difference between the server and client
    /// midpoints of the exchange. Averaging the two wrapped differences `t2 - t1` and `t3 - t4`
    /// would be wrong near the half-era boundary, where they can wrap in opposite directions.
    ///
    /// Each midpoint is doubled and resolved against its own pair: `2 * t1 + (t4 - t1)` and
    /// `2 * t2 + (t3 - t2)`, using the wrapping differences, which are short (the round trip and
    /// the server processing time). These are exact modulo 2^65 in half units, so the difference
    /// of the midpoints is read as a signed 65-bit value, which resolves the era to the offset in
    /// `[-2^31 s, 2^31 s)`. The extra fractional bit is kept until the final halving, which
    /// rounds ties towards zero, so the result always fits.
    pub(crate) fn clock_offset(
        t1: NtpTimestamp,
        t2: NtpTimestamp,
        t3: NtpTimestamp,
        t4: NtpTimestamp,
    ) -> NtpDuration {
        let client_midpoint = 2 * t1.0 as i128 + (t4 - t1).0 as i128;
        let server_midpoint = 2 * t2.0 as i128 + (t3 - t2).0 as i128;
        let difference = (server_midpoint - client_midpoint) as u128 & ((1 << 65) - 1);
        // Sign extend from 65 bits
        let difference = ((difference << 63) as i128) >> 63;

        NtpDuration((difference / 2) as i64)
    }
}

impl Add for NtpDuration {
    type Output = NtpDuration;

    /// # Panics
    ///
    /// Panics on overflow, use [`NtpDuration::checked_add`] to handle it.
    fn add(self, rhs: NtpDuration) -> NtpDuration {
        self.checked_add(rhs)
            .expect("overflow when adding NTP durations")
    }
}

impl Sub for NtpDuration {
    type Output = NtpDuration;

    /// # Panics
    ///
    /// Panics on overflow, use [`NtpDuration::checked_sub`] to handle it.
    fn sub(self, rhs: NtpDuration) -> NtpDuration {
        self.checked_sub(rhs)
            .expect("overflow when subtracting NTP durations")
    }
}

impl Neg for NtpDuration {
    type Output = NtpDuration;

    /// # Panics
    ///
    /// Panics on overflow, use [`NtpDuration::checked_neg`] to handle it.
    fn neg(self) -> NtpDuration {
        self.checked_neg()
            .expect("overflow when negating an NTP duration")
    }
}

#[cfg(feature = "time")]
impl From<NtpDuration> for time::Duration {
    fn from(duration: NtpDuration) -> time::Duration {
        let abs = duration.abs_as_std_duration();
        // The absolute value is at most 2^31 seconds, so these conversions are lossless
        let abs = time::Duration::new(abs.as_secs() as i64, abs.subsec_nanos() as i32);

        if duration.0 < 0 {
            -abs
        } else {
            abs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_timestamp_converts_to_zero_raw() {
        assert_eq!(NtpTimestamp::ZERO.to_be_bytes(), [0; 8]);
        assert!(NtpTimestamp::ZERO.is_zero());
        assert!(!NtpTimestamp::from_raw(1).is_zero());
    }

    #[test]
    fn timestamp_created_from_be_bytes_converts_to_the_same_be_bytes() {
        let msb_set = [0xc5, 0x02, 0x03, 0x4c, 0x36, 0xbb, 0xa9, 0x8e];
        let msb_clear = [0x08, 0x1D, 0xD1, 0x80, 0x80, 0x00, 0x00, 0x00];

        assert_eq!(NtpTimestamp::from_be_bytes(msb_set).to_be_bytes(), msb_set);
        assert_eq!(
            NtpTimestamp::from_be_bytes(msb_clear).to_be_bytes(),
            msb_clear
        );
        assert_eq!(
            NtpTimestamp::from_be_bytes(msb_set).to_raw(),
            0xc502_034c_36bb_a98e
        );
    }

    #[test]
    fn date_from_system_time_works() {
        // 2004-09-27, 03:11:08.2138009
        let before_2036 = NtpDate::from_system_time(
            SystemTime::UNIX_EPOCH + Duration::new(1_096_254_668, 213_800_900),
        );
        // 2040-06-01 08:00:00
        let after_2036 = NtpDate::from_system_time(
            SystemTime::UNIX_EPOCH + Duration::new(2_222_150_400, 500_000_000),
        );

        assert_eq!(before_2036.era(), 0);
        assert_eq!(
            before_2036.timestamp().to_be_bytes(),
            [0xc5, 0x02, 0x03, 0x4c, 0x36, 0xbb, 0xa7, 0xe1]
        );
        assert_eq!(after_2036.era(), 1);
        assert_eq!(
            after_2036.timestamp().to_be_bytes(),
            [0x08, 0x1D, 0xD1, 0x80, 0x80, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn date_from_system_time_before_ntp_epoch_has_negative_era() {
        // 1899-12-31 23:59:59.5
        let date = NtpDate::from_system_time(
            SystemTime::UNIX_EPOCH - Duration::new(2_208_988_800, 500_000_000),
        );

        assert_eq!(date.era(), -1);
        assert_eq!(date.timestamp().to_raw(), u64::MAX - (1 << 31) + 1);
    }

    #[test]
    fn date_from_system_time_rounds_down_before_unix_epoch() {
        // 100 ns is about 429.5 units, rounding down gives -430 units, not -429
        let date = NtpDate::from_system_time(SystemTime::UNIX_EPOCH - Duration::from_nanos(100));

        assert_eq!(date, NtpDate(NtpDate::UNIX_EPOCH.0 - 430));
    }

    #[test]
    fn date_converts_to_and_from_system_time_without_loss() {
        let times = [
            SystemTime::UNIX_EPOCH,
            SystemTime::UNIX_EPOCH + Duration::new(1_096_254_668, 213_800_900),
            SystemTime::UNIX_EPOCH + Duration::new(2_222_150_400, 999_999_900),
            SystemTime::UNIX_EPOCH - Duration::new(1, 100),
            SystemTime::UNIX_EPOCH - Duration::new(3_000_000_000, 123_456_700),
        ];

        for time in times {
            let date = NtpDate::from_system_time(time);

            assert_eq!(date.into_system_time().unwrap(), time);
            assert_eq!(SystemTime::try_from(date).unwrap(), time);
        }
    }

    #[test]
    fn date_era_and_timestamp_split_works() {
        let timestamp = NtpTimestamp::from_raw(0x1234_5678_9abc_def0);

        for era in [-2, -1, 0, 1, 2, i64::MIN, i64::MAX] {
            let date = NtpDate::from_era_and_timestamp(era, timestamp);

            assert_eq!(date.era(), era);
            assert_eq!(date.timestamp(), timestamp);
        }
    }

    #[test]
    fn date_unix_epoch_matches_system_time_unix_epoch() {
        assert_eq!(
            NtpDate::from_system_time(SystemTime::UNIX_EPOCH),
            NtpDate::UNIX_EPOCH
        );
        assert_eq!(
            NtpDate::UNIX_EPOCH.into_system_time().unwrap(),
            SystemTime::UNIX_EPOCH
        );
        assert_eq!(
            NtpDate::UNIX_EPOCH.unix_timestamp().unwrap(),
            Duration::ZERO
        );
    }

    #[test]
    fn date_unix_timestamp_works() {
        let date =
            NtpDate::from_system_time(SystemTime::UNIX_EPOCH + Duration::new(1_000_000, 500));

        assert_eq!(
            date.unix_timestamp().unwrap(),
            Duration::new(1_000_000, 500)
        );
    }

    #[test]
    fn date_unix_timestamp_fails_before_unix_epoch() {
        let date = NtpDate::from_system_time(SystemTime::UNIX_EPOCH - Duration::from_nanos(100));

        assert_eq!(date.unix_timestamp(), Err(ConversionError::Overflow));
    }

    #[test]
    fn date_unix_timestamp_fails_one_tick_before_unix_epoch() {
        // One tick (about 0.233 ns) before the epoch, which rounds to zero nanoseconds
        let date = NtpDate::UNIX_EPOCH - NtpDuration::from_raw(1);

        assert_eq!(date.unix_timestamp(), Err(ConversionError::Overflow));
    }

    #[test]
    fn date_unix_timestamp_works_at_and_one_tick_after_unix_epoch() {
        assert_eq!(NtpDate::UNIX_EPOCH.unix_timestamp(), Ok(Duration::ZERO));
        assert_eq!(
            (NtpDate::UNIX_EPOCH + NtpDuration::from_raw(1)).unix_timestamp(),
            Ok(Duration::ZERO)
        );
        // Three ticks (about 0.698 ns) round up to 1 ns
        assert_eq!(
            (NtpDate::UNIX_EPOCH + NtpDuration::from_raw(3)).unix_timestamp(),
            Ok(Duration::from_nanos(1))
        );
    }

    #[test]
    fn date_conversions_fail_for_extreme_eras() {
        for era in [i64::MIN, -(1 << 40), 1 << 40, i64::MAX] {
            let date = NtpDate::from_era_and_timestamp(era, NtpTimestamp::from_raw(u64::MAX));

            assert_eq!(date.into_system_time(), Err(ConversionError::Overflow));
            assert!(date.unix_timestamp().is_err());
        }
    }

    #[test]
    fn date_and_duration_arithmetic_works() {
        let date = NtpDate::from_era_and_timestamp(0, NtpTimestamp::from_raw(u64::MAX));

        let later = date + NtpDuration::from_raw(1);
        assert_eq!(later.era(), 1);
        assert_eq!(later.timestamp(), NtpTimestamp::ZERO);
        assert_eq!(later - NtpDuration::from_raw(1), date);
        assert_eq!(
            later.checked_duration_since(date),
            Some(NtpDuration::from_raw(1))
        );
        assert_eq!(
            date.checked_duration_since(later),
            Some(NtpDuration::from_raw(-1))
        );
    }

    #[test]
    fn date_checked_duration_since_fails_for_dates_too_far_apart() {
        let date = NtpDate::from_era_and_timestamp(0, NtpTimestamp::ZERO);

        assert_eq!(
            (date + NtpDuration::MAX).checked_duration_since(date),
            Some(NtpDuration::MAX)
        );
        assert_eq!(
            (date + NtpDuration::MAX + NtpDuration::from_raw(1)).checked_duration_since(date),
            None
        );
        assert_eq!((date - NtpDuration::MIN).checked_duration_since(date), None);
        assert_eq!(
            (date + NtpDuration::MIN).checked_duration_since(date),
            Some(NtpDuration::MIN)
        );

        let min = NtpDate::from_era_and_timestamp(i64::MIN, NtpTimestamp::ZERO);
        let max = NtpDate::from_era_and_timestamp(i64::MAX, NtpTimestamp::from_raw(u64::MAX));
        assert_eq!(max.checked_duration_since(min), None);
        assert_eq!(min.checked_duration_since(max), None);
    }

    #[test]
    fn date_checked_arithmetic_fails_at_limits() {
        let max = NtpDate::from_era_and_timestamp(i64::MAX, NtpTimestamp::from_raw(u64::MAX));
        let min = NtpDate::from_era_and_timestamp(i64::MIN, NtpTimestamp::ZERO);

        assert_eq!(max.checked_add(NtpDuration::from_raw(1)), None);
        assert_eq!(max.checked_sub(NtpDuration::from_raw(-1)), None);
        assert_eq!(min.checked_sub(NtpDuration::from_raw(1)), None);
        assert_eq!(min.checked_add(NtpDuration::from_raw(-1)), None);
        assert_eq!(
            max.checked_add(NtpDuration::from_raw(-1)),
            Some(NtpDate(i128::MAX - 1))
        );
    }

    #[test]
    #[should_panic]
    fn date_add_panics_on_overflow() {
        let _ = NtpDate::from_era_and_timestamp(i64::MAX, NtpTimestamp::from_raw(u64::MAX))
            + NtpDuration::from_raw(1);
    }

    #[test]
    #[should_panic]
    fn date_sub_panics_on_overflow() {
        let _ = NtpDate::from_era_and_timestamp(i64::MIN, NtpTimestamp::ZERO)
            - NtpDuration::from_raw(1);
    }

    #[test]
    fn subtracting_timestamps_works() {
        let now =
            NtpDate::from_system_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let past = now - NtpDuration::from_secs(3600);
        let future = now + NtpDuration::from_secs(3600);

        assert_eq!(
            future.timestamp() - now.timestamp(),
            NtpDuration::from_secs(3600)
        );
        assert_eq!(
            future.timestamp() - past.timestamp(),
            NtpDuration::from_secs(7200)
        );
        assert_eq!(
            now.timestamp() - future.timestamp(),
            NtpDuration::from_secs(-3600)
        );
        assert_eq!(
            past.timestamp() - future.timestamp(),
            NtpDuration::from_secs(-7200)
        );
    }

    #[test]
    fn subtracting_timestamps_across_era_rollover_works() {
        let before = NtpTimestamp::from_raw(u64::MAX - (10 << 32) + 1);
        let after = NtpTimestamp::from_raw(5 << 32);

        assert_eq!(after - before, NtpDuration::from_secs(15));
        assert_eq!(before - after, NtpDuration::from_secs(-15));
    }

    #[test]
    fn subtracting_timestamps_wraps() {
        assert_eq!(
            NtpTimestamp::ZERO - NtpTimestamp::from_raw(u64::MAX),
            NtpDuration::from_raw(1)
        );
        assert_eq!(
            NtpTimestamp::from_raw(u64::MAX) - NtpTimestamp::ZERO,
            NtpDuration::from_raw(-1)
        );
        // Exactly half an era apart, which is ambiguous; it resolves to the negative side
        assert_eq!(
            NtpTimestamp::from_raw(1 << 63) - NtpTimestamp::ZERO,
            NtpDuration::MIN
        );
        assert_eq!(
            NtpTimestamp::ZERO - NtpTimestamp::from_raw(1 << 63),
            NtpDuration::MIN
        );
        assert_eq!(
            NtpTimestamp::from_raw((1 << 63) - 1) - NtpTimestamp::ZERO,
            NtpDuration::MAX
        );
    }

    #[test]
    fn era_is_guessed_in_the_same_era() {
        let pivot =
            NtpDate::from_era_and_timestamp(0, NtpTimestamp::from_raw(0xc500_0000_0000_0000));
        let timestamp = NtpTimestamp::from_raw(0xc400_0000_0000_0000);

        assert_eq!(
            timestamp.to_date_near(pivot),
            NtpDate::from_era_and_timestamp(0, timestamp)
        );
    }

    #[test]
    fn era_is_guessed_forward_across_rollover() {
        let pivot =
            NtpDate::from_era_and_timestamp(0, NtpTimestamp::from_raw(u64::MAX - (10 << 32)));
        let timestamp = NtpTimestamp::from_raw(5 << 32);

        assert_eq!(
            timestamp.to_date_near(pivot),
            NtpDate::from_era_and_timestamp(1, timestamp)
        );
    }

    #[test]
    fn era_is_guessed_backward_across_rollover() {
        let pivot = NtpDate::from_era_and_timestamp(1, NtpTimestamp::from_raw(5 << 32));
        let timestamp = NtpTimestamp::from_raw(u64::MAX - (10 << 32));

        assert_eq!(
            timestamp.to_date_near(pivot),
            NtpDate::from_era_and_timestamp(0, timestamp)
        );
    }

    #[test]
    fn era_is_guessed_for_old_timestamp_with_pivot_in_later_era() {
        // 2040 pivot, timestamp from 2004: still within 68 years, so era 0
        let pivot =
            NtpDate::from_system_time(SystemTime::UNIX_EPOCH + Duration::from_secs(2_222_150_400));
        let date =
            NtpDate::from_system_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1_096_254_668));

        assert_eq!(pivot.era(), 1);
        assert_eq!(date.timestamp().to_date_near(pivot), date);
    }

    #[test]
    fn era_is_guessed_before_ntp_epoch() {
        let pivot = NtpDate::from_era_and_timestamp(0, NtpTimestamp::from_raw(3600 << 32));
        let timestamp = NtpTimestamp::from_raw(u64::MAX - (3600 << 32));

        let date = timestamp.to_date_near(pivot);

        assert_eq!(date.era(), -1);
        assert_eq!(date.timestamp(), timestamp);
        assert!(date < NtpDate::from_era_and_timestamp(0, NtpTimestamp::ZERO));
    }

    #[test]
    fn era_guess_window_is_half_open() {
        let pivot =
            NtpDate::from_era_and_timestamp(0, NtpTimestamp::from_raw(0xc500_0000_0000_0000));

        // pivot + 2^31 s is out of the window, it resolves to pivot - 2^31 s
        let half_era_later =
            NtpTimestamp::from_raw(pivot.timestamp().to_raw().wrapping_add(1 << 63));
        assert_eq!(half_era_later.to_date_near(pivot), pivot + NtpDuration::MIN);

        // just below pivot + 2^31 s is in the window
        let almost_half_era_later =
            NtpTimestamp::from_raw(pivot.timestamp().to_raw().wrapping_add((1 << 63) - 1));
        assert_eq!(
            almost_half_era_later.to_date_near(pivot),
            pivot + NtpDuration::MAX
        );
    }

    #[test]
    fn era_is_guessed_correctly_for_any_pivot_within_the_window() {
        let offsets = [
            NtpDuration::from_raw(i64::MIN + 1),
            NtpDuration::from_secs(-3600),
            NtpDuration::from_raw(-1),
            NtpDuration::ZERO,
            NtpDuration::from_raw(1),
            NtpDuration::from_secs(3600),
            NtpDuration::MAX,
        ];
        let timestamps = [0, 1, 1 << 63, u64::MAX];

        for era in [-3, -1, 0, 1, 2, 100] {
            for timestamp in timestamps {
                let date = NtpDate::from_era_and_timestamp(era, NtpTimestamp::from_raw(timestamp));

                for offset in offsets {
                    assert_eq!(date.timestamp().to_date_near(date + offset), date);
                }
            }
        }
    }

    #[test]
    #[should_panic]
    fn era_guess_panics_on_overflow() {
        let pivot = NtpDate::from_era_and_timestamp(i64::MAX, NtpTimestamp::from_raw(u64::MAX));

        let _ = NtpTimestamp::ZERO.to_date_near(pivot);
    }

    #[test]
    fn duration_abs_and_signum_works() {
        assert_eq!(
            NtpDuration::from_secs(3600).abs_as_std_duration(),
            Duration::from_secs(3600)
        );
        assert_eq!(
            NtpDuration::from_secs(-3600).abs_as_std_duration(),
            Duration::from_secs(3600)
        );
        assert_eq!(
            NtpDuration::from_raw(-(1 << 31)).abs_as_std_duration(),
            Duration::from_millis(500)
        );

        assert_eq!(NtpDuration::from_secs(3600).signum(), 1);
        assert_eq!(NtpDuration::ZERO.signum(), 1);
        assert_eq!(NtpDuration::from_raw(-1).signum(), -1);
    }

    #[test]
    fn duration_abs_works_at_limits() {
        assert_eq!(
            NtpDuration::MIN.abs_as_std_duration(),
            Duration::from_secs(1 << 31)
        );
        // 2^31 s - 2^-32 s rounds up to 2^31 s
        assert_eq!(
            NtpDuration::MAX.abs_as_std_duration(),
            Duration::from_secs(1 << 31)
        );
        assert_eq!(
            NtpDuration::from_raw(1).abs_as_std_duration(),
            Duration::ZERO
        );
        assert_eq!(
            NtpDuration::from_raw(3).abs_as_std_duration(),
            Duration::from_nanos(1)
        );
    }

    #[test]
    fn duration_debug_shows_signed_duration() {
        assert_eq!(
            format!("{:?}", NtpDuration::from_raw(-(3 << 31))),
            "NtpDuration(-1.5s)"
        );
        assert_eq!(
            format!("{:?}", NtpDuration::from_raw(1 << 31)),
            "NtpDuration(500ms)"
        );
        assert_eq!(format!("{:?}", NtpDuration::ZERO), "NtpDuration(0ns)");
    }

    #[test]
    fn duration_checked_arithmetic_fails_at_limits() {
        let one = NtpDuration::from_raw(1);

        assert_eq!(NtpDuration::MAX.checked_add(one), None);
        assert_eq!(NtpDuration::MIN.checked_sub(one), None);
        assert_eq!(NtpDuration::MIN.checked_add(-one), None);
        assert_eq!(NtpDuration::MAX.checked_sub(-one), None);
        assert_eq!(NtpDuration::MIN.checked_neg(), None);
        assert_eq!(
            NtpDuration::MAX.checked_neg(),
            Some(NtpDuration::from_raw(-i64::MAX))
        );
        assert_eq!(
            NtpDuration::MAX.checked_sub(one),
            Some(NtpDuration::from_raw(i64::MAX - 1))
        );
    }

    #[test]
    #[should_panic]
    fn duration_add_panics_on_overflow() {
        let _ = NtpDuration::MAX + NtpDuration::from_raw(1);
    }

    #[test]
    #[should_panic]
    fn duration_sub_panics_on_overflow() {
        let _ = NtpDuration::MIN - NtpDuration::from_raw(1);
    }

    #[test]
    #[should_panic]
    fn duration_neg_panics_on_overflow() {
        let _ = -NtpDuration::MIN;
    }

    #[test]
    fn clock_offset_works() {
        // ((15 + 16) - (10 + 13)) / 2 = 4 s
        assert_eq!(
            NtpDuration::clock_offset(
                NtpTimestamp::from_raw(10 << 32),
                NtpTimestamp::from_raw(15 << 32),
                NtpTimestamp::from_raw(16 << 32),
                NtpTimestamp::from_raw(13 << 32),
            ),
            NtpDuration::from_secs(4)
        );
    }

    #[test]
    fn clock_offset_works_across_era_rollover() {
        // Client sends 1 s before the rollover and receives 1 s after it, server is at +1 s
        assert_eq!(
            NtpDuration::clock_offset(
                NtpTimestamp::from_raw(0u64.wrapping_sub(1 << 32)),
                NtpTimestamp::from_raw(1 << 32),
                NtpTimestamp::from_raw(1 << 32),
                NtpTimestamp::from_raw(1 << 32),
            ),
            NtpDuration::from_secs(1)
        );
    }

    #[test]
    fn clock_offset_does_not_cancel_differences_wrapping_in_opposite_directions() {
        // T2 - T1 = 2^31 + 1 s wraps to -(2^31 - 1) s while T3 - T4 = 2^31 - 3 s does not, averaging
        // them would give -1 s
        let server = NtpTimestamp::from_raw(((1 << 31) + 1) << 32);

        assert_eq!(
            NtpDuration::clock_offset(
                NtpTimestamp::ZERO,
                server,
                server,
                NtpTimestamp::from_raw(4 << 32),
            ),
            NtpDuration::from_secs(i32::MAX)
        );
    }

    #[test]
    fn clock_offset_reaches_the_most_negative_offset() {
        // ((2 * -(2^31 - 2)) - 4) / 2 = -2^31 s
        let server = NtpTimestamp::from_raw(0u64.wrapping_sub(((1 << 31) - 2) << 32));

        assert_eq!(
            NtpDuration::clock_offset(
                NtpTimestamp::ZERO,
                server,
                server,
                NtpTimestamp::from_raw(4 << 32),
            ),
            NtpDuration::MIN
        );
    }

    #[test]
    fn clock_offset_rounds_ties_towards_zero() {
        let zero = NtpTimestamp::ZERO;
        let one = NtpTimestamp::from_raw(1);
        let three = NtpTimestamp::from_raw(3);

        // 0.5 units
        assert_eq!(
            NtpDuration::clock_offset(zero, one, zero, zero),
            NtpDuration::ZERO
        );
        // -0.5 units
        assert_eq!(
            NtpDuration::clock_offset(one, zero, zero, zero),
            NtpDuration::ZERO
        );
        // 1.5 units
        assert_eq!(
            NtpDuration::clock_offset(zero, three, zero, zero),
            NtpDuration::from_raw(1)
        );
        // -1.5 units
        assert_eq!(
            NtpDuration::clock_offset(three, zero, zero, zero),
            NtpDuration::from_raw(-1)
        );
    }

    #[test]
    fn clock_offset_fits_at_limits() {
        let zero = NtpTimestamp::ZERO;

        // (2^64 - 1) / 2 units, the largest midpoint difference
        assert_eq!(
            NtpDuration::clock_offset(
                zero,
                NtpTimestamp::from_raw((1 << 63) - 1),
                NtpTimestamp::from_raw(1 << 63),
                zero,
            ),
            NtpDuration::MAX
        );
        // Exactly half an era is ambiguous, it resolves to the negative side like the
        // timestamp difference does
        assert_eq!(
            NtpDuration::clock_offset(
                zero,
                NtpTimestamp::from_raw(1 << 63),
                NtpTimestamp::from_raw(1 << 63),
                zero,
            ),
            NtpDuration::MIN
        );
    }

    #[test]
    fn clock_offset_recovers_any_offset_anywhere_in_the_era() {
        let offsets = [
            NtpDuration::MIN,
            NtpDuration::from_raw(i64::MIN + 1),
            NtpDuration::from_secs(-3600),
            NtpDuration::from_raw(-1),
            NtpDuration::ZERO,
            NtpDuration::from_raw(1),
            NtpDuration::from_secs(3600),
            NtpDuration::from_raw(i64::MAX - 1),
            NtpDuration::MAX,
        ];
        let client_transmits = [0, 1, 1 << 63, u64::MAX, 0xc502_034c_36bb_a98e];
        let processing_times = [0, 1, 4 << 32];
        let network_delays = [0, 1, (1 << 32) / 20];

        for offset in offsets {
            for t1 in client_transmits {
                for processing in processing_times {
                    for network in network_delays {
                        // Symmetric network delay: the server receives at t1 + network + offset,
                        // replies after the processing time, and the client receives it after
                        // the same network delay
                        let t2 = t1
                            .wrapping_add(network)
                            .wrapping_add(offset.to_raw() as u64);
                        let t3 = t2.wrapping_add(processing);
                        let t4 = t1.wrapping_add(2 * network + processing);

                        assert_eq!(
                            NtpDuration::clock_offset(
                                NtpTimestamp::from_raw(t1),
                                NtpTimestamp::from_raw(t2),
                                NtpTimestamp::from_raw(t3),
                                NtpTimestamp::from_raw(t4),
                            ),
                            offset
                        );
                    }
                }
            }
        }
    }

    #[cfg(feature = "time")]
    #[test]
    fn duration_converting_to_time_duration_works() {
        assert_eq!(
            time::Duration::from(NtpDuration::from_secs(3600)),
            time::Duration::hours(1)
        );
        assert_eq!(
            NtpDuration::from_secs(-3600).into_time_duration(),
            time::Duration::hours(-1)
        );
        // -0.5 s
        assert_eq!(
            NtpDuration::from_raw(-(1 << 31)).into_time_duration(),
            time::Duration::milliseconds(-500)
        );
        // -1.5 s
        assert_eq!(
            NtpDuration::from_raw(-(3 << 31)).into_time_duration(),
            time::Duration::milliseconds(-1500)
        );
    }

    #[cfg(feature = "time")]
    #[test]
    fn duration_converting_to_time_duration_works_at_limits() {
        assert_eq!(
            NtpDuration::MIN.into_time_duration(),
            time::Duration::seconds(-(1 << 31))
        );
        assert_eq!(
            NtpDuration::MAX.into_time_duration(),
            time::Duration::seconds(1 << 31)
        );
    }

    #[cfg(feature = "time")]
    #[test]
    fn date_converting_to_offset_date_time_works() {
        let date = NtpDate::from_system_time(
            SystemTime::UNIX_EPOCH + Duration::new(1_000_000, 100_000_000),
        );

        let converted: time::OffsetDateTime = date.try_into().unwrap();

        assert_eq!(
            converted,
            time::OffsetDateTime::from_unix_timestamp_nanos(1_000_000_100_000_000).unwrap()
        );
        assert_eq!(date.into_offset_date_time().unwrap(), converted);
    }

    #[cfg(feature = "time")]
    #[test]
    fn date_converting_to_offset_date_time_fails_for_extreme_eras() {
        for era in [i64::MIN, -100, 100, i64::MAX] {
            let date = NtpDate::from_era_and_timestamp(era, NtpTimestamp::ZERO);

            assert_eq!(date.into_offset_date_time(), Err(ConversionError::Overflow));
        }
    }
}
