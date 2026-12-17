//! A synchronized clock in a `static`, synchronized by a spawned task while it is already in use

#[cfg(feature = "async")]
fn main() {
    use rsntp::AsyncSntpClock;
    use std::sync::LazyLock;

    static CLOCK: LazyLock<AsyncSntpClock> = LazyLock::new(AsyncSntpClock::new);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let synchronization = tokio::spawn(CLOCK.synchronize("pool.ntp.org"));

        println!("Local time: {:?}", CLOCK.now());

        let result = synchronization.await.unwrap().unwrap();
        let clock_offset = result.clock_offset();
        let sign = if clock_offset.signum() < 0 { "-" } else { "" };
        println!(
            "Clock offset: {sign}{:?}",
            clock_offset.abs_as_std_duration()
        );
        println!("Synchronized time: {:?}", CLOCK.now());
    });
}

#[cfg(not(feature = "async"))]
fn main() {
    eprintln!("This example needs the async feature");
}
