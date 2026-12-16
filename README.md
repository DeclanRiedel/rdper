# rdper

A small, native RDP client written in Rust. Connect to a server, work in its desktop, disconnect. Built as a focused starting point for replacing Remmina's RDP workflow.

The UI uses [egui](https://github.com/emilk/egui); the embedded protocol engine uses [IronRDP](https://github.com/Devolutions/IronRDP). No external RDP executable or webview is needed. Targets Linux (Wayland and X11), Windows, and macOS. Nix provides the development shell and packages for x86-64/ARM64 Linux and Apple Silicon macOS. Use Cargo for Windows and Intel macOS; the pinned nixpkgs no longer supports Intel macOS.

## Run with Nix

```sh
nix run .
```

Or enter the development environment:

```sh
nix develop
cargo run
```

With direnv installed, `direnv allow` loads the same shell through `.envrc`.

Build a package without opening the UI:

```sh
nix build .
```

The executable is `result/bin/rdper`. Linux packages include a desktop entry and icon. Nix locks both nixpkgs and Cargo dependencies. A working OpenGL driver is needed to run the native UI; non-NixOS Linux systems may need [nixGL](https://github.com/nix-community/nixGL) to use host graphics drivers with a Nix-built executable.

## Run with Cargo

Use Rust 1.94 or newer, a C compiler, and CMake. On Windows, install the MSVC Rust toolchain and Visual Studio C++ build tools with CMake support; on macOS, install the Xcode command line tools and CMake.

On Debian/Ubuntu, install the native development libraries:

```sh
sudo apt install build-essential cmake pkg-config libgl1-mesa-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev
cargo run --locked
```

## Connect

1. Add a contact with **+**, or select one and use the edit icon. Enter a server address, username, and password in the right drawer. The connection name is optional.
2. **Connect** saves the contact and starts the session; **Save** keeps it for later. **Remember password** stores the password in the OS credential vault. Select a saved contact, then Connect; its stored password is loaded only when needed.
3. If a certificate cannot be verified, compare its SHA-256 fingerprint with the server before trusting it. Remembering trust is optional and scoped to the server and port.
4. Click the remote desktop to send keyboard and mouse input. Press **F8** to release the keyboard. The toolbar provides fullscreen, Ctrl+Alt+Del, and disconnect.

Addresses can be hostnames, IPv4 addresses, or IPv6 addresses. Port defaults to 3389. Examples: `server.example`, `10.0.0.8:3390`, `[2001:db8::1]:3389`.

**Options** contains domain, security, display mode, and desktop resolution. While connected, open the resolution control in the toolbar to choose fit to window, actual size with 50–200% zoom, or automatic remote resizing. Presets and custom dimensions can change the remote resolution without disconnecting when the server supports the RDP Display Control channel. A reconnect action is available for other servers. Display preferences are saved per contact. The bottom chevron collapses contacts into a narrow initials rail; the active contact has a solid midnight-green background. Double-click a contact or press Enter in search to connect. In local NORMAL mode, `/` focuses search; Up/Down selects matches. F8 releases remote input before local navigation. Right-click a contact to duplicate it. The contacts menu imports Remmina files or a folder; dropping `.remmina` files onto rdper also imports them. Imports skip duplicates and never copy passwords, certificate trust, or plaintext RDP settings. SSH-tunnel profiles require a separately configured tunnel.

Right-click a contact to favorite it; favorites stay first. The contacts menu sorts by name or most recent successful connection and remembers that choice. Failed attempts do not change recent history. **Export contacts** writes a portable JSON file without passwords, vault identifiers, certificate trust, clipboard permissions or recent history. Existing files are preserved; choose a new filename. Import that JSON through **Import contacts** or drop it onto rdper; imported contacts receive new IDs, password remembering and clipboard sharing are off, and duplicate endpoints/accounts are skipped. Exports include server addresses and usernames, so share them deliberately.

Click another contact to switch sessions or select it for connection. Use the edit icon or `Space c e` for its form. Existing sessions stay connected. The selected connected contact has a green fill; other open contacts have a small state indicator. Switching releases held keys and disables clipboard exchange for the background session. Right-click an open contact to close only that connection. Up to eight session views may be open at once; closed/error views can also be dismissed from that menu. Background graphics remain coalesced until selected.

Options also provides server keyboard layouts (US, UK, German, French, Spanish, Dvorak), 100/150/200% remote UI scaling, automatic reconnect, and optional text clipboard sharing. macOS Command shortcuts map to remote Ctrl; the keyboard menu sends Ctrl+Alt+Del, Alt+Tab, or Windows/Super explicitly. Ctrl+Alt+Enter toggles fullscreen. Actual-size mode uses nearest-neighbor rendering; fit mode uses smooth scaling. Server cursors are drawn within the remote desktop, without moving the local pointer.

After a previously established connection drops, automatic reconnect makes at most three attempts with 1/2/4-second delays; a stable 30-second session resets that budget. Cancel stops retries. Authentication, certificate, protocol, logout, and server termination failures stop retries. Pending input is discarded and the verified certificate remains pinned in memory across retries. Reconnection starts a fresh RDP connection; session restoration depends on server policy.

Connection failures distinguish DNS, refused ports, timeouts, sign-in, incompatible security modes, certificate checks and protocol failures, with a short next step. **Copy diagnostics** copies only the app version, OS/architecture, failure category, security mode and display/reconnect/clipboard options. It excludes addresses, account names, contact IDs, fingerprints, passwords, environment values and raw backend/server errors. Nothing is uploaded automatically.

**Share text clipboard** is off by default. When enabled, local paste offers plain text over RDP and sends Ctrl+V only after server acceptance. Remote copies update the local clipboard while the remote keyboard is captured. Releasing capture or losing focus blocks exchange. Text is limited to 256 KiB; files, HTML, images, and background clipboard monitoring are excluded. Without sharing, local paste is still typed as Unicode text.

New contacts default to **NLA required**. Select **TLS (for xrdp)** only for servers that do not offer NLA; **Allow TLS fallback** explicitly permits either mode. TLS 1.2 or 1.3 is required and unencrypted standard RDP security is disabled. A changed remembered certificate always needs approval, even if the replacement has a valid CA chain.

Windows servers need Remote Desktop enabled and an account allowed to log in. Linux servers need an RDP service such as xrdp or GNOME Remote Desktop. Network access to the configured RDP port is required.

The interface bundles Inter typography and keeps the midnight-green palette. Contact editing and live display controls use a resizable right drawer. Opening a drawer releases remote input; closing it leaves capture released until you enter the desktop again. Escape leaves text entry, then closes the drawer; clicking outside also closes it. Closing the contact drawer clears its unsaved password.

## Keyboard

rdper follows [Tern](https://github.com/DeclanRiedel/tern/blob/main/src/commands.rs) and [Sift](https://github.com/DeclanRiedel/sift/blob/master/docs/PLANS/keyboard-first-desktop.md): local Vim navigation, plus a shared application command vocabulary. The compact toolbar shows the local input mode, or **F8** when the remote owns input. Click the local mode or press `?` in NORMAL mode for the keyboard reference.

| Local key | Action |
| --- | --- |
| `j` / `k`, arrows | Select contacts |
| `gg` / `G`, Home / End | First / last matching contact |
| `Enter` / `l` | Connect or enter the selected live session |
| `i` | Edit a form, or enter the connected desktop |
| `h`, Tab, `Ctrl+W h/l` | Focus contacts or the right pane |
| `/` | Filter contacts; Enter connects, Escape restores the previous filter/selection |
| `[` / `]` | Previous / next open session |
| `:` | Search commands by label, command ID or shortcut |
| `Space` | Start an application command |
| `Ctrl+K` / `Cmd+K` | Start the same command language while typing |
| `Esc` | Cancel a transient surface or return to NORMAL |
| `F8` | Release remote keyboard/mouse capture |

Application commands use **Space → family → action**, with no timeout. A compact, horizontally scrolling which-key strip shows valid continuations. Backspace moves up a prefix; Escape cancels and restores the previous focus. Invalid keys, text and clipboard pastes are consumed by command mode. They are never replayed into a form or remote desktop. In INSERT mode, spaces and punctuation remain literal and Tab/Space keep their native form-control behavior until Escape. Captured RDP input belongs to the server: Space, Ctrl+K, Vim keys, colon and question mark pass through normally. Release it with F8 before using local commands. Ctrl+Alt+Enter remains the fullscreen shortcut.

| Leader sequence | Action |
| --- | --- |
| `f s` / `f c` / `?` | Find contacts / commands / keyboard reference |
| `g c` / `g e` / `g r` | Focus contacts / edit contact / enter remote desktop |
| `w h` / `w l` | Focus left / right pane |
| `c n` / `c e` / `c s` | New / edit / save contact |
| `c d` / `c f` / `c x` | Duplicate / favorite / open delete confirmation |
| `c i` / `c o` / `c t` | Import / export / server trust |
| `c a` / `c r` | Sort by name / recent connection |
| `s c` / `s x` / `s r` | Connect / close / reconnect selected session |
| `s n` / `s p` | Next / previous open session |
| `s d` / `s t` / `s w` | Send Ctrl+Alt+Del / Alt+Tab / Windows key |
| `v s` / `v o` / `v m` | Sidebar / connection options / fullscreen |
| `v d` / `v f` / `v a` / `v r` | Display options / fit / actual size / automatic remote resizing |

The palette and hints share the command registry with pointer menus. Unavailable commands stay visible with a reason; admission is checked again when a command runs. Contact deletion still requires the existing confirmation, and Escape never approves certificate trust. Entering a remote desktop waits for its first frame and for the command's keys and modifiers to be released. WAIT consumes early keyboard input until capture is ready; F8 cancels the wait. Switching contacts cancels a pending capture request.

## What's included

- Searchable saved connections with keyboard access, create, edit, duplicate, delete, and Remmina import.
- Up to eight embedded desktop sessions, switched through the contacts sidebar.
- TLS and CredSSP/NLA authentication, including an optional domain.
- System certificate validation and explicit certificate exceptions.
- Keyboard input, Unicode text, mouse buttons, dragging, and scrolling.
- Local paste as typed text, or opt-in bidirectional plain-text clipboard exchange.
- Fit, zoom, live remote resolution changes, automatic resizing, and fullscreen.
- Connection timeouts, cancellation, bounded network reconnects, and visible failure messages.
- Coalesced partial framebuffer updates and remote cursor shapes.
- Atomic profile writes; unreadable configuration files are preserved and saving is disabled.
- Password saving through Linux Secret Service, macOS Keychain, or Windows Credential Manager.

## Current limits

This is an initial client, not full Remmina feature parity. Audio, rich clipboard/file redirection, RD Gateway, SSH tunnels, multi-monitor sessions and H.264 graphics are not implemented. F8 and Ctrl+Alt+Enter are reserved locally. Text uses Unicode input; select the matching remote keyboard layout for physical shortcut scan codes. Servers must support fast-path input and Unicode keyboard events.

CI builds/tests Linux, Windows, and macOS. Separate opt-in probes check native Windows RDP on a disposable Windows runner and xrdp backed by a private Xvnc display in a network namespace. These lab fixtures do not cover every Windows policy, real-domain Kerberos, Linux desktop environment, or hardware setup.

## Packages

The **Packages** GitHub Actions workflow produces versioned Linux `.deb`/`.tar.gz`, Windows `.zip`, and macOS `.dmg` artifacts with SHA-256 checksums. Manual runs build artifacts only. Pushing a tag matching `v<Cargo.toml version>` creates a draft GitHub release; publication remains manual. Linux archives target Ubuntu 22.04 or newer compatible systems. Windows builds use MSVC. macOS artifacts use the runner's native architecture and an ad-hoc signature; Developer ID signing and notarization require release credentials and are not configured.

- Linux: install the `.deb` with your package manager, or extract the archive and run `sh install.sh` for a per-user desktop/Fuzzel entry. An optional prefix is supported.
- Windows: extract the archive and run `install.ps1` in PowerShell to install under LocalAppData and add a Start menu shortcut. The executable also runs portably.
- macOS: open the DMG and drag rdper to Applications.

Local packaging: `cargo build --locked --release`, then `python3 scripts/package.py`. Packages include the application, documentation, icon license, and local dependency-patch licenses. Build/test success does not substitute for platform distribution signing or a security review.

## Storage

Connections and explicitly remembered certificate fingerprints live in `connections.json` in the OS configuration directory:

- Linux: `$XDG_CONFIG_HOME/rdper/`, or `~/.config/rdper/`.
- macOS: `~/Library/Application Support/io.rdper.rdper/`.
- Windows: `%APPDATA%\rdper\rdper\config\`.

Passwords are never serialized into contact files or passed on a command line. With **Remember password** enabled, the OS credential vault protects them using its own encryption and access policy. On Linux, run an unlocked Secret Service provider such as GNOME Keyring or a compatible password manager. A locked or unavailable vault produces a visible error; there is no plaintext fallback. Existing imported contacts need their password entered once before saving.

Credentials are scoped to the contact ID, host, port, username, and domain. Changing an authentication target clears the password field; renaming a contact or changing its resolution preserves its credential. Uncheck **Remember password** and save to remove a stored password. Deleting a contact removes its credential first. Password fields clear after saving to the vault, connecting, changing profiles, losing application focus, or 60 seconds without a password edit. **Connect** reloads a saved password when needed. The UI buffer is wiped when dropped; protocol libraries own additional credential copies during a session. Open **Server trust** from the contacts menu or a contact's context menu to view/copy remembered SHA-256 fingerprints and forget an exception. The manager also lists remembered endpoints without a matching contact. Close all sessions to an endpoint before forgetting its trust. Removal restores normal system certificate checks; it never bypasses verification.

See [SECURITY.md](SECURITY.md) for enforced controls, dependency exceptions, test scope, and remaining validation work. Kerberos authentication may contact domain authentication services; authentication proxies require HTTPS and environment proxy settings are not used.

## Develop and check

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo deny --locked check advisories bans sources
nix flake check
```

Protocol tests start a loopback-only IronRDP server with synthetic pixels and input handlers. They verify TLS and NLA sign-in, explicit certificate approval/rejection, rendering, input delivery, and repeated live resizing without opening a window or accessing the user's desktop. Credential tests cover saving, loading, deletion, identity changes, stale replies, and backend failure without accessing the user's vault. The ignored `system_keyring_roundtrip` test requires an explicitly provisioned private vault and `RDPER_PRIVATE_KEYRING_TEST=1`.

The regular test suite includes six reproducible mutation campaigns: Unicode clipboard text, CLIPRDR PDUs, pointer updates/cache admission, display-channel messages, Remmina metadata and portable contacts. Each uses 2000 mutations of bounded synthetic inputs. The weekly/manual Security workflow runs 250000 mutations per campaign, with a changing reproducible seed, inside a network-isolated bubblewrap sandbox. It exposes only the read-only test binary/system libraries and a 64 MiB scratch filesystem, with CPU, memory, process, file-size and four-minute wall-clock limits. It fails if isolation is unavailable. These campaigns use mutation and parser-acceptance feedback, not coverage-guided fuzzing.

For a larger local campaign, build the release test binary with `cargo test --locked --release --bin rdper --no-run --message-format=json > parser-artifacts.json`, then run `python3 scripts/fuzz-parsers.py --artifacts parser-artifacts.json --iterations 250000 --seed 12345` on Linux with bubblewrap. Reuse the printed seed and iteration count when reproducing a failure. The fixture inputs contain no real contacts or credentials. Stalled-negotiation cancellation, malformed negotiation, repeated initial transport loss and cursor-shape validation also have regression tests.

`cargo run --example test_server` starts a loopback-only synthetic desktop with disposable credentials (`alice` / `test-password`) and prints its address and certificate fingerprint. Use it for GUI checks inside an isolated agent desktop.

Source layout:

- `src/app.rs`: connection manager and desktop UI.
- `src/config.rs`: profiles, address validation, and atomic storage.
- `src/credentials.rs`: asynchronous OS vault access; passwords stay outside profile storage.
- `src/session.rs`: cancellable RDP worker, TLS, and framebuffer updates.
- `src/tls.rs`: endpoint identity, certificate verification, and TLS policy.
- `src/auth_network.rs`: bounded authentication-service traffic.
- `src/display_channel.rs`: display-control message limits.
- `src/hardening.rs`: process dump protection.
- `src/input.rs`: keyboard and pointer translation, including focus release.
- `src/import.rs`: bounded, metadata-only Remmina import.
- `src/reconnect.rs`: network-only retry policy.
- `src/framebuffer.rs`: coalesced damaged-region snapshots.
- `src/clipboard.rs`: opt-in bounded plain-text RDP clipboard.
- `scripts/`: native packaging and disposable real-server fixtures.
- `src/session/tests.rs`: headless protocol integration tests.

To probe a disposable server yourself, set `RDPER_INTEROP_CONFIG` to a private JSON file containing `address`, `username`, `password`, `domain` (optional), `security` (`Nla` or `Tls`), and the server's independently verified colon-separated SHA-256 `fingerprint`. Run `cargo test --locked session::interop::real_server_interoperability -- --ignored --exact`. The probe signs in and checks decoded graphics, sends no input, and does not open a window. Use disposable accounts and remove the credentials file afterward. The fixture scripts create and remove their own credentials; they never use production contacts or the OS vault.

## License

MIT. UI icons use Qlementine Icons by Olivier Cléro, matching Sift's icon set. Asset provenance and the MIT license are in [assets/icons](assets/icons/README.md). Dependency licenses remain with their respective authors.
