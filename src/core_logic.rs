use crate::clock::{Clock, SteadyClock};
use crate::error::{KissCode, ProtocolError, SynchronizationError};
use crate::ntp_time::{NtpDate, NtpDuration, NtpTimestamp};
use crate::packet::{LeapIndicator, Mode, Packet, ReferenceIdentifier};
use crate::result::SynchronizationResult;
use std::net::SocketAddr;

pub struct Request {
    packet: Packet,
}

impl Request {
    pub fn new_with_transmit_time(transmit_time: NtpDate) -> Request {
        Request {
            packet: Packet {
                li: LeapIndicator::NoWarning,
                mode: Mode::Client,
                stratum: 0,
                reference_identifier: ReferenceIdentifier::Empty,
                reference_timestamp: NtpTimestamp::ZERO,
                originate_timestamp: NtpTimestamp::ZERO,
                receive_timestamp: NtpTimestamp::ZERO,
                transmit_timestamp: transmit_time.timestamp(),
            },
        }
    }

    /// Encodes the request into `buffer` and returns the encoded datagram, a prefix of `buffer`
    ///
    /// Currently it is only the header, extension fields will be appended after it.
    ///
    /// # Panics
    ///
    /// If `buffer` is too short for the request; [`Packet::MAX_LEN`] bytes are always enough.
    pub fn encode<'a>(&self, buffer: &'a mut [u8]) -> &'a [u8] {
        let len = self.packet.encode(buffer);
        &buffer[..len]
    }

    fn into_packet(self) -> Packet {
        self.packet
    }
}

pub struct Reply<S: SteadyClock> {
    request: Packet,
    reply: Packet,
    reply_timestamp: NtpTimestamp,
    clock: Clock<S>,
}

impl<S: SteadyClock> Reply<S> {
    pub fn new_with_reply_time(
        request: Request,
        reply: Packet,
        reply_time: NtpDate,
        clock: Clock<S>,
    ) -> Reply<S> {
        Reply {
            request: request.into_packet(),
            reply,
            reply_timestamp: reply_time.timestamp(),
            clock,
        }
    }

    /// Decodes the reply received by the transport
    ///
    /// `bytes_received` is the length reported by the transport. A length beyond the buffer is
    /// treated as a datagram truncated to the buffer, so a misbehaving transport cannot cause a
    /// panic. The reply may be longer than the header; the extension fields and/or MAC after it
    /// are ignored for now.
    pub fn from_received_bytes(
        request: Request,
        receive_buffer: &[u8],
        bytes_received: usize,
        server_address: SocketAddr,
        reply_time: NtpDate,
        clock: Clock<S>,
    ) -> Result<Reply<S>, ProtocolError> {
        let reply = Packet::from_bytes(
            &receive_buffer[..bytes_received.min(receive_buffer.len())],
            server_address,
        )?;

        Ok(Reply::new_with_reply_time(
            request, reply, reply_time, clock,
        ))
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

    pub fn process(self) -> Result<SynchronizationResult<S>, SynchronizationError> {
        self.check()?;

        // RFC 5905 naming: T1 = originate, T2 = receive, T3 = transmit, T4 = destination (reply).
        // The timestamps have no era, their differences are taken modulo the era.
        let t1 = self.reply.originate_timestamp;
        let t2 = self.reply.receive_timestamp;
        let t3 = self.reply.transmit_timestamp;
        let t4 = self.reply_timestamp;

        // delay = (T4 - T1) - (T3 - T2): both differences are short (the local round trip and the
        // server processing time), so they are exact
        let round_trip_delay = (t4 - t1)
            .checked_sub(t3 - t2)
            .ok_or(ProtocolError::TimestampOverflow)?;

        // offset = ((T2 - T1) + (T3 - T4)) / 2 = (T2 - T1) - delay / 2. Averaging the two
        // differences would be wrong near the half-era boundary, where they can wrap in opposite
        // directions and cancel. Only T2 - T1 is ambiguous (it is known modulo the era, 2^64 units),
        // so twice the offset, 2 * (T2 - T1) - delay, is known modulo 2^65 units: fold it into the
        // signed 65-bit range [-2^64, 2^64), which resolves the offset to [-2^31 s, 2^31 s), then
        // halve it. Halving last keeps the extra fractional bit, ties are rounded towards zero, so
        // the result always fits.
        let doubled_offset = 2 * (t2 - t1).to_raw() as i128 - round_trip_delay.to_raw() as i128;
        let doubled_offset = (doubled_offset + (1 << 64)).rem_euclid(1 << 65) - (1 << 64);
        let clock_offset = NtpDuration::from_raw((doubled_offset / 2) as i64);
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
    use crate::clock::StdSteadyClock;
    use std::time::SystemTime;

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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now + std::time::Duration::from_millis(200)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(
            now - std::time::Duration::from_secs(1),
        ));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_reply_contains_zero_transmit_timestamp() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_decoded_reply_contains_zero_transmit_timestamp() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
        let mut request_buffer = [0; Packet::MAX_LEN];
        let request_bytes = request.encode(&mut request_buffer);

        // Server reply (LI 0, version 4, mode 4, stratum 1, "LOCL") with an all-zero transmit field
        let mut raw = [0u8; Packet::HEADER_LEN];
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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::InvalidTransmitTimestamp)
        ));
    }

    #[test]
    fn request_is_encoded_as_header_only() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
        let mut buffer = [0xff; Packet::MAX_LEN];

        let encoded = request.encode(&mut buffer);

        assert_eq!(encoded.len(), Packet::HEADER_LEN);
        assert_eq!(encoded[0], 0x23); // LI 0, version 4, mode 3 (client)
        assert!(encoded[1..40].iter().all(|&byte| byte == 0));
        assert_eq!(
            encoded[40..48],
            NtpDate::from_system_time(now).timestamp().to_be_bytes()
        );
    }

    #[test]
    fn reply_with_extension_fields_is_accepted() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
        let transmit_bytes = NtpDate::from_system_time(now).timestamp().to_be_bytes();
        let server_bytes = (NtpDate::from_system_time(now) + NtpDuration::from_secs(5))
            .timestamp()
            .to_be_bytes();

        // A full buffer: a server reply (LI 0, version 4, mode 4, stratum 1, "LOCL") followed by
        // extension fields up to the end of the buffer
        let mut buffer = [0x5a; Packet::MAX_LEN];
        buffer[..Packet::HEADER_LEN].fill(0);
        buffer[0] = 0x24;
        buffer[1] = 0x01;
        buffer[12..16].copy_from_slice(b"LOCL");
        buffer[24..32].copy_from_slice(&transmit_bytes);
        buffer[32..40].copy_from_slice(&server_bytes);
        buffer[40..48].copy_from_slice(&server_bytes);

        let result = Reply::from_received_bytes(
            request,
            &buffer,
            buffer.len(),
            "127.0.0.1:123".parse().unwrap(),
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        )
        .unwrap()
        .process()
        .unwrap();

        assert_eq!(result.round_trip_delay(), NtpDuration::ZERO);
        assert_eq!(result.clock_offset(), NtpDuration::from_secs(5));
        assert_eq!(result.reference_identifier().to_string(), "LOCL");
    }

    #[test]
    fn sync_fails_if_server_reports_alarm_condition() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        );

        let result = reply.process();

        assert!(result.is_err());
    }

    #[test]
    fn sync_fails_if_kiss_o_death_received() {
        let now = SystemTime::now();
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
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
            NtpDate::from_system_time(now + std::time::Duration::from_secs(3)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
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
            NtpDate::from_system_time(now + std::time::Duration::from_secs(2)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));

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
            NtpDate::from_system_time(now + std::time::Duration::from_millis(200)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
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
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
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
            NtpDate::from_system_time(now + std::time::Duration::from_secs(4)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        )
        .process()
        .unwrap();

        assert_eq!(result.clock_offset(), NtpDuration::from_secs(i32::MAX));
        assert_eq!(result.round_trip_delay(), NtpDuration::from_secs(4));
    }

    #[test]
    fn clock_offset_reaches_the_most_negative_offset() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
        // T2 = T3 = T1 - (2^31 - 2) s, T4 = T1 + 4 s: ((2 * -(2^31 - 2)) - 4) / 2 = -2^31 s
        let server = NtpTimestamp::from_raw(
            request
                .packet
                .transmit_timestamp
                .to_raw()
                .wrapping_sub(((1 << 31) - 2) << 32),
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
            NtpDate::from_system_time(now + std::time::Duration::from_secs(4)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        )
        .process()
        .unwrap();

        assert_eq!(result.clock_offset(), NtpDuration::MIN);
    }

    #[test]
    fn clock_offset_rounds_ties_towards_zero() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        // (T2 - T1 in units, expected offset in units) with T3 = T1 and T4 = T1, so the offset is
        // half of T2 - T1
        let cases = [(1, 0), (-1, 0), (3, 1), (-3, -1)];

        for (receive_difference, expected) in cases {
            let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
            let t1 = request.packet.transmit_timestamp;

            let reply_packet = Packet {
                li: LeapIndicator::NoWarning,
                mode: Mode::Server,
                stratum: 1,
                reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c])
                    .unwrap(),
                reference_timestamp: NtpTimestamp::ZERO,
                originate_timestamp: t1,
                receive_timestamp: NtpTimestamp::from_raw(
                    t1.to_raw().wrapping_add_signed(receive_difference),
                ),
                transmit_timestamp: t1,
            };

            let result = Reply::new_with_reply_time(
                request,
                reply_packet,
                NtpDate::from_system_time(now),
                Clock::new(
                    StdSteadyClock,
                    NtpDate::from_system_time(now),
                    std::time::Instant::now(),
                ),
            )
            .process()
            .unwrap();

            assert_eq!(result.clock_offset(), NtpDuration::from_raw(expected));
        }
    }

    #[test]
    fn clock_offset_fits_at_limits() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        // (T2 - T1, T3 - T1 in units, expected offset) with T4 = T1:
        // - (2^64 - 1) / 2 units is the largest offset, rounded towards zero
        // - exactly half an era is ambiguous, it resolves to the negative side like the
        //   timestamp difference does
        let cases = [
            ((1 << 63) - 1, 1 << 63, NtpDuration::MAX),
            (1 << 63, 1 << 63, NtpDuration::MIN),
        ];

        for (receive_difference, transmit_difference, expected) in cases {
            let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
            let t1 = request.packet.transmit_timestamp;

            let reply_packet = Packet {
                li: LeapIndicator::NoWarning,
                mode: Mode::Server,
                stratum: 1,
                reference_identifier: ReferenceIdentifier::new_ascii([0x4c, 0x4f, 0x43, 0x4c])
                    .unwrap(),
                reference_timestamp: NtpTimestamp::ZERO,
                originate_timestamp: t1,
                receive_timestamp: NtpTimestamp::from_raw(
                    t1.to_raw().wrapping_add(receive_difference),
                ),
                transmit_timestamp: NtpTimestamp::from_raw(
                    t1.to_raw().wrapping_add(transmit_difference),
                ),
            };

            let result = Reply::new_with_reply_time(
                request,
                reply_packet,
                NtpDate::from_system_time(now),
                Clock::new(
                    StdSteadyClock,
                    NtpDate::from_system_time(now),
                    std::time::Instant::now(),
                ),
            )
            .process()
            .unwrap();

            assert_eq!(result.clock_offset(), expected);
        }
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
        // Client transmit times in seconds since the Unix epoch plus half a second, at different
        // points of the era: 1900 (start of era 0), 1968 (middle of the era), 2004, the last second
        // of era 0 and 2036 (start of era 1). The half second keeps the server timestamps off
        // zero, which would be rejected as an unset transmit timestamp.
        let client_transmits: [i64; 5] = [
            -2_208_988_800,
            -61_505_152,
            1_096_254_668,
            2_085_978_495,
            2_085_978_496,
        ];
        let processing_secs = [0, 4];
        let network_secs = [0, 1];

        for offset in offsets {
            for transmit_secs in client_transmits {
                for processing in processing_secs {
                    for network in network_secs {
                        let now = if transmit_secs >= 0 {
                            SystemTime::UNIX_EPOCH
                                + std::time::Duration::from_secs(transmit_secs as u64)
                        } else {
                            SystemTime::UNIX_EPOCH
                                - std::time::Duration::from_secs(transmit_secs.unsigned_abs())
                        } + std::time::Duration::from_millis(500);
                        let request =
                            Request::new_with_transmit_time(NtpDate::from_system_time(now));
                        let t1 = request.packet.transmit_timestamp.to_raw();
                        // Symmetric network delay: the server receives at T1 + network + offset,
                        // replies after the processing time, and the client receives the reply
                        // after the same network delay
                        let t2 = t1
                            .wrapping_add(network << 32)
                            .wrapping_add(offset.to_raw() as u64);
                        let t3 = t2.wrapping_add(processing << 32);

                        let reply_packet = Packet {
                            li: LeapIndicator::NoWarning,
                            mode: Mode::Server,
                            stratum: 1,
                            reference_identifier: ReferenceIdentifier::new_ascii([
                                0x4c, 0x4f, 0x43, 0x4c,
                            ])
                            .unwrap(),
                            reference_timestamp: NtpTimestamp::ZERO,
                            originate_timestamp: request.packet.transmit_timestamp,
                            receive_timestamp: NtpTimestamp::from_raw(t2),
                            transmit_timestamp: NtpTimestamp::from_raw(t3),
                        };

                        let result = Reply::new_with_reply_time(
                            request,
                            reply_packet,
                            NtpDate::from_system_time(
                                now + std::time::Duration::from_secs(2 * network + processing),
                            ),
                            Clock::new(
                                StdSteadyClock,
                                NtpDate::from_system_time(now),
                                std::time::Instant::now(),
                            ),
                        )
                        .process()
                        .unwrap();

                        assert_eq!(result.clock_offset(), offset);
                        assert_eq!(
                            result.round_trip_delay(),
                            NtpDuration::from_secs(2 * network as i32)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn sync_fails_if_round_trip_delay_overflows() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let request = Request::new_with_transmit_time(NtpDate::from_system_time(now));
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
            NtpDate::from_system_time(now + std::time::Duration::from_secs(i32::MAX as u64)),
            Clock::new(
                StdSteadyClock,
                NtpDate::from_system_time(now),
                std::time::Instant::now(),
            ),
        )
        .process()
        .unwrap_err();

        assert!(matches!(
            err,
            SynchronizationError::ProtocolError(ProtocolError::TimestampOverflow)
        ));
    }
}
