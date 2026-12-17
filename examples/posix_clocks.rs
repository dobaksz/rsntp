//! Synchronization with custom clocks built on the POSIX `clock_gettime()`
//!
//! The wall clock reads `CLOCK_REALTIME`. The steady clock reads `CLOCK_BOOTTIME` on Linux and
//! Android, which keeps counting while the system is suspended, unlike `std::time::Instant`
//! (`CLOCK_MONOTONIC`), so the synchronized clock stays correct after a suspend. On other systems it reads
//! `CLOCK_MONOTONIC`.

#[cfg(unix)]
mod posix {
    use rsntp::{NtpDate, SteadyClock, WallClock};
    use std::mem::MaybeUninit;
    use std::ops::Sub;
    use std::time::Duration;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const STEADY_CLOCK_ID: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const STEADY_CLOCK_ID: libc::clockid_t = libc::CLOCK_MONOTONIC;

    /// Reads a POSIX clock
    ///
    /// Panics if the clock can't be read, as the clock traits can't report errors.
    fn clock_gettime(clock_id: libc::clockid_t) -> libc::timespec {
        let mut timespec = MaybeUninit::<libc::timespec>::uninit();

        // SAFETY: the pointer is valid for writing a timespec
        let result = unsafe { libc::clock_gettime(clock_id, timespec.as_mut_ptr()) };
        if result != 0 {
            panic!(
                "clock_gettime() failed: {}",
                std::io::Error::last_os_error()
            );
        }

        // SAFETY: clock_gettime() succeeded, so it has initialized the timespec
        unsafe { timespec.assume_init() }
    }

    /// A reading of the steady clock
    #[derive(Clone, Copy)]
    pub struct Timespec(libc::timespec);

    impl Timespec {
        fn as_nanos(&self) -> i128 {
            i128::from(self.0.tv_sec) * 1_000_000_000 + i128::from(self.0.tv_nsec)
        }
    }

    impl Sub for Timespec {
        type Output = Duration;

        fn sub(self, earlier: Timespec) -> Duration {
            // The clock is monotonic, but saturate rather than panic if the readings are swapped
            let elapsed_nanos = self.as_nanos() - earlier.as_nanos();

            Duration::from_nanos(u64::try_from(elapsed_nanos).unwrap_or(0))
        }
    }

    /// The steady clock: `CLOCK_BOOTTIME` or `CLOCK_MONOTONIC`
    #[derive(Clone, Copy)]
    pub struct PosixSteadyClock;

    impl SteadyClock for PosixSteadyClock {
        type Timestamp = Timespec;

        fn now(&self) -> Timespec {
            Timespec(clock_gettime(STEADY_CLOCK_ID))
        }
    }

    /// The wall clock: `CLOCK_REALTIME`
    pub struct PosixWallClock;

    impl WallClock for PosixWallClock {
        fn now(&self) -> NtpDate {
            let timespec = clock_gettime(libc::CLOCK_REALTIME);

            // A time before 1970 means that the clock is not set. The wall clock only needs to be
            // within about 68 years of the actual time, so the Unix epoch will do.
            let Ok(secs) = u64::try_from(timespec.tv_sec) else {
                return NtpDate::UNIX_EPOCH;
            };

            // tv_nsec is within [0, 999_999_999]
            NtpDate::from_unix_timestamp(Duration::new(secs, timespec.tv_nsec as u32))
        }
    }
}

#[cfg(unix)]
fn main() {
    let config = rsntp::Config::default()
        .wall_clock(posix::PosixWallClock)
        .steady_clock(posix::PosixSteadyClock);
    let clock = rsntp::SntpClock::from(rsntp::SntpClient::with_config(config));
    let time_info = clock.synchronize("pool.ntp.org").unwrap();

    let clock_offset = time_info.clock_offset();
    let sign = if clock_offset.signum() < 0 { "-" } else { "" };
    println!(
        "Clock offset: {sign}{:?}",
        clock_offset.abs_as_std_duration()
    );
    // The delay can be negative, e.g. when the server's timestamps are imprecise
    let round_trip_delay = time_info.round_trip_delay();
    let sign = if round_trip_delay.signum() < 0 {
        "-"
    } else {
        ""
    };
    println!(
        "Round trip delay: {sign}{:?}",
        round_trip_delay.abs_as_std_duration()
    );
    println!(
        "Synchronized UTC UNIX timestamp: {}",
        clock.now_ntp().unix_timestamp().unwrap().as_secs()
    );

    println!("Reference identifier: {}", time_info.reference_identifier());
    println!("Stratum: {}", time_info.stratum());
}

#[cfg(not(unix))]
fn main() {
    eprintln!("This example uses POSIX clocks, it runs only on Unix-like systems");
}
