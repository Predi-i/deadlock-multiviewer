//! Opt-in evidence of the outer packet commands actually consumed by an audit.
//! A successful parse of a valid prefix is not equivalent to the full input.
//! The caller compares this receipt with an independent scan of the requested file.
use anyhow::{ensure, Result};
use haste::{demostream::CmdHeader, valveprotos::common::EDemoCommands};
use serde::Serialize;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AuditCoverage {
    packet_commands: u64,
    last_packet_command_tick: Option<i32>,
}

#[derive(Serialize)]
struct Receipt<'a> {
    stage: &'a str,
    packet_commands: u64,
    last_packet_command_tick: Option<i32>,
}

impl AuditCoverage {
    fn enabled() -> bool {
        std::env::var("DM_PARITY_COVERAGE").as_deref() == Ok("1")
    }

    pub(super) fn require_single_input(count: usize) -> Result<()> {
        ensure!(
            !Self::enabled() || count == 1,
            "DM_PARITY_COVERAGE requires exactly one input"
        );
        Ok(())
    }

    pub(super) fn observe(&mut self, header: &CmdHeader) {
        if matches!(header.cmd, EDemoCommands::DemPacket | EDemoCommands::DemSignonPacket) {
            self.packet_commands += 1;
            // Last in stream order, not max tick or a nested network tick.
            self.last_packet_command_tick = Some(header.tick);
        }
    }

    fn receipt(self, stage: &str) -> Receipt<'_> {
        Receipt {
            stage,
            packet_commands: self.packet_commands,
            last_packet_command_tick: self.last_packet_command_tick,
        }
    }

    /// Call only after run_to_end and the final output flush succeeded.
    pub(super) fn emit(self, stage: &str) -> Result<()> {
        if Self::enabled() {
            let payload = serde_json::to_string(&self.receipt(stage))?;
            let mut err = io::stderr().lock();
            writeln!(err, "[DM_AUDIT_END] {payload}")?;
            err.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haste::parser::{Context, Parser, Visitor};
    use haste_broadcast::BroadcastFile;
    use std::io::Cursor;

    impl Visitor for &mut AuditCoverage {
        fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
            self.observe(header);
            Ok(())
        }
    }

    fn append_header(stream: &mut Vec<u8>, cmd: EDemoCommands, tick: i32) {
        // BroadcastFile outer header: command, tick, reserved byte, body length.
        // Empty packet bodies are valid, but still count as outer commands.
        stream.push(cmd as u8);
        stream.extend_from_slice(&tick.to_le_bytes());
        stream.push(0);
        stream.extend_from_slice(&0u32.to_le_bytes());
    }

    fn read_packets(stream: &[u8]) -> AuditCoverage {
        let mut coverage = AuditCoverage::default();
        Parser::from_stream_with_visitor(BroadcastFile::start_reading(Cursor::new(stream)), &mut coverage)
            .expect("valid synthetic stream")
            .run_to_end()
            .expect("both the full stream and complete-command prefix parse successfully");
        coverage
    }

    #[test]
    fn coverage_distinguishes_valid_short_prefix_from_full_broadcast() {
        let mut bytes = Vec::new();
        append_header(&mut bytes, EDemoCommands::DemSignonPacket, -1);
        append_header(&mut bytes, EDemoCommands::DemPacket, 12);
        let boundary = bytes.len();
        append_header(&mut bytes, EDemoCommands::DemFullPacket, 13);
        append_header(&mut bytes, EDemoCommands::DemPacket, 32);
        append_header(&mut bytes, EDemoCommands::DemPacket, 31);
        append_header(&mut bytes, EDemoCommands::DemSyncTick, 99);

        let prefix = read_packets(&bytes[..boundary]);
        let full = read_packets(&bytes);
        assert_eq!((prefix.packet_commands, prefix.last_packet_command_tick), (2, Some(12)));
        assert_eq!((full.packet_commands, full.last_packet_command_tick), (4, Some(31)));
        assert_ne!(prefix, full);
        assert_eq!(
            serde_json::to_string(&full.receipt("audit-world")).unwrap(),
            r#"{"stage":"audit-world","packet_commands":4,"last_packet_command_tick":31}"#,
        );
    }
}
