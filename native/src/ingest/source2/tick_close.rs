//! Haste's tick callback follows the first outer command at a tick. The
//! match feed must publish only after the remaining same-tick commands.
use super::MatchVisitor;
use anyhow::Result;
use haste::{
    demostream::{CmdHeader, DemoStream},
    entities::{DeltaHeader, Entity},
    parser::{Context, Parser, Visitor},
};
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct TickClose {
    pending: Option<i32>,
}

impl TickClose {
    pub(super) fn before(&mut self, incoming: i32) -> Option<i32> {
        if self.pending.is_some_and(|t| t != incoming) {
            self.pending.take()
        } else {
            None
        }
    }

    pub(super) fn parsed_command(&mut self, tick: i32) {
        self.pending = Some(tick);
    }

    pub(super) fn finish(&mut self) -> Option<i32> {
        self.pending.take()
    }
}

/// Keep ownership outside the parser so a complete EOF can close the last
/// buffered tick against the parser's context. No frame or entity clone.
pub(in crate::ingest) struct MatchCallbacks<'a>(&'a RefCell<MatchVisitor>);

pub(in crate::ingest) fn match_parser<D: DemoStream>(
    stream: D,
    visitor: &RefCell<MatchVisitor>,
) -> Result<Parser<D, MatchCallbacks<'_>>> {
    Ok(Parser::from_stream_with_visitor(
        stream,
        MatchCallbacks(visitor),
    )?)
}

impl Visitor for MatchCallbacks<'_> {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.0.borrow_mut().on_cmd(ctx, header, data)
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        self.0.borrow_mut().on_entity(ctx, delta, entity)
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.0.borrow_mut().on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        self.0.borrow_mut().on_packet(ctx, kind, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::animation::{AbilityContacts, ContactStamp};

    #[test]
    fn same_tick_contacts_seal_once_across_chunks_with_late_departure() {
        for late_hit in [false, true] {
            for late_departure in [false, true] {
                let mut boundary = TickClose::default();
                let mut contacts = AbilityContacts::default();
                assert_eq!(boundary.before(100), None);
                boundary.parsed_command(100);
                if !late_hit {
                    contacts.record(100, 8, 210, |_| true, |_| Some(ContactStamp::fixture(1031)));
                }
                // A SourceTV chunk ending here is not a final EOF. There
                // still has not been a boundary on any legitimate command.
                assert_eq!(boundary.before(100), None);
                boundary.parsed_command(100);
                if late_hit {
                    contacts.record(100, 8, 210, |_| true, |_| Some(ContactStamp::fixture(1031)));
                }
                if late_departure {
                    contacts.departed(100, 210);
                }
                assert_eq!(boundary.before(101), Some(100));
                assert_eq!(contacts.has(210, ContactStamp::fixture(1031)), !late_departure);
                assert!(!contacts.has(210, ContactStamp::fixture(2055)));
                boundary.parsed_command(101);
                contacts.advance(101);
                assert!(!contacts.has(210, ContactStamp::fixture(1031)));
                assert_eq!(boundary.finish(), Some(101));
                assert_eq!(boundary.finish(), None);
            }
        }
    }
}
