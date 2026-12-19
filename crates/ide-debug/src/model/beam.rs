//! The BEAM-only part of the model (DBG-07): mailboxes and callers of paused processes,
//! held callers, the options (break on raise, raise notices, crash events), call histories,
//! and the notices (raises, crashes) the engine sends. Lives in the snapshot as one
//! [`BeamState`] behind an `Arc`, replaced only when it changes.

use std::sync::Arc;

use super::{CommandError, Kind, Model, ProcessHandle, now_ns};
use crate::decode::beam::{
    self as dbeam, CallersMsg, CrashedMsg, HistoryPage, HistoryStoppedMsg, HoldMsg, MailboxMsg,
    OptionsMsg, RaisedMsg, RecordingMsg,
};
use crate::decode::{Limits, Text, WirePid};
use crate::features::Feature;
use crate::wire::{BeamOptions, ProcId, encode, event, method};

/// Notices kept (oldest dropped first).
pub const MAX_NOTICES: usize = 64;
/// Processes whose history is recorded at once (the engine's limit).
pub const MAX_RECORDED: usize = 16;

/// A BEAM-only UI command ([`super::Command::Beam`]).
#[derive(Clone, Debug)]
pub enum BeamCommand {
    /// A page of a paused process's mailbox (with its links and monitors).
    Mailbox {
        /// The process.
        handle: ProcessHandle,
        /// First message.
        offset: u32,
        /// Messages (≤ 500).
        limit: u32,
    },
    /// The callers waiting on these paused processes (≤ 64).
    Callers(Vec<ProcessHandle>),
    /// Hold (suspend) a paused process's callers, or release them.
    HoldCallers(ProcessHandle, bool),
    /// Break on raise, raise notices, crash events; kept and sent again at every attach.
    Options(BeamOptions),
    /// Record the call history of these processes (≤ 16 at once).
    HistoryStart(Vec<ProcessHandle>),
    /// Stop recording these processes (`None`: all).
    HistoryStop(Option<Vec<ProcessHandle>>),
    /// A page of a process's history: up to `limit` events before `before` (a sequence
    /// number; `None`: the latest).
    History {
        /// The process.
        handle: ProcessHandle,
        /// Before this sequence number.
        before: Option<u64>,
        /// Events (≤ 500).
        limit: u32,
    },
    /// Remove a notice (`None`: all of them).
    Dismiss(Option<u64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BeamKind {
    Mailbox(ProcId),
    Callers,
    Hold(ProcId),
    Options,
    Recording,
    History(ProcId),
}

#[derive(Debug)]
pub(crate) enum BeamAnswer {
    Mailbox(MailboxMsg),
    Callers(CallersMsg),
    Hold(HoldMsg),
    Options(OptionsMsg),
    Recording(RecordingMsg),
    History(HistoryPage),
}

/// What a notice is about.
#[derive(Clone, Debug)]
pub enum NoticeKind {
    /// An exception left an uninstrumented project function.
    Raised(RaisedMsg),
    /// A project process crashed.
    Crashed(CrashedMsg),
    /// The call history stopped recording (overload).
    HistoryStopped(HistoryStoppedMsg),
}

/// A notice for the Debug view.
#[derive(Clone, Debug)]
pub struct Notice {
    /// Identity (for [`BeamCommand::Dismiss`]).
    pub id: u64,
    /// The link it came on (its pids name processes of that connection).
    pub link: u32,
    /// When the session received it (ns since the Unix epoch).
    pub received_ns: i64,
    /// What it says.
    pub kind: NoticeKind,
}

impl Notice {
    /// The process it is about, with its message's text.
    pub fn pid(&self) -> Option<(&Text, WirePid)> {
        match &self.kind {
            NoticeKind::Raised(m) => Some((&m.text, m.pid)),
            NoticeKind::Crashed(m) => Some((&m.text, m.pid)),
            NoticeKind::HistoryStopped(_) => None,
        }
    }
}

/// The BEAM-only state of a snapshot.
#[derive(Clone, Debug, Default)]
pub struct BeamState {
    /// The options as the IDE asked for them.
    pub options: BeamOptions,
    /// The options as the engine of this link answered (`None`: not sent or not answered).
    pub applied: Option<BeamOptions>,
    /// The latest MAILBOX answer per paused process, by pid (dropped when it resumes).
    pub mailboxes: Vec<(ProcId, Arc<MailboxMsg>)>,
    /// The latest CALLERS answer and when it arrived (ns since the Unix epoch).
    pub callers: Option<(Arc<CallersMsg>, i64)>,
    /// Paused processes whose callers are held, by pid.
    pub holds: Vec<ProcId>,
    /// Processes whose history is being recorded, by pid.
    pub recording: Vec<ProcId>,
    /// The latest HISTORY page per process, by pid.
    pub histories: Vec<(ProcId, Arc<HistoryPage>)>,
    /// Notices, oldest first (at most [`MAX_NOTICES`]).
    pub notices: Vec<Arc<Notice>>,
}

impl BeamState {
    /// The latest mailbox page of `pid`.
    pub fn mailbox(&self, pid: ProcId) -> Option<&Arc<MailboxMsg>> {
        self.mailboxes
            .binary_search_by(|(p, _)| p.cmp(&pid))
            .ok()
            .map(|i| &self.mailboxes[i].1)
    }

    /// The latest history page of `pid`.
    pub fn history(&self, pid: ProcId) -> Option<&Arc<HistoryPage>> {
        self.histories
            .binary_search_by(|(p, _)| p.cmp(&pid))
            .ok()
            .map(|i| &self.histories[i].1)
    }

    /// Whether `pid`'s callers are held.
    pub fn holds(&self, pid: ProcId) -> bool {
        self.holds.binary_search(&pid).is_ok()
    }

    /// Whether `pid`'s history is being recorded.
    pub fn records(&self, pid: ProcId) -> bool {
        self.recording.binary_search(&pid).is_ok()
    }
}

fn put<T>(v: &mut Vec<(ProcId, T)>, pid: ProcId, x: T) {
    match v.binary_search_by(|(p, _)| p.cmp(&pid)) {
        Ok(i) => v[i].1 = x,
        Err(i) => v.insert(i, (pid, x)),
    }
}

fn drop_pid<T>(v: &mut Vec<(ProcId, T)>, pid: ProcId) -> bool {
    match v.binary_search_by(|(p, _)| p.cmp(&pid)) {
        Ok(i) => {
            v.remove(i);
            true
        }
        Err(_) => false,
    }
}

fn set_flag(v: &mut Vec<ProcId>, pid: ProcId, on: bool) {
    match (v.binary_search(&pid), on) {
        (Err(i), true) => v.insert(i, pid),
        (Ok(i), false) => {
            v.remove(i);
        }
        _ => {}
    }
}

/// Is `m` one of this part's events?
pub(crate) fn is_event(m: u16) -> bool {
    matches!(m, event::RAISED | event::CRASHED | event::HISTORY_STOPPED)
}

/// Decodes the answer of a BEAM-only request.
pub(crate) fn decode_answer(
    k: BeamKind,
    payload: &[u8],
    lim: &Limits,
) -> Result<BeamAnswer, crate::decode::DecodeError> {
    Ok(match k {
        BeamKind::Mailbox(_) => BeamAnswer::Mailbox(dbeam::mailbox(payload, lim)?),
        BeamKind::Callers => BeamAnswer::Callers(dbeam::callers(payload, lim)?),
        BeamKind::Hold(_) => BeamAnswer::Hold(dbeam::hold(payload, lim)?),
        BeamKind::Options => BeamAnswer::Options(dbeam::options(payload, lim)?),
        BeamKind::Recording => BeamAnswer::Recording(dbeam::recording(payload, lim)?),
        BeamKind::History(_) => BeamAnswer::History(dbeam::history(payload, lim)?),
    })
}

impl Model {
    fn beam_mut(&mut self) -> &mut BeamState {
        self.dirty = true;
        Arc::make_mut(&mut self.beam)
    }

    fn handle_node(&self, h: ProcessHandle) -> Result<Box<str>, CommandError> {
        if h.link != self.link {
            return Err(CommandError::Stale {
                handle: h.link,
                current: self.link,
            });
        }
        if !self.connected() {
            return Err(CommandError::NotConnected);
        }
        Ok(self.node_name(h.pid))
    }

    fn pids_of(&self, hs: &[ProcessHandle]) -> Result<Vec<(Box<str>, ProcId)>, CommandError> {
        hs.iter()
            .map(|h| self.handle_node(*h).map(|n| (n, h.pid)))
            .collect()
    }

    pub(super) fn beam_command(&mut self, c: BeamCommand) -> Result<(), CommandError> {
        match c {
            BeamCommand::Mailbox {
                handle,
                offset,
                limit,
            } => {
                let node = self.handle_node(handle)?;
                self.push_req(
                    Kind::Beam(BeamKind::Mailbox(handle.pid)),
                    method::MAILBOX,
                    encode::mailbox(&node, handle.pid, offset, limit),
                );
            }
            BeamCommand::Callers(hs) => {
                let ps = self.pids_of(&hs[..hs.len().min(64)])?;
                let refs: Vec<(&str, ProcId)> = ps.iter().map(|(n, p)| (&**n, *p)).collect();
                self.push_req(
                    Kind::Beam(BeamKind::Callers),
                    method::CALLERS,
                    encode::callers(&refs),
                );
            }
            BeamCommand::HoldCallers(h, hold) => {
                let node = self.handle_node(h)?;
                if hold {
                    self.paused_index(h)?;
                }
                self.push_req(
                    Kind::Beam(BeamKind::Hold(h.pid)),
                    method::HOLD_CALLERS,
                    encode::hold_callers(&node, h.pid, hold),
                );
            }
            BeamCommand::Options(o) => {
                self.beam_mut().options = o;
                if self.connected() {
                    self.push_req(
                        Kind::Beam(BeamKind::Options),
                        method::BEAM_OPTIONS,
                        encode::beam_options(o),
                    );
                }
            }
            BeamCommand::HistoryStart(hs) => {
                let ps = self.pids_of(&hs[..hs.len().min(MAX_RECORDED)])?;
                let refs: Vec<(&str, ProcId)> = ps.iter().map(|(n, p)| (&**n, *p)).collect();
                self.push_req(
                    Kind::Beam(BeamKind::Recording),
                    method::HISTORY_START,
                    encode::history_start(&refs),
                );
            }
            BeamCommand::HistoryStop(hs) => {
                if !self.connected() {
                    return Err(CommandError::NotConnected);
                }
                let payload = match hs {
                    None => encode::history_stop(None),
                    Some(hs) => {
                        let ps = self.pids_of(&hs)?;
                        let refs: Vec<(&str, ProcId)> =
                            ps.iter().map(|(n, p)| (&**n, *p)).collect();
                        encode::history_stop(Some(&refs))
                    }
                };
                self.push_req(
                    Kind::Beam(BeamKind::Recording),
                    method::HISTORY_STOP,
                    payload,
                );
            }
            BeamCommand::History {
                handle,
                before,
                limit,
            } => {
                let node = self.handle_node(handle)?;
                self.push_req(
                    Kind::Beam(BeamKind::History(handle.pid)),
                    method::HISTORY,
                    encode::history(&node, handle.pid, before, limit),
                );
            }
            BeamCommand::Dismiss(id) => {
                let s = self.beam_mut();
                match id {
                    None => s.notices.clear(),
                    Some(id) => s.notices.retain(|n| n.id != id),
                }
            }
        }
        Ok(())
    }

    /// The per-link state goes with the link's engine (the options and notices stay).
    pub(super) fn beam_clear(&mut self) {
        let s = &self.beam;
        if s.applied.is_none()
            && s.mailboxes.is_empty()
            && s.callers.is_none()
            && s.holds.is_empty()
            && s.recording.is_empty()
            && s.histories.is_empty()
        {
            return;
        }
        let s = self.beam_mut();
        s.applied = None;
        s.mailboxes.clear();
        s.callers = None;
        s.holds.clear();
        s.recording.clear();
        s.histories.clear();
    }

    /// The engine answered DEBUG_INFO: the options go out again when it has them and the
    /// IDE asked for something else than its defaults.
    pub(super) fn beam_attached(&mut self) {
        let has =
            self.features.has(Feature::BreakOnRaise) || self.features.has(Feature::CrashEvents);
        let o = self.beam.options;
        if has && o != BeamOptions::default() {
            self.push_req(
                Kind::Beam(BeamKind::Options),
                method::BEAM_OPTIONS,
                encode::beam_options(o),
            );
        }
    }

    /// A paused process resumed or exited: its mailbox and hold are no longer current.
    pub(super) fn beam_resumed(&mut self, pid: ProcId) {
        let s = &self.beam;
        let has = s.mailbox(pid).is_some() || s.holds(pid);
        if has {
            let s = self.beam_mut();
            drop_pid(&mut s.mailboxes, pid);
            set_flag(&mut s.holds, pid, false);
        }
    }

    pub(super) fn beam_event(&mut self, m: u16, payload: &[u8]) -> Result<(), ()> {
        let lim = self.limits;
        let kind = match m {
            event::RAISED => NoticeKind::Raised(dbeam::raised(payload, &lim).map_err(|_| ())?),
            event::CRASHED => {
                let c = dbeam::crashed(payload, &lim).map_err(|_| ())?;
                let pid = self.proc_id(&c.text, c.pid);
                let s = self.beam_mut();
                set_flag(&mut s.recording, pid, false);
                NoticeKind::Crashed(c)
            }
            event::HISTORY_STOPPED => {
                let h = dbeam::history_stopped(payload, &lim).map_err(|_| ())?;
                let pids: Vec<ProcId> = h.pids.iter().map(|p| self.proc_id(&h.text, *p)).collect();
                let s = self.beam_mut();
                for p in pids {
                    set_flag(&mut s.recording, p, false);
                }
                NoticeKind::HistoryStopped(h)
            }
            _ => return Ok(()),
        };
        self.next_notice += 1;
        let n = Notice {
            id: self.next_notice,
            link: self.link,
            received_ns: now_ns(),
            kind,
        };
        let s = self.beam_mut();
        if s.notices.len() >= MAX_NOTICES {
            s.notices.remove(0);
        }
        s.notices.push(Arc::new(n));
        Ok(())
    }

    pub(super) fn beam_reply(&mut self, k: BeamKind, a: BeamAnswer) {
        match (k, a) {
            (BeamKind::Mailbox(pid), BeamAnswer::Mailbox(m)) => {
                // Only while it is paused (an answer after the resume is dropped).
                if self
                    .paused
                    .binary_search_by(|p| p.handle.pid.cmp(&pid))
                    .is_ok()
                {
                    put(&mut self.beam_mut().mailboxes, pid, Arc::new(m));
                }
            }
            (BeamKind::Callers, BeamAnswer::Callers(c)) => {
                let holds: Vec<(ProcId, bool)> = c
                    .servers
                    .iter()
                    .map(|s| (self.proc_id(&c.text, s.pid), s.hold))
                    .collect();
                let s = self.beam_mut();
                for (p, h) in holds {
                    set_flag(&mut s.holds, p, h);
                }
                s.callers = Some((Arc::new(c), now_ns()));
            }
            (BeamKind::Hold(pid), BeamAnswer::Hold(h)) => {
                set_flag(&mut self.beam_mut().holds, pid, h.hold);
            }
            (BeamKind::Options, BeamAnswer::Options(o)) => {
                self.beam_mut().applied = Some(o.options);
            }
            (BeamKind::Recording, BeamAnswer::Recording(r)) => {
                let mut pids: Vec<ProcId> = r
                    .recording
                    .iter()
                    .map(|p| self.proc_id(&r.text, *p))
                    .collect();
                pids.sort();
                pids.dedup();
                self.beam_mut().recording = pids;
            }
            (BeamKind::History(pid), BeamAnswer::History(h)) => {
                put(&mut self.beam_mut().histories, pid, Arc::new(h));
            }
            _ => {}
        }
    }

    /// A failed BEAM-only request: a mailbox of a process that is gone is dropped. True:
    /// say nothing (BEAM_OPTIONS of an engine without this part).
    pub(super) fn beam_failed(&mut self, k: BeamKind, e: &CommandError) -> bool {
        match k {
            BeamKind::Mailbox(pid) => {
                if self.beam.mailbox(pid).is_some() {
                    drop_pid(&mut self.beam_mut().mailboxes, pid);
                }
                false
            }
            BeamKind::Options => {
                if self.beam.applied.is_some() {
                    self.beam_mut().applied = None;
                }
                let _ = e;
                !self.features.has(Feature::BreakOnRaise)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pid(id: u32) -> ProcId {
        ProcId {
            node: 0,
            id,
            serial: 0,
            creation: 1,
        }
    }

    #[test]
    fn sorted_tables_insert_replace_and_drop() {
        let mut v: Vec<(ProcId, u32)> = Vec::new();
        put(&mut v, pid(3), 1);
        put(&mut v, pid(1), 2);
        put(&mut v, pid(3), 3);
        assert_eq!(v, vec![(pid(1), 2), (pid(3), 3)]);
        assert!(drop_pid(&mut v, pid(1)));
        assert!(!drop_pid(&mut v, pid(1)));
        let mut f = Vec::new();
        set_flag(&mut f, pid(2), true);
        set_flag(&mut f, pid(1), true);
        set_flag(&mut f, pid(2), true);
        assert_eq!(f, vec![pid(1), pid(2)]);
        set_flag(&mut f, pid(1), false);
        assert_eq!(f, vec![pid(2)]);
    }
}
