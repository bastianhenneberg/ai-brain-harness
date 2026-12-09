//! Der Tray zum AI-Brain-Harness (Companion).
//!
//! **Er zeigt an und schaltet, mehr nicht.** Alles, was eine Regel hat —
//! Höchstdauer, Ablauf, Auflegen —, bleibt im Harness. Der Tray ruft dafür
//! `ai-brain-harness leitung status --json`, `leitung an --dauer …` und
//! `leitung aus`; so gibt es jede Regel genau einmal.
//!
//! **Warum ein eigenes Binary.** Ein Tray braucht eine Desktop-Sitzung, der
//! Harness nicht (auf dem Agenten-Rechner läuft er ohne Bildschirm). Ein
//! Absturz hier darf keine Leitung kappen, und GUI-Abhängigkeiten gehören
//! nicht in jede headless Installation.
//!
//! ## Ein Programm, drei Leisten (Stand 27.10.2026)
//!
//! Bis zum 27.10.2026 gab es den Tray nur für Linux, und in der Begründung
//! stand: ksni spricht `StatusNotifierItem` über D-Bus, das gibt es unter macOS
//! und Windows nicht — ein Tray dort wäre ein **eigenes Programm**. Richtig
//! war daran die Technik, falsch die Folgerung. Ein eigenes Programm wäre
//! eine zweite Bedienung, die auseinanderläuft: andere Beschriftungen, andere
//! Farben, ein Fehler zweimal zu beheben.
//!
//! Deshalb drei Leisten in einem Programm:
//!
//! | | Leiste | Kiste |
//! |---|---|---|
//! | Linux | `StatusNotifierItem` (D-Bus) | `ksni` |
//! | macOS | `NSStatusItem` | `tray-icon` + `winit` |
//! | Windows | `Shell_NotifyIcon` | `tray-icon` + `winit` |
//!
//! Was angezeigt wird (`ansicht`), was ein Klick tut (`kern`), wie das
//! Symbol aussieht (`symbol`) und wie der Harness gefunden wird
//! (`harness`) ist für alle drei dasselbe und ohne Plattformbezug — also
//! überall testbar. Nur das Anbinden an die Leiste ist je Plattform eigen.
//!
//! **Linux-Verhalten bleibt, wie es war**: dieselbe Kiste, dieselben Aufrufe,
//! derselbe Autostart-Ort.
//!
//! Gedacht für Arbeitsrechner. Auf dem Agenten-Rechner wird er nicht
//! eingerichtet: dort sitzt niemand, der ein Menü anklickt.

mod ansicht;
mod autostart;
mod harness;
mod kern;
mod menue;
mod symbol;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod popup;
#[cfg(target_os = "linux")]
use linux as leiste;

#[cfg(any(target_os = "macos", windows))]
mod fremd;
#[cfg(any(target_os = "macos", windows))]
use fremd as leiste;

const HILFE: &str = "\
ai-brain-tray — shows the connection and the live relay of the AI Brain Harness
in the bar and switches the relay.

Usage:
  ai-brain-tray               start the tray
  ai-brain-tray --pruefen     only check whether there is a bar here
  ai-brain-tray --autostart   start at login
  ai-brain-tray --kein-autostart
                              do not start at login any more

Controls:
  Left click    turns the live relay on (30 min) or off
  Right click   opens the menu
  In the menu   checkbox \u{201c}Live relay\u{201d}, durations, open AI Brain, open log,
                quit

The bar shows the menu. Under Omarchy (quickshell) a second right click does
not close it again — a click next to it does. That is the bar's doing:
StatusNotifierItem has no way to tell it \u{201c}close my menu\u{201d}, and quickshell
does not call ContextMenu.

AI_BRAIN_TRAY_MENUE sets the controls by hand:
  schalter   default, see above
  eigen      left click shows our own menu window (open/close, Esc, click
             next to it); needs Wayland with wlr-layer-shell. Right click
             still shows the bar's menu — so two menus.
  leiste     left click opens the bar's menu, nothing is switched

The icon: grey not connected, blue connected, green relay running,
yellow on its way, red failing. Filled means relay on, hollow means off.

The harness is looked for next to this program, in ~/.local/bin and in PATH,
or at AI_BRAIN_HARNESS if set.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let ergebnis = match args.first().map(String::as_str) {
        None => leiste::starten(),
        Some("--pruefen") => leiste::pruefen(),
        Some("--autostart") => autostart::ein(),
        Some("--kein-autostart") => autostart::aus(),

        // Nicht in der Hilfe: Diesen Aufruf macht der Tray an sich selbst,
        // wenn der Linksklick unser Menüfenster öffnet
        // (`AI_BRAIN_TRAY_MENUE=eigen`, bis v0.6.0 die Vorgabe). Dass er aber
        // **aufrufbar** ist, ist kein Zufall — so lässt sich das Fenster ohne
        // Leiste und ohne Maus prüfen:
        //
        //   ai-brain-tray --menue < menue.json
        //
        // Die Liste auf stdin ist dieselbe wie im Tray (`menue::Eintrag`),
        // auf stdout kommt die gewählte Aktion. Siehe `popup`.
        #[cfg(target_os = "linux")]
        Some("--menue") => popup::als_prozess(),

        // Auch nicht in der Hilfe, und auch kein Zufall: Dieser Aufruf malt
        // die Menuekarte in eine Bilddatei, ohne Compositor und ohne Leiste.
        //
        //   ai-brain-tray --menue-bild /tmp/menue.ppm < menue.json
        //
        // Gebraucht, weil „sieht es aus wie Omarchys Menue?" eine Frage an
        // ein BILD ist und sonst niemand sie beantworten kann: Auf einem
        // Agenten-Rechner haengt `grim` (Screencopy ist dort gesperrt), auf
        // einem CI-Laeufer gibt es gar keine Sitzung. Hier kommt genau der
        // Puffer heraus, den das Fenster zeigt — dieselbe Rechnung, dieselben
        // Themefarben, dieselbe Schrift.
        //
        // PPM (P6), weil es ohne eine einzige weitere Kiste zu schreiben ist;
        // `magick bild.ppm bild.png` macht daraus, was ein Mensch ansieht.
        #[cfg(target_os = "linux")]
        Some("--menue-bild") => popup::als_bild(args.get(1).map(String::as_str)),
        Some("--help" | "-h") => {
            print!("{HILFE}");
            Ok(())
        }
        Some(anders) => Err(format!("Unknown: {anders}\n\n{HILFE}")),
    };

    if let Err(grund) = ergebnis {
        eprintln!("{grund}");
        std::process::exit(1);
    }
}
