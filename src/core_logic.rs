use crate::clock::Clock;
use crate::error::{KissCode, ProtocolError, SynchronizationError};
use crate::ntp_time::{NtpDate, NtpDuration, NtpTimestamp};
use crate::packet::{LeapIndicator, Mode, Packet, ReferenceIdentifier};
use crate::result::SynchronizationResult;
use std::time::SystemTime;

pub struct Request {
    packet: Packet,
}

impl Request {
    pub fn new_with_transmit_time(transmit_time: SystemTime) -> Request {
        Request {
            packet: Packet {
                li: LeapIndicator::NoWarning,
                mode: Mode::Client,
                stratum: 0,
                reference_identifier: ReferenceIdentifier::Empty,
                reference_timestamp: NtpTimestamp::ZERO,
                originate_timestamp: NtpTimestamp::ZERO,
                receive_timestamp: NtpTimestamp::ZERO,
                transmit_timestamp: NtpDate::from_system_time(transmit_time).timestamp(),
            },
        }
    }

    pub fn as_bytes(&self) -> [u8; Packet::ENCODED_LEN] {
        self.packet.to_bytes()
    }

    fn into_packet(self) -> Packet {
        self.packet
    }
}

pub struct Reply {
    request: Packet,
    reply: Packet,
    reply_timestamp: NtpTimestamp,
    clock: Clock,
}

impl Reply {
    pub fn new_with_reply_time(
        request: Request,
        reply: Packet,
        reply_time: SystemTime,
        clock: Clock,
    ) -> Reply {
        Reply {
            request: request.into_packet(),
            reply,
            reply_timestamp: NtpDate::from_system_time(reply_time).timestamp(),
            clock,
        }
    }

    fn check(&self) -> Result<(), ProtocolError> {
        if self.reply.stratum == 0 {
            return Err(ProtocolError::KissODeath(KissCode::new(
                &self.reply.reference_identifier,
            )));
        }

        if self.reply.originate_timestamp != self.request.transmit_timestamp {
            return Err(ProtocolError::InvalidOriginateTimestamp);
        }

        if self.reply.transmit_timestamp.is_zero() {
            return Err(ProtocolError::InvalidTransmitTimestamp);
        }

        if self.reply.li == LeapIndicator::AlarmCondition || self.reply.stratum >= 16 {
            return Err(ProtocolError::ServerNotSynchronized);
        }

        if self.reply.mode != Mode::Server && self.reply.mode != Mode::Broadcast {
            return Err(ProtocolError::InvalidMode);
        }
        Ok(())
    }

    pub fn process(self) -> Result<SynchronizationResult, SynchronizationError> {
        self.check()?;

        // RFC 5905 naming: T1 = originate, T2 = receive, T3 = transmit, T4 = destination (reply).
        // The timestamps have no era: the delay uses differences taken modulo the era, and the
        // offset resolves the era from the difference of the exchange midpoints.
        let t1 = self.reply.originate_timestamp;
        let t2 = self.reply.receive_timestamp;
        let t3 = self.reply.transmit_timestamp;
        let t4 = self.reply_timestamp;
        let round_trip_delay = (t4 - t1)
            .checked_sub(t3 - t2)
            .ok_or(ProtocolError::TimestampOverflow)?;
        let clock_offset = NtpDuration::clock_offset(t1, t2, t3, t4);
        Ok(SynchronizationResult::new(
            clock_offset,
            round_trip_delay,
            self.reply.reference_identifier.clone(),
            self.reply.li,
            self.reply.stratum,
            self.clock,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! assert_between {
        ($var: expr, $lower: expr, $upper: expr) => {
            if $var < $lower || $var > $upper {
                panic!(
                    "Assertion failed, {:?} is not between {:?} and {:?}",
                    $var, $lower, $upper
                );
            }
        };
    }

    #[test]
    fn basic_synchronization_works() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(400),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(400),
            )
            .timestamp(),
        };

        let reply = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_millis(200),
            Clock::new(now, std::time::Instant::now()),
        );

        let result = reply.process().unwrap();

        assert_eq!(result.clock_offset().signum(), -1);
        assert_between!(
            result.clock_offset().abs_as_std_duration(),
            std::time::Duration::from_millis(490),
            std::time::Duration::from_millis(510)
        );
        assert_eq!(result.round_trip_delay().signum(), 1);
        assert_between!(
            result.round_trip_delay().abs_as_std_duration(),
            std::time::Duration::from_millis(190),
            std::time::Duration::from_millis(210)
        );

        assert_eq!(result.reference_identifier().to_string(), "LOCL");
        assert_eq!(result.leap_indicator(), LeapIndicator::NoWarning);
        assert_eq!(result.stratum(), 1);
    }

    #[test]
    fn sync_fails_if_reply_originate_ts_does_not_match_request_transmit_ts() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now - std::time::Duration::from_secs(1));

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: NtpDate::from_system_time(now).timestamp(),
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
        };

        let reply = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_reply_contains_zero_transmit_timestamp() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpTimestamp::ZERO,
        };

        let reply = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_decoded_reply_contains_zero_transmit_timestamp() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);
        let request_bytes = request.as_bytes();

        // Server reply (LI 0, version 4, mode 4, stratum 1, "LOCL") with an all-zero transmit field
        let mut raw = [0u8; Packet::ENCODED_LEN];
        raw[0] = 0x24;
        raw[1] = 0x01;
        raw[12..16].copy_from_slice(b"LOCL");
        raw[16..24].copy_from_slice(&[0xc5, 0x02, 0x02, 0xac, 0x41, 0x6e, 0x15, 0x87]);
        raw[24..32].copy_from_slice(&request_bytes[40..48]);
        raw[32..40].copy_from_slice(&request_bytes[40..48]);

        let reply_packet = Packet::from_bytes(&raw, "127.0.0.1:123".parse().unwrap()).unwrap();
        assert!(reply_packet.transmit_timestamp.is_zero());

        let err = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::InvalidTransmitTimestamp)
        ));
    }

    #[test]
    fn sync_fails_if_server_reports_alarm_condition() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::AlarmCondition,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
        };

        let err = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::ServerNotSynchronized)
        ));
    }

    #[test]
    fn sync_fails_if_server_reports_unsynchronized_stratum() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 16,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
        };

        let err = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::ServerNotSynchronized)
        ));
    }

    #[test]
    fn sync_fails_if_reply_contains_wrong_mode() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Client,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
        };

        let reply = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_kiss_o_death_received() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 0,
            reference_identifier: ReferenceIdentifier::new_ascii([0x52, 0x41, 0x54, 0x45]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_millis(500),
            )
            .timestamp(),
        };

        let reply = Reply::new_with_reply_time(
            request,
            reply_packet,
            now,
            Clock::new(now, std::time::Instant::now()),
        );

        let err = reply.process().unwrap_err();

        if let SynchronizationError::ProtocolError(ProtocolError::KissODeath(
            KissCode::RateExceeded,
        )) = err
        {
            // pass
        } else {
            panic!("Wrong error received");
        }
    }

    #[test]
    fn synchronization_result_is_exact() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(now);
        let transmit_date = NtpDate::from_system_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpTimestamp::ZERO,
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: (transmit_date + NtpDuration::from_secs(5)).timestamp(),
            transmit_timestamp: (transmit_date + NtpDuration::from_secs(6)).timestamp(),
        };

        let result = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_secs(3),
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap();

        // delay = (3 - 0) - (6 - 5), offset = ((5 - 0) + (6 - 3)) / 2
        assert_eq!(result.round_trip_delay(), NtpDuration::from_secs(2));
        assert_eq!(result.clock_offset(), NtpDuration::from_secs(4));
    }

    #[test]
    fn negative_round_trip_delay_is_accepted() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(now);
        let transmit_date = NtpDate::from_system_time(now);

        // The server reports 3 s of processing time within a local round trip of 2 s
        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpTimestamp::ZERO,
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: (transmit_date + NtpDuration::from_secs(1)).timestamp(),
            transmit_timestamp: (transmit_date + NtpDuration::from_secs(4)).timestamp(),
        };

        let result = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_secs(2),
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap();

        // delay = (2 - 0) - (4 - 1), offset = ((1 - 0) + (4 - 2)) / 2
        assert_eq!(result.round_trip_delay(), NtpDuration::from_secs(-1));
        assert_eq!(result.clock_offset(), NtpDuration::from_raw(3 << 31));
    }

    #[test]
    fn synchronization_works_across_era_rollover() {
        // 2036-02-07 06:28:16 UTC, the start of NTP era 1
        let era_1_start = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(2_085_978_496);
        let now = era_1_start - std::time::Duration::from_millis(100);
        let request = Request::new_with_transmit_time(now);

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpDate::from_system_time(
                now - std::time::Duration::from_secs(86400),
            )
            .timestamp(),
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: NtpDate::from_system_time(
                now + std::time::Duration::from_millis(300),
            )
            .timestamp(),
            transmit_timestamp: NtpDate::from_system_time(
                now + std::time::Duration::from_millis(300),
            )
            .timestamp(),
        };

        assert_eq!(NtpDate::from_system_time(now).era(), 0);
        assert_eq!(
            NtpDate::from_system_time(now + std::time::Duration::from_millis(300)).era(),
            1
        );

        let result = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_millis(200),
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap();

        assert_eq!(result.clock_offset().signum(), 1);
        assert_between!(
            result.clock_offset().abs_as_std_duration(),
            std::time::Duration::from_millis(190),
            std::time::Duration::from_millis(210)
        );
        assert_eq!(result.round_trip_delay().signum(), 1);
        assert_between!(
            result.round_trip_delay().abs_as_std_duration(),
            std::time::Duration::from_millis(190),
            std::time::Duration::from_millis(210)
        );
    }

    #[test]
    fn clock_offset_near_half_era_is_not_cancelled() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(now);
        // T2 = T3 = T1 + 2^31 + 1 s, T4 = T1 + 4 s
        let server = NtpTimestamp::from_raw(
            request
                .packet
                .transmit_timestamp
                .to_raw()
                .wrapping_add(((1 << 31) + 1) << 32),
        );

        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpTimestamp::ZERO,
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: server,
            transmit_timestamp: server,
        };

        let result = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_secs(4),
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap();

        assert_eq!(result.clock_offset(), NtpDuration::from_secs(i32::MAX));
        assert_eq!(result.round_trip_delay(), NtpDuration::from_secs(4));
    }

    #[test]
    fn sync_fails_if_round_trip_delay_overflows() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(now);
        let transmit_date = NtpDate::from_system_time(now);

        // T4 - T1 is almost +2^31 s and T3 - T2 is almost -2^31 s, so the delay is almost 2^32 s
        let reply_packet = Packet {
            li: LeapIndicator::NoWarning,
            mode: Mode::Server,
            stratum: 1,
            reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c]).unwrap(),
            reference_timestamp: NtpTimestamp::ZERO,
            originate_timestamp: request.packet.transmit_timestamp,
            receive_timestamp: transmit_date.timestamp(),
            transmit_timestamp: (transmit_date - NtpDuration::from_secs(i32::MAX)).timestamp(),
        };

        let err = Reply::new_with_reply_time(
            request,
            reply_packet,
            now + std::time::Duration::from_secs(i32::MAX as u64),
            Clock::new(now, std::time::Instant::now()),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::TimestampOverflow)
        ));
    }
}
