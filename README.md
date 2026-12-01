<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="128" alt="nekodesk icon"></p>

<h1 align="center">nekodesk</h1>

<p align="center">A small macOS app for <a href="https://github.com/m1k1o/neko">neko</a>, the self-hosted virtual browser.</p>

Enter your server's address once. After that, nekodesk opens straight into it, in its own window, with no browser tab
to find or URL to type. It uses the WebView built into macOS (through [Tauri](https://tauri.app)), so no browser
is bundled.

> **Status:** early. It is type-checked for Apple Silicon and partly unit tested, but not yet widely used on real Macs.
> Please [open an issue](https://github.com/mlnchlc/nekodesk/issues) if something breaks.

## Features

- **Remembers your server** and its window size and position, and opens straight into it; neko keeps your login.
- **Clipboard sync** in both directions, including on plain-http servers.
- **Tells you when the server is down**, with retry, instead of a blank window.
- **Reconnects after sleep or a long network drop**, when neko itself has stopped trying.
- **Pauses the video, not the audio, while out of sight**, to save power.
- **Stream statistics**, to see where a delay comes from.
- **Leaves Cmd+W and Cmd+R to the remote desktop**, with no menu shortcuts on them.
- **Fullscreen, microphone and file downloads** through neko's own interface.

nekodesk loads the interface your server already provides, so it matches your neko version.

## Requirements

- macOS 12.3 or later
- A running neko server ([how to set one up](https://neko.m1k1o.net))

## Build and install

There are no prebuilt downloads yet. With [Homebrew](https://brew.sh):

```sh
brew install rust
echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> ~/.zshrc   # so cargo finds the tauri command
source ~/.zshrc
cargo install tauri-cli --version '^2' --locked

git clone https://github.com/mlnchlc/nekodesk.git
cd nekodesk
cargo tauri build
cp -R src-tauri/target/release/bundle/macos/nekodesk.app /Applications/
```

<details>
<summary>Without Homebrew, on an Intel Mac, or on macOS older than Sequoia</summary>

Homebrew lists no prebuilt Rust for Intel Macs or older macOS versions. Use rustup in place of the first three
commands above, and don't install both, as they can conflict on `PATH`:

```sh
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Then open a new terminal and continue from `cargo install tauri-cli`.

</details>

The app is signed ad hoc and not notarised, so on a Mac other than the one that built it, Gatekeeper will object.

## Using it

| To | Do this |
|---|---|
| Switch or forget the server | **Change Server…** (Cmd+,) |
| Reload the page | **View → Reload** |
| Keep the video running while out of sight | Untick **View → Pause Video When Hidden** |
| See codec, frame rate and delays | **View → Stream Statistics** |
| Use plain http | Type `http://` in the address; otherwise `https://` is assumed |
| Log in automatically | Add `?usr=NAME&pwd=PASSWORD` to the address (see [Security](#security)) |

Downloads go to your Downloads folder. Links that open a new window use your default browser.

## If the stream feels slow

Turn on **View → Stream Statistics** and use the remote desktop for a minute.

| You see | Likely cause | Try |
|---|---|---|
| High **Round trip** | Distance or network | Wired network, or a server closer to you |
| Rising **Lost packets** or **Freezes**, high **Jitter buffer** | Unstable network | Wired network, or a lower bitrate on the server |
| High **Decode**, or rising **Dropped** | The Mac is slow to decode this codec | H264, which Macs usually decode in hardware: `NEKO_CAPTURE_VIDEO_CODEC=h264` on the server |
| Low **Frames/s** with the rest fine | The server's CPU or capture settings | Lower the resolution or frame rate on the server |

A dash means macOS does not report that value.

## Security

Only connect to servers you trust. A neko page in nekodesk gets a little more access than a normal browser tab:

- **Clipboard:** your server can read the Mac's clipboard while the window is focused, and write to it at any time.
  Other sites, and servers you have switched away from, can't use it.
- **Microphone:** only your server can ask for it, and you are prompted. The camera is always refused.
- **Plain http is not encrypted.** Someone on the same network could alter the page and reach your clipboard, so prefer
  https outside networks you trust.
- **There is no address bar.** If your server sends you to a login page, you can't see its address.
- **Passwords in the address** are stored unencrypted in
  `~/Library/Application Support/io.github.nekodesk.client/config.json`, readable only by your user.

To report a vulnerability, please use GitHub's private reporting (the repository's **Security** tab) rather than a public
issue.

## Known limits

- System shortcuts such as Cmd+Tab, Cmd+Space and Cmd+Q stay on the Mac.
- The microphone needs https. A self-signed certificate must be trusted in Keychain first.
- Clipboard sync needs the exact address you entered. It stops after a redirect to another one (such as http to
  https), and doesn't work with a bare IPv6 address.
- The video pause needs a neko v3 server. Others keep streaming.
- Reconnecting reloads the page, which leaves fullscreen. If you press Disconnect in the moments when neko is itself
  between retries, nekodesk may reconnect anyway.
- macOS only.

## Development

```sh
cargo tauri dev --no-dev-server   # the app expects its page at tauri://localhost
cd src-tauri && cargo test
```

| Path | What it is |
|---|---|
| `src/` | Connect page (plain HTML, CSS and JavaScript, no build step) |
| `src-tauri/src/lib.rs` | Window, menu, navigation and permissions |
| `src-tauri/src/server.rs` | Address handling, reachability check, saved config |
| `src-tauri/src/clipboard.rs`, `clipboard.js` | Clipboard bridge |
| `src-tauri/src/stream.js` | Video pause, statistics and reconnecting, injected into neko's page |

## License

[MIT](LICENSE)

---

nekodesk is an unofficial client and is not affiliated with the neko project.
