use crate::ntp_time::{NtpDate, NtpDuration};
use std::ops::Sub;
use std::time::{Duration, Instant, SystemTime};

/// The widest accepted steady clock window around a wall clock read
const MAX_SAMPLING_WINDOW: Duration = Duration::from_millis(1);

/// How many times the wall clock is read at most when the clock is started
const MAX_SAMPLING_ATTEMPTS: usize = 3;

/// A clock which tells the current date and time (UTC)
///
/// It is read at the start of each synchronization, the time elapsed after that is measured with
/// the [`SteadyClock`]. The default is [`StdWallClock`], which reads [`SystemTime`].
///
/// Each read is bracketed by two steady clock reads, to pair the date with the steady clock. If
/// they are more than 1 ms apart, e.g. because the thread was paused, the wall clock is read
/// again, up to three times per synchronization, and the most narrowly bracketed reading is used.
/// So a wall clock which takes longer than 1 ms to read, e.g. a real-time clock on a slow bus, is
/// read three times in each synchronization.
///
/// The accuracy of the wall clock does not affect the synchronized time: its error is part of
/// the clock offset reported by the server, so [`SynchronizationResult::datetime()`] compensates
/// for it. It only has to be within about 68 years of the actual time, so that the NTP era can
/// be determined. A system without a real-time clock can return with a fixed date, e.g. the build
/// date of the firmware.
///
/// [`SynchronizationResult::datetime()`]: crate::SynchronizationResult::datetime
///
/// # Example
///
/// A battery-backed real-time clock which counts seconds since the Unix epoch:
///
/// ```
/// use rsntp::{NtpDate, WallClock};
/// use std::time::Duration;
///
/// # fn read_rtc_unix_secs() -> u64 { 1_700_000_000 }
/// struct RealTimeClock;
///
/// impl WallClock for RealTimeClock {
///     fn now(&self) -> NtpDate {
///         NtpDate::from_unix_timestamp(Duration::from_secs(read_rtc_unix_secs()))
///     }
/// }
/// ```
pub trait WallClock {
    /// Returns with the current date and time
    fn now(&self) -> NtpDate;
}

/// A monotonic clock which measures elapsed time
///
/// It measures the time elapsed during the synchronization and after it, so changes to the wall
/// clock do not affect the results. The default is [`StdSteadyClock`], which reads
/// [`Instant`].
///
/// The readings of the clock can be of any type, as long as subtracting an earlier reading from
/// a later one yields the elapsed time as a [`Duration`]. Due to Rust's orphan rule, `Sub` can't
/// be implemented for a primitive like `u64`, wrap a raw counter value into a newtype instead.
/// The `Sub` implementation also takes care of the tick rate of the counter and of the
/// wrap-around of a narrow counter, but the elapsed time must stay below the wrap-around period
/// for as long as a [`SynchronizationResult`](crate::SynchronizationResult) is used.
///
/// Each synchronization works with its own clone of the clock, which is kept in the
/// [`SynchronizationResult`](crate::SynchronizationResult), so it should be cheap to clone, e.g. a
/// unit struct or a handle. Readings of different instances are never compared, so a clone may
/// count from its own origin. Cloning a synchronization result clones the clock too: the new
/// clone is anchored to the time of the original by reading both.
///
/// # Example
///
/// A free-running nanosecond counter:
///
/// ```
/// use rsntp::SteadyClock;
/// use std::ops::Sub;
/// use std::time::Duration;
///
/// # fn read_counter_nanos() -> u64 { 0 }
/// #[derive(Clone, Copy)]
/// struct Nanos(u64);
///
/// impl Sub for Nanos {
///     type Output = Duration;
///
///     fn sub(self, earlier: Nanos) -> Duration {
///         Duration::from_nanos(self.0.saturating_sub(earlier.0))
///     }
/// }
///
/// #[derive(Clone)]
/// struct NanosecondCounter;
///
/// impl SteadyClock for NanosecondCounter {
///     type Timestamp = Nanos;
///
///     fn now(&self) -> Nanos {
///         Nanos(read_counter_nanos())
///     }
/// }
/// ```
pub trait SteadyClock: Clone {
    /// A reading of the clock
    ///
    /// `later - earlier` must return with the time elapsed between the two readings.
    type Timestamp: Copy + Sub<Output = Duration>;

    /// Returns with the current reading of the clock
    fn now(&self) -> Self::Timestamp;
}

/// The default wall clock, which reads the system clock ([`SystemTime`])
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub struct StdWallClock;

impl WallClock for StdWallClock {
    fn now(&self) -> NtpDate {
        NtpDate::from_system_time(SystemTime::now())
    }
}

/// The default steady clock, which reads the monotonic clock of the standard library
/// ([`Instant`])
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub struct StdSteadyClock;

impl SteadyClock for StdSteadyClock {
    type Timestamp = Instant;

    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A clock which reads the wall clock only at start and follows the time with the steady clock
///
/// The wall clock is read only when the clock is started. The current time is derived by adding
/// the time elapsed on the steady clock since then, so changes to the wall clock do not affect it.
///
/// It only compares readings of its own steady clock instance, never readings of different
/// clones, so clones of the steady clock may count from different origins.
pub(crate) struct Clock<S: SteadyClock> {
    steady_clock: S,
    start_date: NtpDate,
    start_steady_time: S::Timestamp,
}

impl<S: SteadyClock> Clock<S> {
    /// Starts the clock at the current time of the wall clock
    ///
    /// The wall clock read is bracketed by two steady clock reads, and the wall clock time is
    /// paired with their midpoint. If the thread is paused around the wall clock read, the window
    /// between the steady clock reads gets wide and the pairing gets inaccurate, so the reading is
    /// retried, up to [`MAX_SAMPLING_ATTEMPTS`] times. The reading with the narrowest window is
    /// used.
    ///
    /// The steady clock is cloned first and only the clone, which the clock keeps, is read.
    pub fn start<W: WallClock>(wall_clock: &W, steady_clock: &S) -> Clock<S> {
        Self::start_with(|| wall_clock.now(), S::now, steady_clock.clone())
    }

    /// Starts the clock with `steady_clock`, which is read through `read_steady_clock`
    fn start_with(
        mut read_wall_clock: impl FnMut() -> NtpDate,
        mut read_steady_clock: impl FnMut(&S) -> S::Timestamp,
        steady_clock: S,
    ) -> Clock<S> {
        let mut sample = || {
            let steady_before = read_steady_clock(&steady_clock);
            let date = read_wall_clock();
            let window = read_steady_clock(&steady_clock) - steady_before;

            // The date belongs to the midpoint of the window, it is moved back to its start, so
            // that the steady clock reading needs no arithmetic other than subtraction
            (window, date.sub_std_duration(window / 2), steady_before)
        };

        let (mut best_window, mut best_date, mut best_steady_time) = sample();
        for _ in 1..MAX_SAMPLING_ATTEMPTS {
            if best_window <= MAX_SAMPLING_WINDOW {
                break;
            }

            let (window, date, steady_time) = sample();
            if window < best_window {
                best_window = window;
                best_date = date;
                best_steady_time = steady_time;
            }
        }

        Clock {
            steady_clock,
            start_date: best_date,
            start_steady_time: best_steady_time,
        }
    }

    /// Creates a clock which showed `date` when the steady clock was at `steady_time`
    #[cfg(test)]
    pub fn new(steady_clock: S, date: NtpDate, steady_time: S::Timestamp) -> Clock<S> {
        Clock {
            steady_clock,
            start_date: date,
            start_steady_time: steady_time,
        }
    }

    /// Returns with the current time of the clock
    ///
    /// Reads only the steady clock, not the wall clock.
    pub fn now(&self) -> NtpDate {
        self.start_date
            .add_std_duration(self.steady_clock.now() - self.start_steady_time)
    }
}

impl<S: SteadyClock> Clone for Clock<S> {
    /// Clones the steady clock and anchors the new clock to the current time of this one
    ///
    /// The clone may count from a different origin, so the start reading of this clock can't be
    /// reused. Instead, the clone is read between two readings of this clock, and is paired with
    /// their midpoint.
    fn clone(&self) -> Clock<S> {
        let steady_clock = self.steady_clock.clone();

        let date_before = self.now();
        let start_steady_time = steady_clock.now();
        let date_after = self.now();

        let start_date = date_after
            .checked_duration_since(date_before)
            .map_or(date_before, |window| {
                date_before + NtpDuration::from_raw(window.to_raw() / 2)
            });

        Clock {
            steady_clock,
            start_date,
            start_steady_time,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn now_follows_steady_clock() {
        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let steady_time = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
        let clock = Clock::new(StdSteadyClock, date, steady_time);

        let now = clock.now();
        let elapsed = steady_time.elapsed();

        assert!(now >= date + NtpDuration::from_secs(10));
        assert!(now <= date.add_std_duration(elapsed));
    }

    #[test]
    fn now_never_goes_backwards() {
        let start = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let clock = Clock::new(StdSteadyClock, start, Instant::now());

        let now_1 = clock.now();
        let now_2 = clock.now();

        assert!(now_1 >= start);
        assert!(now_2 >= now_1);
    }

    #[test]
    fn custom_clocks_are_used() {
        // A microsecond counter which wraps around at 2^32
        #[derive(Clone, Copy)]
        struct Micros(u32);

        impl Sub for Micros {
            type Output = Duration;

            fn sub(self, earlier: Micros) -> Duration {
                Duration::from_micros(self.0.wrapping_sub(earlier.0).into())
            }
        }

        #[derive(Clone)]
        struct Counter(Rc<Cell<u32>>);

        impl SteadyClock for Counter {
            type Timestamp = Micros;

            fn now(&self) -> Micros {
                Micros(self.0.get())
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let counter = Rc::new(Cell::new(u32::MAX - 999_999));
        let clock = Clock::start(&FixedWallClock(date), &Counter(counter.clone()));

        assert_eq!(clock.now(), date);

        // The counter wraps around
        counter.set(counter.get().wrapping_add(3_000_000));

        assert_eq!(clock.now(), date + NtpDuration::from_secs(3));
    }

    #[test]
    fn steady_clock_clones_with_own_origin_are_not_mixed() {
        #[derive(Clone, Copy)]
        struct Nanos(u64);

        impl Sub for Nanos {
            type Output = Duration;

            fn sub(self, earlier: Nanos) -> Duration {
                // Panics if a reading of another instance with a later origin is subtracted
                Duration::from_nanos(self.0.checked_sub(earlier.0).unwrap())
            }
        }

        // Counts nanoseconds of a shared hardware counter since the instance was created
        struct OwnOriginCounter {
            hardware: Rc<Cell<u64>>,
            origin: u64,
        }

        impl Clone for OwnOriginCounter {
            fn clone(&self) -> OwnOriginCounter {
                OwnOriginCounter {
                    hardware: self.hardware.clone(),
                    origin: self.hardware.get(),
                }
            }
        }

        impl SteadyClock for OwnOriginCounter {
            type Timestamp = Nanos;

            fn now(&self) -> Nanos {
                Nanos(self.hardware.get() - self.origin)
            }
        }

        struct FixedWallClock(NtpDate);

        impl WallClock for FixedWallClock {
            fn now(&self) -> NtpDate {
                self.0
            }
        }

        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let hardware = Rc::new(Cell::new(0));
        let steady_clock = OwnOriginCounter {
            hardware: hardware.clone(),
            origin: 0,
        };
        hardware.set(5_000_000_000);

        let clock = Clock::start(&FixedWallClock(date), &steady_clock);
        hardware.set(hardware.get() + 1_000_000_000);

        assert_eq!(clock.now(), date + NtpDuration::from_secs(1));

        let cloned = clock.clone();
        hardware.set(hardware.get() + 2_000_000_000);

        assert_eq!(clock.now(), date + NtpDuration::from_secs(3));
        assert_eq!(cloned.now(), date + NtpDuration::from_secs(3));
    }

    #[test]
    fn start_pairs_wall_clock_time_with_steady_midpoint() {
        let base = Instant::now();
        let date = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let mut steady_times = vec![base, base + Duration::from_micros(100)].into_iter();
        let mut wall_clock_reads = 0;

        let clock = Clock::start_with(
            || {
                wall_clock_reads += 1;
                date
            },
            |_| steady_times.next().unwrap(),
            StdSteadyClock,
        );

        assert_eq!(wall_clock_reads, 1);
        assert_eq!(
            clock.start_date,
            date.sub_std_duration(Duration::from_micros(50))
        );
        assert_eq!(clock.start_steady_time, base);
    }

    #[test]
    fn start_retries_when_sampling_window_is_too_wide() {
        let base = Instant::now();
        let date_1 = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let date_2 = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(2_000_000);
        let mut steady_times = vec![
            base,
            base + Duration::from_millis(200),
            base + Duration::from_millis(300),
            base + Duration::from_millis(300) + Duration::from_micros(100),
        ]
        .into_iter();
        let mut dates = vec![date_1, date_2].into_iter();

        let clock = Clock::start_with(
            || dates.next().unwrap(),
            |_| steady_times.next().unwrap(),
            StdSteadyClock,
        );

        assert_eq!(
            clock.start_date,
            date_2.sub_std_duration(Duration::from_micros(50))
        );
        assert_eq!(clock.start_steady_time, base + Duration::from_millis(300));
    }

    #[test]
    fn start_uses_narrowest_window_when_all_are_too_wide() {
        let base = Instant::now();
        let date_1 = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(1_000_000);
        let date_2 = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(2_000_000);
        let date_3 = NtpDate::UNIX_EPOCH + NtpDuration::from_secs(3_000_000);
        let mut steady_times = vec![
            base,
            base + Duration::from_millis(200),
            base + Duration::from_millis(300),
            base + Duration::from_millis(350),
            base + Duration::from_millis(400),
            base + Duration::from_millis(500),
        ]
        .into_iter();
        let mut dates = vec![date_1, date_2, date_3].into_iter();
        let mut wall_clock_reads = 0;

        let clock = Clock::start_with(
            || {
                wall_clock_reads += 1;
                dates.next().unwrap()
            },
            |_| steady_times.next().unwrap(),
            StdSteadyClock,
        );

        assert_eq!(wall_clock_reads, 3);
        assert_eq!(
            clock.start_date,
            date_2.sub_std_duration(Duration::from_millis(25))
        );
        assert_eq!(clock.start_steady_time, base + Duration::from_millis(300));
    }
}
