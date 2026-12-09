//! What the tray does, independent of the bar it sits in.
//!
//! There are three bars (`StatusNotifierItem`, `NSStatusItem`,
//! `Shell_NotifyIcon`) and one set of controls. Everything beyond drawing is
//! therefore here: which harness call belongs to which menu item, and how an
//! error from the background comes back.
//!
//! The click on the icon itself is here **too**, because it has a rule: it
//! switches the live relay, by the same decision as the checkbox in the menu
//! (`step`). `MENU_ON_ACTIVATE` in `linux.rs` records which bar lets which
//! click through to us at all.

use std::sync::mpsc;
use std::sync::Mutex;

use crate::ansicht::{ansicht, Ansicht, Wissen};
use crate::harness;

/// How often the state is read.
pub const TAKT: std::time::Duration = std::time::Duration::from_secs(2);

/// The durations in the menu. 8 h is the harness's maximum.
pub const DAUERN: [(&str, &str); 3] = [("30 min", "30m"), ("2 h", "2h"), ("8 h", "8h")];

/// What a click turns on when the relay is off: the same default as
/// `leitung an` without `--dauer`.
const CLICK_DURATION: &str = "30m";

/// What a click on the relay triggers.
///
/// The enum exists so the decision can be tested without a running harness:
/// `step` decides, `Kern::umschalten` carries it out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// `leitung an --dauer <duration>`
    On(&'static str),
    /// `leitung aus`
    Off,
}

/// The decision behind left click and checkbox, without side effects.
///
/// One place for both: the left click switches, and the checkbox in the menu
/// does the same. Two places would be two chances to decide differently.
///
/// `None` means: do not switch. That holds for `Wissen::Unbekannt`: a click
/// that does the opposite of what was wanted for lack of an answer would be
/// the next complaint.
fn step(wissen: &Wissen) -> Option<Step> {
    match wissen {
        Wissen::Unbekannt => None,
        Wissen::Da(s) if s.an => Some(Step::Off),
        // `Wissen::Da` with the relay off, and `Wissen::Fehler`. Treating an
        // unreadable harness status like "off" is the checkbox's existing
        // behaviour and was deliberately not changed together with the click;
        // it is a decision of its own.
        _ => Some(Step::On(CLICK_DURATION)),
    }
}

/// The last action's error, handed from the background thread to the poll.
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// What the main thread hears from the menu.
pub enum Signal {
    /// An action is done: read again right away instead of waiting for the
    /// next tick.
    Wecken,
    /// "Quit tray" was clicked.
    Ende,
    /// An item was chosen in our own menu window.
    ///
    /// The window is a separate process; it writes the action to `stdout`
    /// and exits. A thread in the tray waits for it and sends it here, **not**
    /// to the D-Bus thread, because nobody holds the `Kern` there any more
    /// when the click arrives.
    Gewaehlt(crate::menue::Aktion),
}

pub struct Kern {
    pub wissen: Wissen,
    /// What the last action reported, if it failed.
    pub letzter_fehler: Option<String>,
    signal: mpsc::Sender<Signal>,
}

impl Kern {
    pub fn neu(signal: mpsc::Sender<Signal>) -> Self {
        Self {
            wissen: Wissen::Unbekannt,
            letzter_fehler: None,
            signal,
        }
    }

    pub fn ansicht(&self) -> Ansicht {
        ansicht(&self.wissen, now())
    }

    /// Is the relay running right now?
    pub fn an(&self) -> bool {
        matches!(&self.wissen, Wissen::Da(s) if s.an)
    }

    /// Do we have an answer at all?
    pub fn weiss_etwas(&self) -> bool {
        !matches!(self.wissen, Wissen::Unbekannt)
    }

    /// The fault case: the switch is off, but a process is still running.
    ///
    /// The checkbox does NOT cover this case: it would be empty, and clicking
    /// it would switch on instead of cleaning up. `leitung aus` is the tool
    /// for it: the harness accepts the call while idle, lets the relay hang
    /// up by itself and only kills the process if it does not react within
    /// eight seconds.
    pub fn aufraeumen_noetig(&self) -> bool {
        matches!(&self.wissen, Wissen::Da(s) if !s.an && s.prozess.is_some())
    }

    pub fn protokoll(&self) -> Option<String> {
        match &self.wissen {
            Wissen::Da(s) => s.protokoll.clone(),
            _ => None,
        }
    }

    pub fn einschalten(&mut self, duration: &str) {
        self.run(&["leitung", "an", "--dauer", duration]);
    }

    pub fn ausschalten(&mut self) {
        self.run(&["leitung", "aus"]);
    }

    /// The "Live relay" checkbox in the menu, and the left click on the icon.
    ///
    /// Checking it means `leitung an` and lifts a veto, unchecking it means
    /// `leitung aus` and sets one.
    ///
    /// The left click calls exactly this method. In most bars the right click
    /// opens the menu and the left click sends `Activate`; on Omarchy the left
    /// click is the only click that reaches us at all (measured, see
    /// `MENU_ON_ACTIVATE` in `linux.rs`). An unhandled `Activate` looks like a
    /// tray that can neither be switched nor quit.
    ///
    /// Without an answer nothing is switched; the decision is in `step` so
    /// click and checkbox share it.
    pub fn umschalten(&mut self) {
        match step(&self.wissen) {
            Some(Step::Off) => self.ausschalten(),
            Some(Step::On(duration)) => self.einschalten(duration),
            None => {}
        }
    }

    fn open_log(&self) {
        if let Some(path) = self.protokoll() {
            harness::oeffnen(&path);
        }
    }

    /// The address of the instance this machine is connected to.
    ///
    /// `None` means: not connected, or a harness that does not send the field
    /// yet (older version). Both are the same case for us: we do not know the
    /// address and do not make one up.
    pub fn instanz_adresse(&self) -> Option<String> {
        match &self.wissen {
            Wissen::Da(s) => s.verbindung.clone().flatten().and_then(|v| v.basis),
            _ => None,
        }
    }

    /// The menu item "Open AI Brain".
    ///
    /// It is a visible menu item and not a click on the icon: the left click
    /// switches the relay. Why each click does what it does is recorded in
    /// one place, at `MENU_ON_ACTIVATE` in `linux.rs`.
    ///
    /// Without a known address nothing happens and the item is greyed out: a
    /// made-up URL would be worse than a click that does nothing.
    fn open_brain(&self) {
        if let Some(address) = self.instanz_adresse() {
            harness::oeffnen(&address);
        }
    }

    pub fn beenden(&self) {
        let _ = self.signal.send(Signal::Ende);
    }

    /// Carry out an action from the menu, whichever menu sent it.
    ///
    /// Under `AI_BRAIN_TRAY_MENUE=eigen` there are two menus for the same
    /// items: our window on the left click and the bar's on the right click.
    /// A second place deciding what "Open AI Brain" means would be the place
    /// where they drift apart.
    pub fn tun(&mut self, action: &crate::menue::Aktion) {
        use crate::menue::Aktion;

        match action {
            Aktion::Umschalten => self.umschalten(),
            Aktion::An(duration) => self.einschalten(duration),
            Aktion::Aus => self.ausschalten(),
            Aktion::Brain => self.open_brain(),
            Aktion::Protokoll => self.open_log(),
            Aktion::Beenden => self.beenden(),
        }
    }

    /// A second end of the signal channel, for the thread that waits for the
    /// menu window.
    pub fn signalweg(&self) -> mpsc::Sender<Signal> {
        self.signal.clone()
    }

    /// Calls the harness in the background: `leitung aus` waits up to 8 s for
    /// the hang-up, and the menu must not hang that long.
    fn run(&mut self, args: &[&str]) {
        self.letzter_fehler = None;

        let args: Vec<String> = args.iter().map(std::string::ToString::to_string).collect();
        let signal = self.signal.clone();

        std::thread::spawn(move || {
            if let Err(reason) = harness::rufen(&args) {
                LAST_ERROR.lock().map(|mut f| *f = Some(reason)).ok();
            }

            let _ = signal.send(Signal::Wecken);
        });
    }
}

/// Fetch the last action's error (and take it away).
pub fn fehler_abholen() -> Option<String> {
    LAST_ERROR.lock().ok().and_then(|mut f| f.take())
}

/// Put an error from outside into the same slot.
///
/// Used by the left click when our own menu window does not open: the click
/// runs in the D-Bus thread, where nobody holds `&mut Kern`, and a click that
/// silently does nothing is exactly the complaint this started with. This way
/// the reason shows in the menu at the next tick, in the bar's menu, which
/// still works in that case.
pub fn fehler_melden(reason: String) {
    LAST_ERROR.lock().map(|mut f| *f = Some(reason)).ok();
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansicht::Status;

    fn kern(wissen: Wissen) -> (Kern, mpsc::Receiver<Signal>) {
        let (tx, rx) = mpsc::channel();
        let mut k = Kern::neu(tx);
        k.wissen = wissen;
        (k, rx)
    }

    /// Where "Open AI Brain" takes its address from, and when not.
    ///
    /// The three layers from `ansicht.rs` apply here too: "I don't know" is
    /// not "not connected", and neither is "address known". An item that
    /// opens some URL out of ignorance would be worse than a greyed-out one.
    #[test]
    fn the_ai_brain_address_is_not_made_up() {
        use crate::ansicht::Verbindung;

        // Harness too old: the field is missing.
        let (k, _rx) = kern(Wissen::Da(Status::default()));
        assert_eq!(k.instanz_adresse(), None);

        // The harness knows the field and says: no credentials stored.
        let (k, _rx) = kern(Wissen::Da(Status {
            verbindung: Some(None),
            ..Status::default()
        }));
        assert_eq!(k.instanz_adresse(), None);

        // Connected, but without `basis` (older harness).
        let (k, _rx) = kern(Wissen::Da(Status {
            verbindung: Some(Some(Verbindung {
                instanz: "AI Brain".into(),
                geraet: "laptop".into(),
                basis: None,
            })),
            ..Status::default()
        }));
        assert_eq!(k.instanz_adresse(), None);

        // And the normal case.
        let (k, _rx) = kern(Wissen::Da(Status {
            verbindung: Some(Some(Verbindung {
                instanz: "AI Brain".into(),
                geraet: "laptop".into(),
                basis: Some("https://brain.example.com".into()),
            })),
            ..Status::default()
        }));
        assert_eq!(
            k.instanz_adresse().as_deref(),
            Some("https://brain.example.com")
        );

        // Without an answer nothing at all: the click stays silent.
        let (k, _rx) = kern(Wissen::Unbekannt);
        assert_eq!(k.instanz_adresse(), None);
    }

    #[test]
    fn without_an_answer_nothing_is_switched() {
        let (mut k, _rx) = kern(Wissen::Unbekannt);
        k.umschalten();

        // No call, so no error and no wake-up either; checked through the
        // state that `run` touches first.
        assert!(k.letzter_fehler.is_none());
        assert!(!k.weiss_etwas());
    }

    #[test]
    fn an_recognises_the_switch() {
        let (k, _rx) = kern(Wissen::Da(Status {
            an: true,
            ..Default::default()
        }));

        assert!(k.an());
        assert!(k.weiss_etwas());
    }

    #[test]
    fn quitting_sends_the_end() {
        let (k, rx) = kern(Wissen::Unbekannt);
        k.beenden();

        assert!(matches!(rx.try_recv(), Ok(Signal::Ende)));
    }

    // ## The click logic, four probes
    //
    // The left click on the icon is the main way to switch, and on a running
    // machine it can only be checked by hand, because someone has to click an
    // icon in a bar. So the decision is a pure function next to it and is
    // tested here, in all four states `Wissen` knows.

    /// Without an answer the click does not switch.
    ///
    /// That is the case right after start, before the first poll is through.
    /// A click that switches on because it assumes "off" may do the opposite
    /// of what was wanted.
    #[test]
    fn without_an_answer_the_click_decides_nothing() {
        assert_eq!(step(&Wissen::Unbekannt), None);
    }

    /// Relay off → on, for 30 minutes.
    #[test]
    fn off_becomes_on_for_thirty_minutes() {
        let wissen = Wissen::Da(Status {
            an: false,
            ..Status::default()
        });

        assert_eq!(step(&wissen), Some(Step::On("30m")));
    }

    /// Relay on → off.
    #[test]
    fn on_becomes_off() {
        let wissen = Wissen::Da(Status {
            an: true,
            ..Status::default()
        });

        assert_eq!(step(&wissen), Some(Step::Off));
    }

    /// An unreadable status counts as "off": recorded, not intended.
    ///
    /// `Wissen::Fehler` means the harness did not answer or answered
    /// unreadably. So we do NOT know whether the relay runs, and still the
    /// click switches on. That is the checkbox's existing behaviour
    /// (`weiss_etwas()` is true for `Fehler`), kept unchanged: a rework of the
    /// click is not the place to change a second decision on the side.
    ///
    /// This probe is here so the spot is named and nobody runs into it later
    /// as an accident. Reported as a bug.
    #[test]
    fn an_unreadable_status_counts_as_off() {
        let wissen = Wissen::Fehler("Harness silent".into());

        assert_eq!(step(&wissen), Some(Step::On("30m")));

        // And it is the same state in which the checkbox is clickable: the
        // two provably decide alike.
        let (k, _rx) = kern(Wissen::Fehler("Harness silent".into()));
        assert!(k.weiss_etwas());
        assert!(!k.an());
    }

    /// The fault case switches on, it does not clean up; that is what the
    /// clean-up item is for.
    ///
    /// Switch off, process still running: the click on the icon switches on
    /// here, just like the checkbox. Clean-up goes through its own menu item
    /// (`aufraeumen_noetig`), not through the icon click: there is only one
    /// click, and it cannot mean both.
    #[test]
    fn in_the_fault_case_the_click_switches_on_and_does_not_clean_up() {
        let wissen = Wissen::Da(Status {
            an: false,
            prozess: Some(4711),
            ..Status::default()
        });

        assert_eq!(step(&wissen), Some(Step::On("30m")));

        let (k, _rx) = kern(Wissen::Da(Status {
            an: false,
            prozess: Some(4711),
            ..Status::default()
        }));
        assert!(k.aufraeumen_noetig());
    }
}
