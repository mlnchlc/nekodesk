# nekodesk

A small macOS app for [neko](https://github.com/m1k1o/neko). Enter your server's address once; after that the app
opens straight into it. It uses the system WebView (Tauri), so no browser is bundled.

## Build (on a Mac, macOS 12.3 or later)

With [Homebrew](https://brew.sh), which already requires Apple's Command Line Tools:

```sh
brew install rust
echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> ~/.zshrc   # so cargo finds the tauri command
source ~/.zshrc
cargo install tauri-cli --version '^2' --locked
```

Without Homebrew, or on an Intel Mac or macOS older than Sequoia (Homebrew lists no prebuilt Rust for those), use
rustup. Don't install both, as they can conflict on `PATH`.

```sh
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo install tauri-cli --version '^2' --locked
```

Then build from a clone of this repository and install the app:

```sh
cargo tauri build
cp -R src-tauri/target/release/bundle/macos/nekodesk.app /Applications/
```

The app and dmg are in `src-tauri/target/release/bundle/`. It is signed ad hoc, not notarised: on another Mac,
Gatekeeper will ask before opening it.

For development use `cargo tauri dev --no-dev-server`. The app expects its own page at `tauri://localhost`, which the
CLI's dev server would replace. Run the tests with `cargo test` in `src-tauri`.

## Use

- **Change Server…** (Cmd+,) switches or forgets the server. An address without a scheme gets `https://`.
- The login is kept by neko itself. `?usr=…&pwd=…` in the address logs in automatically, but the password is then
  stored in plain text in `~/Library/Application Support/io.github.nekodesk.client/config.json`.
- Downloads go to the Downloads folder; links to new windows open in your default browser.

## Limits

- System shortcuts such as Cmd+Tab, Cmd+Space and Cmd+Q stay on the Mac.
- The microphone needs https. A self-signed certificate must be trusted in Keychain first.
- Clipboard sync works only on the exact address you entered: not after a redirect to another one (such as http to
  https), and not with a bare IPv6 address.

## Clipboard access

While the window is focused, the server you connect to can read your Mac's clipboard, and it can write to it at any
time. Pages from other origins, and servers you have switched away from, cannot.
