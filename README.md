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

1. Enter a server address, username, and password. The connection name is optional.
2. **Connect** saves the contact and starts the session; **Save** keeps it for later. **Remember password** stores the password in the OS credential vault. Select a saved contact, then Connect; its stored password is loaded only when needed.
3. If a certificate cannot be verified, compare its SHA-256 fingerprint with the server before trusting it. Remembering trust is optional and scoped to the server and port.
4. Click the remote desktop to send keyboard and mouse input. Press **F8** to release the keyboard. The toolbar provides fullscreen, Ctrl+Alt+Del, and disconnect.

Addresses can be hostnames, IPv4 addresses, or IPv6 addresses. Port defaults to 3389. Examples: `server.example`, `10.0.0.8:3390`, `[2001:db8::1]:3389`.

**Options** contains domain, security, display mode, and desktop resolution. While connected, open the resolution control in the toolbar to choose fit to window, actual size with 50–200% zoom, or automatic remote resizing. Presets and custom dimensions can change the remote resolution without disconnecting when the server supports the RDP Display Control channel. A reconnect action is available for other servers. Display preferences are saved per contact. The menu icon hides the sidebar; the active contact has a solid midnight-green background.

New contacts default to **NLA required**. Select **TLS (for xrdp)** only for servers that do not offer NLA; **Allow TLS fallback** explicitly permits either mode. TLS 1.2 or 1.3 is required and unencrypted standard RDP security is disabled. A changed remembered certificate always needs approval, even if the replacement has a valid CA chain.

Windows servers need Remote Desktop enabled and an account allowed to log in. Linux servers need an RDP service such as xrdp or GNOME Remote Desktop. Network access to the configured RDP port is required.

## What's included

- Searchable saved connections with create, edit, and delete.
- One embedded desktop session at a time.
- TLS and CredSSP/NLA authentication, including an optional domain.
- System certificate validation and explicit certificate exceptions.
- Keyboard input, Unicode text, mouse buttons, dragging, and scrolling.
- Local paste delivered as typed text, including newlines and tabs.
- Fit, zoom, live remote resolution changes, automatic resizing, and fullscreen.
- Connection timeouts, cancellation, and visible failure messages.
- Atomic profile writes; unreadable configuration files are preserved and saving is disabled.
- Password saving through Linux Secret Service, macOS Keychain, or Windows Credential Manager.

## Current limits

This is an initial client, not full Remmina feature parity. Audio, clipboard synchronization, file/drive redirection, RD Gateway, SSH tunnels, multi-monitor sessions, tabs, custom server cursors, and H.264 graphics are not implemented. Copying in the remote desktop does not update the local clipboard. F8 is reserved locally. Text uses Unicode input; shortcut scan codes use a US PC keyboard mapping. Servers must support fast-path input and Unicode keyboard events.

Linux is the locally validated platform. CI is configured to build and test Linux, Windows, and macOS; those CI runs require pushing the repository to GitHub. Real Windows/xrdp interoperability still needs validation against your servers.

## Storage

Connections and explicitly remembered certificate fingerprints live in `connections.json` in the OS configuration directory:

- Linux: `$XDG_CONFIG_HOME/rdper/`, or `~/.config/rdper/`.
- macOS: `~/Library/Application Support/io.rdper.rdper/`.
- Windows: `%APPDATA%\rdper\rdper\config\`.

Passwords are never serialized into contact files or passed on a command line. With **Remember password** enabled, the OS credential vault protects them using its own encryption and access policy. On Linux, run an unlocked Secret Service provider such as GNOME Keyring or a compatible password manager. A locked or unavailable vault produces a visible error; there is no plaintext fallback. Existing imported contacts need their password entered once before saving.

Credentials are scoped to the contact ID, host, port, username, and domain. Changing an authentication target clears the password field; renaming a contact or changing its resolution preserves its credential. Uncheck **Remember password** and save to remove a stored password. Deleting a contact removes its credential first. Password fields clear after saving to the vault, connecting, changing profiles, losing application focus, or 60 seconds without a password edit. **Connect** reloads a saved password when needed. The UI buffer is wiped when dropped; protocol libraries own additional credential copies during a session. Remove an entry from `certificates` in the configuration file to forget a certificate exception while the app is closed.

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
- `src/session/tests.rs`: headless protocol integration tests.

## License

MIT. UI icons use Qlementine Icons by Olivier Cléro, matching Sift's icon set. Asset provenance and the MIT license are in [assets/icons](assets/icons/README.md). Dependency licenses remain with their respective authors.
