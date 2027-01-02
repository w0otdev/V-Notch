use super::{Command, EntryId, Feedback, Reply, Request};
use vnotch_core::clipboard::store::SearchPageRequest;

const PAGE_LIMIT: i32 = 500;

#[derive(Default, PartialEq, Eq)]
enum Refresh {
    #[default]
    Idle,
    History,
    Query,
}

pub(super) enum ReplyDisposition {
    Current,
    FeedbackOnly,
    Ignore,
}

#[derive(Default)]
pub(crate) struct TraySync {
    pending_copy_ids: Vec<EntryId>,
    pub(super) pending_move_personal: Option<EntryId>,
    pending: bool,
    refresh: Refresh,
    version: u64,
}

impl TraySync {
    pub(crate) fn pending(&self) -> bool {
        self.pending
    }

    pub(crate) fn take_pending_copy_ids(&mut self) -> Vec<EntryId> {
        std::mem::take(&mut self.pending_copy_ids)
    }

    pub(super) fn idle(&self) -> bool {
        !self.pending && self.refresh == Refresh::Idle
    }

    pub(crate) fn defer_search(&mut self, command: Option<Command>) -> Option<Command> {
        command.filter(|command| !self.defer_refresh(command))
    }

    pub(super) fn history_changed(&mut self) {
        if self.refresh == Refresh::Idle {
            self.refresh = Refresh::History;
        }
    }

    pub(super) fn search_ready(&self) -> bool {
        self.refresh != Refresh::Idle && !self.pending
    }

    pub(super) fn query_changed(&self) -> bool {
        self.refresh == Refresh::Query
    }

    pub(super) fn blocks_input(&self) -> bool {
        self.pending || self.query_changed()
    }

    pub(crate) fn finish(&mut self) {
        self.pending = false;
    }

    pub(super) fn accept(&mut self, reply: &Reply) -> ReplyDisposition {
        if reply.version == self.version {
            self.finish();
            return ReplyDisposition::Current;
        }
        match &reply.feedback {
            Feedback::Approval(_)
            | Feedback::Message(_)
            | Feedback::PartialImport(..)
            | Feedback::DropImported => ReplyDisposition::FeedbackOnly,
            _ => ReplyDisposition::Ignore,
        }
    }

    pub(crate) fn defer_while_pending(&mut self, active: bool, command: &Command) -> bool {
        self.pending && active && self.defer_refresh(command)
    }

    fn defer_refresh(&mut self, command: &Command) -> bool {
        if matches!(command, Command::Refresh) {
            self.refresh = Refresh::Query;
            return true;
        }
        false
    }

    pub(super) fn request(
        &mut self,
        command: Command,
        (category, query): (&str, &str),
        next_offset: i32,
    ) -> Request {
        let mut offset = 0;
        match &command {
            Command::Lock => self.pending_move_personal = None,
            Command::Copy(ids) => self.pending_copy_ids.clone_from(ids),
            Command::LoadMore => offset = next_offset,
            _ => {}
        }
        self.refresh = Refresh::Idle;
        self.version += 1;
        self.pending = true;
        Request {
            version: self.version,
            search: SearchPageRequest {
                category: category.to_owned(),
                query: query.to_owned(),
                offset,
                limit: PAGE_LIMIT,
                ..Default::default()
            },
            command,
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.refresh = Refresh::Idle;
        self.pending_copy_ids.clear();
        self.pending_move_personal = None;
        self.version += 1;
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superseded_copy_and_import_replies_leave_the_current_request_pending() {
        let mut sync = TraySync::default();
        let previous = sync.request(Command::Refresh, ("All", ""), 0);
        let current = sync.request(Command::Refresh, ("All", "next"), 0);
        let mut reply = Reply {
            version: previous.version,
            data: None,
            feedback: Feedback::Copy(Default::default()),
        };
        assert!(matches!(sync.accept(&reply), ReplyDisposition::Ignore));
        assert!(sync.pending());
        for feedback in [Feedback::Message("clipboard.error"), Feedback::DropImported] {
            reply.feedback = feedback;
            assert!(matches!(
                sync.accept(&reply),
                ReplyDisposition::FeedbackOnly
            ));
            assert!(sync.pending());
        }
        reply.version = current.version;
        reply.feedback = Feedback::None;
        assert!(matches!(sync.accept(&reply), ReplyDisposition::Current));
        assert!(sync.idle());
    }

    #[test]
    fn only_an_active_pending_refresh_is_deferred_until_the_current_reply() {
        let mut sync = TraySync::default();
        assert!(!sync.defer_while_pending(true, &Command::Refresh));
        let request = sync.request(Command::Refresh, ("All", ""), 0);
        assert!(!sync.defer_while_pending(false, &Command::Refresh));
        assert!(!sync.defer_while_pending(true, &Command::Lock));
        assert!(!sync.query_changed());
        assert!(sync.defer_while_pending(true, &Command::Refresh));
        assert!(!sync.search_ready());
        let mut reply = Reply {
            version: request.version - 1,
            data: None,
            feedback: Feedback::None,
        };
        assert!(matches!(sync.accept(&reply), ReplyDisposition::Ignore));
        assert!(sync.pending());
        reply.version = request.version;
        assert!(matches!(sync.accept(&reply), ReplyDisposition::Current));
        assert!(sync.search_ready());
    }
}
