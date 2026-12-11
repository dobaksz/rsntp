fn main() {
    let client = rsntp::SntpClient::new();
    let time_info = client.synchronize("pool.ntp.org").unwrap();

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
        "Server UTC UNIX timestamp: {}",
        time_info.datetime().unix_timestamp().unwrap().as_secs()
    );

    println!("Reference identifier: {}", time_info.reference_identifier());
    println!("Stratum: {}", time_info.stratum());
}
