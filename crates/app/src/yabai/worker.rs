//! One background thread that talks to yabai, so the UI thread never waits on the socket.
//!
//! Jobs run in the order they were sent (a later command never overtakes an earlier one, as it
//! could with a latest-wins request). After a batch of commands the worker reads the desktops
//! again, once. Results land in an inbox and the waker runs the launcher's poll, which takes
//! them on the UI thread. The thread starts on the first job and ends after a while without
//! one; nothing runs while the Spaces screen is closed.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::Waker;

use super::model::Snapshot;
use super::{Error, Plan, Socket, Transport, query, run_plan};

/// How long the thread waits for another job before it ends.
const IDLE: Duration = Duration::from_secs(20);

enum Job {
    Refresh,
    Run(u64, Plan),
}

/// What came back.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// A plan finished (`id` from [`Worker::run`]).
    Ran { id: u64, result: Result<(), Error> },
    /// A fresh read of displays, desktops and windows.
    Snapshot(Result<Snapshot, Error>),
}

#[derive(Default)]
struct Shared {
    inbox: Mutex<VecDeque<Outcome>>,
    waker: Mutex<Option<Waker>>,
}

impl Shared {
    fn post(&self, outcome: Outcome) {
        if let Ok(mut inbox) = self.inbox.lock() {
            inbox.push_back(outcome);
        }
        if let Some(wake) = self.waker.lock().ok().and_then(|w| w.clone()) {
            wake();
        }
    }
}

/// The UI side of the worker.
#[derive(Default)]
pub(crate) struct Worker {
    /// The running thread's queue; `None` once it has ended. The thread clears it under the
    /// lock only after checking the queue is empty, so a job sent meanwhile is never lost.
    queue: Arc<Mutex<Option<Sender<Job>>>>,
    shared: Arc<Shared>,
    next_id: u64,
}

impl Worker {
    pub(crate) fn set_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.shared.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Reads the desktops again.
    pub(crate) fn refresh(&self) {
        self.send(Job::Refresh);
    }

    /// Runs `plan`, then reads the desktops again. Returns its id for the [`Outcome::Ran`].
    pub(crate) fn run(&mut self, plan: Plan) -> u64 {
        self.next_id += 1;
        self.send(Job::Run(self.next_id, plan));
        self.next_id
    }

    /// Everything that came back since the last call, oldest first.
    pub(crate) fn take(&self) -> Vec<Outcome> {
        self.shared
            .inbox
            .lock()
            .map(|mut inbox| inbox.drain(..).collect())
            .unwrap_or_default()
    }

    fn send(&self, job: Job) {
        let Ok(mut slot) = self.queue.lock() else {
            return;
        };
        // A thread that ended hands the job back; start a new one with it.
        let job = match slot.as_ref() {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        self.start(&mut slot, job);
    }

    fn start(&self, slot: &mut Option<Sender<Job>>, job: Job) {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(job);
        let queue = Arc::clone(&self.queue);
        let shared = Arc::clone(&self.shared);
        let socket = super::socket_path();
        let spawned = std::thread::Builder::new()
            .name("launch-yabai".to_owned())
            .spawn(move || work(&rx, &queue, &shared, socket));
        match spawned {
            Ok(_) => *slot = Some(tx),
            Err(e) => self.shared.post(Outcome::Snapshot(Err(Error::Unavailable(
                super::Unavailable::Failed(format!("Couldn't start a thread: {e}")),
            )))),
        }
    }
}

fn work(
    rx: &mpsc::Receiver<Job>,
    queue: &Mutex<Option<Sender<Job>>>,
    shared: &Shared,
    socket: PathBuf,
) {
    let mut yabai = Socket(socket);
    loop {
        let first = match rx.recv_timeout(IDLE) {
            Ok(job) => job,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let Ok(mut slot) = queue.lock() else {
                    return;
                };
                match rx.try_recv() {
                    Ok(job) => job,
                    Err(_) => {
                        *slot = None;
                        return;
                    }
                }
            }
        };
        run_batch(&mut yabai, first, rx, shared);
    }
}

/// Runs `first` and whatever is already queued behind it, then reads the desktops once.
fn run_batch(t: &mut dyn Transport, first: Job, rx: &mpsc::Receiver<Job>, shared: &Shared) {
    let mut next = Some(first);
    while let Some(job) = next {
        match job {
            Job::Refresh => {}
            Job::Run(id, plan) => {
                let result = run_plan(t, &plan);
                shared.post(Outcome::Ran { id, result });
            }
        }
        next = rx.try_recv().ok();
    }
    shared.post(Outcome::Snapshot(query(t)));
}

#[cfg(test)]
mod tests {
    use super::super::Cmd;
    use super::*;

    #[derive(Default)]
    struct Log(Vec<String>);

    impl Transport for Log {
        fn send(&mut self, args: &[String]) -> Result<String, Error> {
            self.0.push(args.join(" "));
            if args[0] == "query" {
                Ok("[]".to_owned())
            } else if args.iter().any(|a| a == "--destroy") {
                Err(Error::Refused("scripting-addition".to_owned()))
            } else {
                Ok(String::new())
            }
        }
    }

    #[test]
    fn runs_queued_commands_in_order_then_reads_once() {
        let shared = Shared::default();
        let (tx, rx) = mpsc::channel();
        tx.send(Job::Run(2, Plan::One(Cmd::DestroySpace(3))))
            .unwrap();
        tx.send(Job::Refresh).unwrap();
        tx.send(Job::Run(3, Plan::One(Cmd::Balance(1)))).unwrap();
        let mut log = Log::default();
        run_batch(
            &mut log,
            Job::Run(1, Plan::One(Cmd::FocusSpace(2))),
            &rx,
            &shared,
        );
        assert_eq!(
            log.0,
            [
                "space --focus 2",
                "space 3 --destroy",
                "space 1 --balance",
                "query --displays",
                "query --spaces",
                "query --windows",
            ]
        );
        let out: Vec<Outcome> = shared.inbox.lock().unwrap().drain(..).collect();
        assert!(matches!(
            out[0],
            Outcome::Ran {
                id: 1,
                result: Ok(())
            }
        ));
        assert!(matches!(
            out[1],
            Outcome::Ran {
                id: 2,
                result: Err(_)
            }
        ));
        assert!(matches!(
            out[2],
            Outcome::Ran {
                id: 3,
                result: Ok(())
            }
        ));
        assert!(matches!(&out[3], Outcome::Snapshot(Ok(s)) if s.spaces.is_empty()));
    }

    #[test]
    fn wakes_the_ui_for_each_result() {
        let shared = Shared::default();
        let count = Arc::new(Mutex::new(0));
        let c = Arc::clone(&count);
        *shared.waker.lock().unwrap() = Some(Arc::new(move || *c.lock().unwrap() += 1));
        let (_tx, rx) = mpsc::channel();
        run_batch(
            &mut Log::default(),
            Job::Run(1, Plan::One(Cmd::Balance(1))),
            &rx,
            &shared,
        );
        assert_eq!(*count.lock().unwrap(), 2, "the command, then the refresh");
    }
}
