fn main() {
    // The high-level API: a clock which steps to the server time when synchronized
    let clock = rsntp::SntpClock::new();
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
