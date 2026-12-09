//! The control: which pane, which tap.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::befehl::{report_read, report_refusal, report_sessions, run_and_report_command};
use super::buendler::{parse_tap_line, Block, Bundler, TapLine};
use super::eingabe::{parse_input, refused_job, send_job, Input};
use super::http::{request, HttpError};
use super::prozess::terminate;
use super::zuschauer::{push_page, report_send_result, send_and_report, Viewer};
use super::zustand::set_relay_pane;
use super::{log, TAP_MAX};
use crate::config::Connection;

pub(super) struct Control {
    c: Connection,
    tap: Option<Tap>,
    viewer: Option<Viewer>,
    /// Set by a bundler on 403; the main loop then hangs up.
    pub(super) fatal: Arc<Mutex<Option<String>>>,
}

impl Control {
    pub(super) fn new(c: Connection) -> Self {
        Control {
            c,
            tap: None,
            viewer: None,
            fatal: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn process(&mut self, data: &str) {
        let input = match parse_input(data) {
            Ok(e) => e,
            Err(reason) => {
                self.answer_unreadable(data, reason);
                return;
            }
        };

        match input {
            Input::Resize => {}
            Input::Viewer => self.keep_viewer(),
            Input::Page => {
                log("Page requested.");
                let c = self.c.clone();
                let e = self.fatal.clone();
                std::thread::spawn(move || push_page(&c, &e));
            }
            Input::Send(send_req) => {
                let c = self.c.clone();
                std::thread::spawn(move || send_and_report(&c, &send_req));
            }
            Input::Keys { pane, b64 } => {
                if let Some((tap, _)) = self.tap_for(&pane) {
                    tap.write_json(&serde_json::json!({ "input": b64 }));
                }
            }
            Input::FirstFrame { pane } => {
                // A fresh tap starts with a full screen anyway; a second one
                // right behind it would be double load.
                if let Some((tap, false)) = self.tap_for(&pane) {
                    tap.write_json(&serde_json::json!({ "screen": true }));
                }
            }
            Input::End { pane } => {
                if self.tap.as_ref().is_some_and(|t| t.pane == pane) {
                    self.end_tap("end from the browser");
                }
            }
            Input::Command(command) => {
                log(&format!(
                    "Command for job {} in {} (timeout {} s)",
                    command.job, command.pane, command.timeout
                ));
                let c = self.c.clone();
                std::thread::spawn(move || run_and_report_command(&c, &command));
            }
            Input::Read(req) => {
                log(&format!(
                    "Read for job {}: {} lines from {}",
                    req.job, req.lines, req.pane
                ));
                let c = self.c.clone();
                std::thread::spawn(move || report_read(&c, &req));
            }
            Input::Sessions(sessions) => {
                log(&format!(
                    "Sessions for job {} (timeout {} s)",
                    sessions.job, sessions.timeout
                ));
                let c = self.c.clone();
                std::thread::spawn(move || report_sessions(&c, &sessions));
            }
        }
    }

    /// Logs an unreadable input and still answers it when it names a job.
    fn answer_unreadable(&self, data: &str, reason: String) {
        log(&reason);
        // An unreadable `senden` with a job still gets an answer;
        // otherwise the browser waits in vain.
        if let Some(job) = send_job(data) {
            let c = self.c.clone();
            std::thread::spawn(move || report_send_result(&c, Some(&job), &Err(reason)));
        } else if let Some(job) = refused_job(data) {
            // The same for `befehl` and `lesen`: the agent should read
            // the reason instead of seeing "no answer" until the timeout.
            let c = self.c.clone();
            std::thread::spawn(move || report_refusal(&c, &job, &reason));
        }
    }

    /// A viewer heartbeat: keeps the running viewer, or starts a fresh one.
    fn keep_viewer(&mut self) {
        match &self.viewer {
            Some(z) if z.alive() => z.beat(),
            _ => {
                if let Some(old) = self.viewer.take() {
                    old.stop();
                }
                self.viewer = Some(Viewer::start(&self.c, self.fatal.clone()));
            }
        }
    }

    /// The tap for this pane, started if there is none yet. The `bool` says
    /// whether it is new.
    fn tap_for(&mut self, pane: &str) -> Option<(&mut Tap, bool)> {
        if self.tap.as_ref().is_some_and(|t| t.pane != pane) {
            self.end_tap(&format!("switch to {pane}"));
        }

        let new = self.tap.is_none();

        if new {
            match Tap::start(&self.c, pane, self.fatal.clone()) {
                Ok(tap) => {
                    log(&format!("showing {pane}"));
                    set_relay_pane(Some(pane));
                    self.tap = Some(tap);
                }
                Err(reason) => {
                    log(&reason);
                    return None;
                }
            }
        }

        self.tap.as_mut().map(|t| (t, new))
    }

    /// Ends the tap and waits until its end marker has reached Brain.
    ///
    /// **The waiting is the point.** Brain keeps the live session per DEVICE,
    /// not per pane, and does not enforce "one pane per device" itself. If the
    /// old tap's `ende` arrived only after the new one's first full screen, it
    /// would close that session, and the new one's `geraet_live_begonnen` would
    /// go nowhere, because Brain still saw the session open at that point. A
    /// pane switch costs at most one POST this way, and that is worth it.
    fn end_tap(&mut self, reason: &str) {
        if let Some(tap) = self.tap.take() {
            log(&format!("ending {}: {reason}", tap.pane));
            set_relay_pane(None);

            if let Some(bundler) = tap.stop() {
                let _ = bundler.join();
            }
        }
    }

    /// A tap whose pane ended is cleared away.
    pub(super) fn clean_up(&mut self) {
        if self.tap.as_mut().is_some_and(|t| !t.alive()) {
            self.end_tap("pane or tap ended");
        }
    }

    pub(super) fn end_all(&mut self) {
        if let Some(z) = self.viewer.take() {
            z.stop();
        }

        self.end_tap("relay hangs up");
    }
}

pub(super) struct Tap {
    pane: String,
    child: Child,
    /// Shared with the bundler: after a 409 it requests a full screen itself.
    input: Arc<Mutex<Option<ChildStdin>>>,
    bundler: Option<JoinHandle<()>>,
}

impl Tap {
    fn start(c: &Connection, pane: &str, fatal: Arc<Mutex<Option<String>>>) -> Result<Tap, String> {
        let mut child = Command::new("imkr")
            .args(["tap", pane, "--max", TAP_MAX])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Could not start `imkr tap {pane}`: {e}"))?;

        let output = child.stdout.take().ok_or("imkr tap without output.")?;
        let input = Arc::new(Mutex::new(child.stdin.take()));

        // Reading and sending apart: while a POST runs, one thread keeps
        // reading and imkr does not back up. The other bundles what has
        // gathered by then into one block.
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };

                if let Some(z) = parse_tap_line(&line) {
                    if tx.send(z).is_err() {
                        break;
                    }
                }
            }
        });

        let c = c.clone();
        let p = pane.to_string();
        let e = input.clone();
        let bundler = std::thread::spawn(move || post_blocks(&c, &p, rx, &e, &fatal));

        Ok(Tap {
            pane: pane.to_string(),
            child,
            input,
            bundler: Some(bundler),
        })
    }

    fn write_json(&self, value: &serde_json::Value) {
        if let Ok(mut input) = self.input.lock() {
            if let Some(stdin) = input.as_mut() {
                let _ = writeln!(stdin, "{value}");
                let _ = stdin.flush();
            }
        }
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// SIGTERM to imkr tap; the bundler runs out and sends the end marker.
    fn stop(mut self) -> Option<JoinHandle<()>> {
        if let Ok(mut input) = self.input.lock() {
            input.take();
        }

        if self.alive() {
            terminate(self.child.id());

            let start = Instant::now();
            while self.alive() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(50));
            }

            if self.alive() {
                let _ = self.child.kill();
            }
        }

        let _ = self.child.wait();

        self.bundler.take()
    }
}

/// The bundler thread: takes tap lines and sends them to Brain as blocks.
pub(super) fn post_blocks(
    c: &Connection,
    pane: &str,
    rx: mpsc::Receiver<TapLine>,
    input: &Arc<Mutex<Option<ChildStdin>>>,
    fatal: &Arc<Mutex<Option<String>>>,
) {
    let mut b = Bundler::new(pane);

    while !b.finished {
        for block in b.take_lines(next_lines(&rx)) {
            match post_block(c, pane, &mut b, &block, fatal) {
                BlockOutcome::Delivered => {}
                BlockOutcome::StartOver => {
                    request_full_screen(input);
                    break;
                }
                BlockOutcome::HangUp => return,
            }
        }
    }
}

/// The next batch from the tap: one line waited for, then whatever else is
/// already there, at most 256 in all.
fn next_lines(rx: &mpsc::Receiver<TapLine>) -> Vec<TapLine> {
    match rx.recv() {
        Ok(first) => std::iter::once(first)
            .chain(rx.try_iter().take(255))
            .collect(),
        Err(_) => {
            // imkr is gone without saying `exit` (SIGTERM). The browser
            // should still know that this is the end.
            vec![TapLine::Exit]
        }
    }
}

/// Asks the tap for a full screen, so the browser can start over.
fn request_full_screen(input: &Arc<Mutex<Option<ChildStdin>>>) {
    if let Ok(mut e) = input.lock() {
        if let Some(stdin) = e.as_mut() {
            let _ = writeln!(stdin, "{}", serde_json::json!({ "screen": true }));
            let _ = stdin.flush();
        }
    }
}

/// What one block left behind.
enum BlockOutcome {
    /// Brain has it; on with the next.
    Delivered,
    /// Lost or refused: drop the rest of the batch and ask for a full screen.
    StartOver,
    /// Brain refuses for good; the main loop hangs up.
    HangUp,
}

/// Sends one block and books the answer in the bundler.
fn post_block(
    c: &Connection,
    pane: &str,
    b: &mut Bundler,
    block: &Block,
    fatal: &Arc<Mutex<Option<String>>>,
) -> BlockOutcome {
    // The bolt before the network: Brain would say 422, Reverb nothing
    // at all. It also shrinks: otherwise the same full screen would come
    // again just as heavy, and the relay would go in circles.
    if block.json.len() > b.limit {
        log(&format!(
            "ERROR: block of {} bytes not sent, bundling smaller.",
            block.json.len()
        ));
        b.shrink(b.limit as u64, block.json.len() as u64);
        b.not_accepted(block);
        b.lost(block.json.len() as u64);
        return BlockOutcome::StartOver;
    }

    match request(c, "POST", "geraete/ausgabe", Some(&block.json)) {
        Ok(_) => {
            b.delivered(block);
            BlockOutcome::Delivered
        }
        Err(HttpError::Gone) => {
            log(&format!(
                "{pane}: Brain ended the tap (409), starting over with a full frame."
            ));
            b.restart();
            BlockOutcome::StartOver
        }
        Err(HttpError::Forbidden(reason)) => {
            if let Ok(mut g) = fatal.lock() {
                *g = Some(format!(
                    "AI Brain refuses the output: {reason} — hanging up, no retry."
                ));
            }
            BlockOutcome::HangUp
        }
        Err(HttpError::TooLarge {
            reason,
            limit,
            weight,
        }) => {
            // With correct chunking this must not happen, so it is a
            // protocol error. It is handled anyway: drop the block,
            // bundle smaller, new full screen.
            log(&format!("ERROR: block refused — {reason}"));

            if let (Some(limit), Some(weight)) = (limit, weight) {
                b.shrink(limit, weight);
            }

            b.not_accepted(block);
            b.lost(block.json.len() as u64);
            BlockOutcome::StartOver
        }
        Err(HttpError::Other(reason) | HttpError::NotFound(reason)) => {
            // Whether Brain still got the block is unknown. So not the
            // same seq again but a fresh start: whatever comes before
            // the next full screen is outdated anyway.
            log(&format!("{pane}: output not delivered — {reason}"));
            b.lost(block.json.len() as u64);
            BlockOutcome::StartOver
        }
    }
}
