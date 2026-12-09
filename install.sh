#!/bin/sh
# AI Brain Harness — installation
#
#   curl -fsSL https://raw.githubusercontent.com/bastianhenneberg/ai-brain-harness/main/install.sh | sh
#
# Puts the program into ~/.local/bin and makes sure that directory is in the
# PATH of zsh and bash. Existing entries are recognised, so running it again
# adds nothing twice.
#
# POSIX sh on purpose: the script runs before anything is known about the
# user's shell.
#
# The recommended way is through your own instance
# (`curl -fsSL https://your-brain-domain.example/install.sh | sh`): there the
# address is already part of the command. This script is the way without an
# instance.

set -eu

REPO="bastianhenneberg/ai-brain-harness"
REPO_URL="https://github.com/${REPO}.git"
BIN_NAME="ai-brain-harness"
# The command used to be called `ai-brain-cli`. MCP entries, `brain`, scripts
# and the imkr plugin depend on that name, so it stays as a link until every
# machine has moved over.
OLD_NAME="ai-brain-cli"
TRAY_NAME="ai-brain-tray"
INSTALL_DIR="${AI_BRAIN_COMPANION_BIN_DIR:-$HOME/.local/bin}"
MARKER="# ai-brain-harness: ~/.local/bin in the PATH"
# Earlier versions wrote this marker; a shell config that has it is done.
OLD_MARKER="# ai-brain-harness: ~/.local/bin in den PATH"

say() { printf '%s\n' "$*"; }
warn() { printf '%s\n' "$*" >&2; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

need() {
    command -v "$1" >/dev/null 2>&1 || die "$2"
}

# One trap, set once. Two traps in two functions overwrite each other, and
# whoever stops before their `trap` leaves their files behind. The variables
# are read only when cleaning up, so anyone may set them.
work=""
release_json=""

clean_up() {
    [ -n "$work" ] && rm -rf "$work"
    [ -n "$release_json" ] && rm -f "$release_json"
    return 0
}

trap clean_up EXIT INT TERM

# --------------------------------------------------------------- release ----

# Which built program fits this machine?
detect_target() {
    system="$(uname -s)"
    arch="$(uname -m)"

    case "$system/$arch" in
        Linux/x86_64)          echo "x86_64-unknown-linux-gnu" ;;
        # The Raspberry Pi. `arm64` is listed too because not every kernel
        # reports `aarch64`: the same program, two spellings. A 32-bit ARM
        # (`armv7l`, `armhf`) is NOT meant and falls into the source branch
        # on purpose.
        Linux/aarch64|Linux/arm64)   echo "aarch64-unknown-linux-gnu" ;;
        Darwin/arm64|Darwin/aarch64) echo "aarch64-apple-darwin" ;;
        Darwin/x86_64)         echo "x86_64-apple-darwin" ;;
        *)                     echo "" ;;
    esac
}

# The address of a file in the latest release, or nothing.
#
# The release is fetched ONCE and kept: the tray asks again for its own file
# afterwards, and the GitHub API counts unauthenticated requests (60 an hour).
load_release() {
    [ -n "$release_json" ] && return 0
    command -v curl >/dev/null 2>&1 || return 1

    release_json="$(mktemp)"

    if ! curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
            -o "$release_json" 2>/dev/null; then
        rm -f "$release_json"
        release_json=""
        return 1
    fi

    return 0
}

release_url() {
    file="$1"

    load_release || return 1

    url="$(grep -o "https://[^\"]*/${file}" "$release_json" | head -1)"

    [ -n "$url" ] || return 1
    printf '%s\n' "$url"
}

# Tries to fetch the built program from the latest release.
#
# If that works, the user needs no Rust installation and saves half a minute
# of building. If it does not (no release, unknown platform, no network), the
# script falls back to the source instead of giving up.
download_release() {
    target="$(detect_target)"

    [ -n "$target" ] || return 1
    command -v curl >/dev/null 2>&1 || return 1

    say "Looking for a built program for $target …"

    # Both names, newest first: older releases still carry
    # `ai-brain-cli-<target>`. Looking only for the new name would miss a
    # file that is there.
    url="$(release_url "${BIN_NAME}-${target}" || release_url "${OLD_NAME}-${target}")" || return 1

    [ -n "$url" ] || return 1

    work="$(mktemp -d)"

    curl -fsSL "$url" -o "$work/$BIN_NAME" || return 1

    mkdir -p "$INSTALL_DIR"
    install -m 755 "$work/$BIN_NAME" "$INSTALL_DIR/$BIN_NAME"

    say "Took the built program, nothing to build."
    return 0
}

# ----------------------------------------------------------------- build ----

build_from_source() {
    need git "git is needed but not installed."
    need cargo "Rust (cargo) is needed. Install it with:
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
Then open a new shell and run this script again."

    # Clean up on abort as well, or clones pile up in the temporary
    # directory, each a few hundred megabytes after building. The trap above
    # does that.
    work="$(mktemp -d)"

    say "Fetching the source …"
    git clone --depth 1 --quiet "$REPO_URL" "$work/src"

    say "Building (about half a minute the first time) …"
    ( cd "$work/src" && cargo build --release --quiet )

    mkdir -p "$INSTALL_DIR"
    install -m 755 "$work/src/target/release/$BIN_NAME" "$INSTALL_DIR/$BIN_NAME"

    # The source is already here, so building the tray from it only costs the
    # build time. It is built only if it is offered, though.
    source_dir="$work/src"
}

# ------------------------------------------------------------------ tray ----

# `ai-brain-tray` shows the live relay in the bar and switches it. It needs a
# desktop session; the harness does not. So it is not installed along with
# it but offered, and only where it can show something.
#
#   AI_BRAIN_TRAY=0   never offer it
#   AI_BRAIN_TRAY=1   offer it, even if the detection below gets it wrong

# A machine nobody sits in front of gets no tray, e.g. the one that runs AI
# Brain itself and the agents. It can still HAVE a desktop session, so the
# check below does not catch it. Hence a lock of its own: a marker file
# created there once. The host name cannot tell: it is the same on many
# machines (e.g. `omarchy`), and a check on it would lock out other people's
# laptops too.
#
#   touch ~/.config/ai-brain-cli/kein-tray
marked_headless() {
    [ -e "${XDG_CONFIG_HOME:-$HOME/.config}/ai-brain-cli/kein-tray" ]
}

# Is there a bar here that takes an icon?
#
# The question differs per platform and has to be answered per platform:
#
#   Linux   an org.kde.StatusNotifierWatcher on the session bus
#   macOS   a window session (launchctl managername says Aqua)
#   other   no
has_tray_session() {
    case "$(uname -s)" in
        Linux)  has_tray_linux ;;
        Darwin) has_tray_macos ;;
        *)      return 1 ;;
    esac
}

# macOS always has a menu bar, as long as you sit in a window session. Over
# SSH or from a service `launchctl managername` says `Background` or
# `StandardIO`, and there would be nothing an NSStatusItem could hang on.
#
# That is less precise than the watcher on Linux: it says "there is a
# session", not "something here takes icons". macOS offers no more. In
# exchange the silent case the watcher catches (the tray starts but stays
# invisible) does not happen there: the menu bar is part of the system, not a
# program that can be missing.
has_tray_macos() {
    command -v launchctl >/dev/null 2>&1 || return 1
    [ "$(launchctl managername 2>/dev/null)" = "Aqua" ]
}

# A desktop session WITH a bar that serves StatusNotifierItem.
#
# Both must hold. Without a session bus the tray finds nobody; without a
# watcher it starts and stays invisible, the worse case, because nothing
# points to it.
has_tray_linux() {
    [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ] || return 1

    if command -v busctl >/dev/null 2>&1; then
        if busctl --user list 2>/dev/null | grep -q 'org.kde.StatusNotifierWatcher'; then
            return 0
        fi
        return 1
    fi

    if command -v gdbus >/dev/null 2>&1; then
        if gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
                -m org.freedesktop.DBus.ListNames 2>/dev/null \
                | grep -q 'org.kde.StatusNotifierWatcher'; then
            return 0
        fi
        return 1
    fi

    if command -v dbus-send >/dev/null 2>&1; then
        if dbus-send --session --print-reply --dest=org.freedesktop.DBus \
                /org/freedesktop/DBus org.freedesktop.DBus.ListNames 2>/dev/null \
                | grep -q 'org.kde.StatusNotifierWatcher'; then
            return 0
        fi
        return 1
    fi

    # No tool to ask with. Then do not guess: a tray that stays invisible is
    # worse than none.
    return 1
}

# Does the tray belong here at all?
tray_wanted() {
    if [ "${AI_BRAIN_TRAY:-}" = "0" ]; then
        return 1
    fi

    if [ "${AI_BRAIN_TRAY:-}" = "1" ]; then
        return 0
    fi

    # The tray serves both kinds of bar from ONE program (ksni on Linux,
    # tray-icon on macOS and Windows), and it ships unsigned with an honest
    # notice, see `tray_signature_notice`.
    #
    # Windows still drops out here: this script is POSIX sh, there
    # `install.ps1` runs.
    case "$(uname -s)" in
        Linux|Darwin) : ;;
        *)            return 1 ;;
    esac

    if marked_headless; then
        say "No tray: ~/.config/ai-brain-cli/kein-tray is set, nobody sits in front of this screen."
        return 1
    fi

    if ! has_tray_session; then
        say "No desktop session with a StatusNotifier found, no tray."
        say "Later:  AI_BRAIN_TRAY=1 sh install.sh"
        return 1
    fi

    return 0
}

fetch_tray() {
    target="$(detect_target)"

    if [ -n "$target" ] && command -v curl >/dev/null 2>&1; then
        url="$(release_url "${TRAY_NAME}-${target}" || true)"

        if [ -n "${url:-}" ]; then
            tray_work="$(mktemp -d)"

            if curl -fsSL "$url" -o "$tray_work/$TRAY_NAME"; then
                mkdir -p "$INSTALL_DIR"
                install -m 755 "$tray_work/$TRAY_NAME" "$INSTALL_DIR/$TRAY_NAME"
                rm -rf "$tray_work"
                return 0
            fi

            rm -rf "$tray_work"
        fi
    fi

    # No release, but the source is still here from building.
    if [ -n "${source_dir:-}" ] && [ -d "$source_dir" ]; then
        say "Building the tray from source …"
        ( cd "$source_dir" && cargo build --release --quiet -p "$TRAY_NAME" )
        install -m 755 "$source_dir/target/release/$TRAY_NAME" "$INSTALL_DIR/$TRAY_NAME"
        return 0
    fi

    return 1
}

# What the user has to know about the missing signature, before it surprises
# them.
#
# The tray is not signed (shipped now, signing prepared in the workflow).
# That is no reason to worry, but a reason to say so: a warning that comes
# unexpected looks like a broken program, one that was announced is a
# footnote.
#
# On macOS the common case is explicitly NOT affected: `curl` sets no
# `com.apple.quarantine`, so the program starts without asking. Gatekeeper
# only speaks up when the file does carry the attribute, e.g. because it was
# downloaded in a browser or unpacked from an archive. That difference has to
# be said, or one looks for the fault in the wrong place.
tray_signature_notice() {
    [ "$(uname -s)" = "Darwin" ] || return 0

    say ""
    say "Note: the tray is not signed (no Apple certificate yet)."
    say "The way it arrives here, by curl, it still starts without asking:"
    say "curl sets no quarantine attribute."
    say "Should Gatekeeper speak up anyway (\"cannot be opened because the"
    say "developer cannot be verified\"), one of these helps:"
    say "  xattr -d com.apple.quarantine $INSTALL_DIR/$TRAY_NAME"
    say "  or: System Settings → Privacy & Security → \"Open Anyway\""
}

# Does the installed program know the setup assistant?
#
# A probe instead of a version check: comparing a number means keeping two
# places in step. What the program can do, it says itself. The same pattern
# as for the relay service further down.
#
# If it knows it, the assistant takes over both questions (tray autostart,
# relay service) and also connects and syncs. If not (a machine that keeps an
# older version), everything stays as before.
has_assistant() {
    "$INSTALL_DIR/$BIN_NAME" einrichten --help 2>/dev/null \
        | grep -qE "ai-brain-harness (einrichten|setup)"
}

offer_tray() {
    tray_wanted || return 0

    say ""
    say "This session can show a tray, fetching $TRAY_NAME …"

    if ! fetch_tray; then
        say "No tray available (no release, no source)."
        say "By hand:  cargo install --git https://github.com/${REPO} $TRAY_NAME"
        return 0
    fi

    say "Tray installed: $INSTALL_DIR/$TRAY_NAME"

    tray_signature_notice

    # If the program knows the assistant, IT asks about the autostart, in the
    # same row as about the relay service. Two questions from one source
    # instead of from two.
    if has_assistant; then
        say ""
        say "The assistant takes care of autostart and setup in a moment."
        return 0
    fi

    # "Only on request" means: a human says yes.
    #
    # This script runs through `curl | sh`, so standard input is the pipe
    # WITH THE SCRIPT IN IT, not the keyboard. A `read` would eat into the
    # script. So the question goes through /dev/tty.
    #
    # Without a terminal (cron, provisioning, container) nothing is asked and
    # nothing set up: autostart is something someone has to want.
    if ! (exec 3< /dev/tty) 2>/dev/null; then
        say ""
        say "No terminal to ask, autostart not set up."
        say "Later by hand:  $TRAY_NAME --autostart"
        return 0
    fi

    printf 'Start the tray automatically at login? [y/N] ' > /dev/tty
    answer=""
    read -r answer < /dev/tty || answer=""

    case "$answer" in
        j|J|ja|Ja|JA|y|Y|yes|Yes)
            # Where the autostart goes, the program says itself: on Linux
            # ~/.config/autostart, on macOS a LaunchAgent. This line would
            # otherwise claim something wrong on a Mac.
            if "$INSTALL_DIR/$TRAY_NAME" --autostart; then
                :
            else
                say "Could not set up the autostart."
            fi
            ;;
        *)
            say "No autostart. Later:  $TRAY_NAME --autostart"
            ;;
    esac

    say "Start it now:  $TRAY_NAME &"
}

# ----------------------------------------------------------------- relay ----

# Keep the relay up at login: ask ONCE, then never again.
#
# Without the service, every login needed `ai-brain-harness leitung an`
# before a channel agent could reach the machine. That is a second switch
# next to the checkbox in AI Brain, in another place, by another person, at
# another time. The service removes it: it switches the relay on itself as
# long as a channel has granted access to this machine.
#
# It is still asked, for the same reason as the tray: what starts unasked on
# one machine has no business on another. A question DURING the installation
# is no step AFTER it, so "install the harness = everything runs" still
# holds.
#
# Without a terminal (cron, provisioning, container) nothing is asked and
# nothing set up. A service that opens a line to another machine is the last
# thing to set up unasked.
#
# This only runs for a version without the assistant, so it keeps the German
# command names such a version knows.
offer_relay() {
    # If the program knows the assistant, it asks, together with the tray
    # and in the same run in which it also connects and syncs.
    has_assistant && return 0

    say ""
    say "Live relay: for a channel agent (e.g. your avatar) to see the windows"
    say "of this machine, the relay to AI Brain has to be up."
    say "The service keeps it up, but only while a channel has granted this"
    say "machine access in AI Brain. Without that it stays off, and"
    say "'$BIN_NAME leitung aus' switches it off at any time."

    if ! (exec 3< /dev/tty) 2>/dev/null; then
        say ""
        say "No terminal to ask, service not set up."
        say "Later by hand:  $BIN_NAME leitung autostart"
        return 0
    fi

    printf 'Start the relay service at login? [y/N] ' > /dev/tty
    answer=""
    read -r answer < /dev/tty || answer=""

    case "$answer" in
        j|J|ja|Ja|JA|y|Y|yes|Yes)
            # Where the autostart goes, the program says itself: on Linux
            # ~/.config/autostart, on macOS a LaunchAgent, on Windows the
            # Run key.
            if "$INSTALL_DIR/$BIN_NAME" leitung autostart; then
                :
            else
                say "Could not set up the service."
            fi
            ;;
        *)
            say "No service. Later:  $BIN_NAME leitung autostart"
            ;;
    esac
}

# ------------------------------------------------------------------ PATH ----

# Adds the PATH line to a shell config, but only if it is not there yet. The
# marker makes it recognisable however the line was formatted.
ensure_path_in() {
    rc="$1"

    [ -e "$rc" ] || return 0

    if grep -Fq "$MARKER" "$rc" 2>/dev/null || grep -Fq "$OLD_MARKER" "$rc" 2>/dev/null; then
        say "  $rc: entry already there"
        covered_rc=1
        return 0
    fi

    # Respect entries set by hand as well, instead of adding a second line
    # next to them.
    if grep -q '\.local/bin' "$rc" 2>/dev/null; then
        say "  $rc: already has an entry for ~/.local/bin, left unchanged"
        covered_rc=1
        return 0
    fi

    {
        printf '\n%s\n' "$MARKER"
        printf '%s\n' 'case ":$PATH:" in'
        printf '%s\n' '  *":$HOME/.local/bin:"*) ;;'
        printf '%s\n' '  *) PATH="$HOME/.local/bin:$PATH" ;;'
        printf '%s\n' 'esac'
    } >> "$rc"

    say "  $rc: entry added"
    covered_rc=1
}

setup_path() {
    # Set as soon as one shell config has the entry, whether it was added now
    # or already there: only when none has it is there something to warn about.
    covered_rc=0

    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*)
            say "PATH already contains ${INSTALL_DIR}."
            return 0
            ;;
    esac

    say "Adding ${INSTALL_DIR} to the shell config:"

    ensure_path_in "$HOME/.zshrc"
    ensure_path_in "$HOME/.bashrc"

    # Some logins read only .bash_profile or .profile. Touch them only if the
    # file already exists, or we create files for users that suddenly change
    # how their login runs.
    ensure_path_in "$HOME/.bash_profile"
    ensure_path_in "$HOME/.profile"

    if [ "$covered_rc" -eq 0 ]; then
        warn ""
        warn "Found no shell config I could add to."
        warn "Add this line yourself:"
        warn "  export PATH=\"\$HOME/.local/bin:\$PATH\""
    fi
}

# ------------------------------------------------------------------- run ----

say "AI Brain Harness — installation"
say ""

source_dir=""

if ! download_release; then
    say "No matching release found, building from source."
    build_from_source
fi

# The old name. A symlink is enough: the program decides by its first
# argument, not by argv[0].
ln -sf "$INSTALL_DIR/$BIN_NAME" "$INSTALL_DIR/$OLD_NAME"

offer_tray

offer_relay

say ""
setup_path

say ""
say "Installed: $INSTALL_DIR/$BIN_NAME"
say ""

# ------------------------------------------------------------- assistant ----

# If the program knows `setup`, from here on it does everything itself:
# connect (or skip that when already connected), sync, register MCP, offer
# the relay and the tray, and at the end a summary that MEASURES.
#
# ## Why < /dev/tty and not a plain call
#
# This script runs through `curl | sh`. Standard input is then the pipe WITH
# THE SCRIPT IN IT, not the keyboard. Without a terminal the assistant
# assumes "yes"; that is right where someone calls it themselves
# (provisioning must not hang), and here it falls the wrong way: it would set
# things up unasked although a human sits next to it.
#
# With `< /dev/tty` it gets the keyboard and asks. Without a terminal it is
# NOT started at all: it would wait for a confirmation in the browser that
# nobody can give, until the device code expires.
#
# It is called by its German name `einrichten`, which every version with an
# assistant knows; `setup` came later.
if has_assistant; then
    say ""

    if (exec 3< /dev/tty) 2>/dev/null; then
        "$INSTALL_DIR/$BIN_NAME" einrichten < /dev/tty || \
            say "The setup did not run through, see above for where."
    else
        say "No terminal, the setup was not started."
        say "Later in a shell:  $BIN_NAME setup"
    fi

    exit 0
fi

# From here on the way for a version without the assistant.
#
# This script is the update path too. A machine that is connected already
# needs NO `connect`: that would create a second device access, the same
# machine twice under "My devices", the new one with the default selection
# instead of the curated one, and time tracking split across two names.
# Replacing the program leaves the connection alone.
#
# Check BOTH places: a machine with the version from before the rename still
# has the connection under the old name. The program moves it over on its
# first run, and this script runs before that.
conf_base="${XDG_CONFIG_HOME:-$HOME/.config}"

if [ -f "$conf_base/ai-brain-cli/connection.json" ] || [ -f "$conf_base/ai-brain-companion/connection.json" ]; then
    say "This machine is already connected, no 'connect' needed."
    say ""
    say "Open a new shell (or:  . ~/.zshrc  or  . ~/.bashrc), then:"
    say ""
    say "  $BIN_NAME status"
    say "  $BIN_NAME sync --apply"
    say ""
else
    say "Open a new shell (or:  . ~/.zshrc  or  . ~/.bashrc), then:"
    say ""
    say "  $BIN_NAME connect your-brain-domain.example"
    say ""
fi
