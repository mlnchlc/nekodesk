<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="128" alt="nekodesk icon"></p>

<h1 align="center">nekodesk</h1>

<p align="center">A small macOS app for <a href="https://github.com/m1k1o/neko">neko</a>, the self-hosted virtual browser.</p>

Enter your server's address once. After that, nekodesk opens straight into it, in its own window, with no browser tab
to find or URL to type. It uses the WebView built into macOS (through [Tauri](https://tauri.app)), so no browser
is bundled.

> **Status:** early. It is type-checked for Apple Silicon and partly unit tested, but not yet widely used on real Macs.
> Please [open an issue](https://github.com/mlnchlc/nekodesk/issues) if something breaks.

## Features

- **Several servers**, switched from the **Servers** menu. It reopens the last one, at the same window size and
  position.
- **Logs you in automatically** when neko has forgotten you (after a server restart, for example), with the password
  kept in your Mac's Keychain.
- **Keeps control of the remote desktop across logins:** if you had control, it takes it again when you reconnect,
  unless someone else has it.
- **Drives the remote browser** from a **Browser** menu: back and forward (Cmd+[ and Cmd+]), tabs, find and zoom.
- **Sends links to the remote browser:** type one with **Open Address…** (Cmd+Shift+L), drag one onto the window, or
  send one from Safari or any app with a `nekodesk://` link. **Open Remote Page on This Mac** brings the remote page
  back to your own browser.
- **Mute, Picture in Picture and Float on Top**, and a window that resizes to show the remote screen one pixel per
  point.
- **Files both ways:** drop files from Finder onto the remote screen, where web pages can take them as if dropped
  there. Save what the remote browser downloads onto your Mac from **Browser → Remote Downloads**, or have new ones
  arrive by themselves, and upload files into the remote Downloads folder. Needs neko's file transfer on the server.
- **Room awareness:** the **Room** menu shows who is watching and who has control, with Take, Request and Release
  Control. While nekodesk is in the background, Mac notifications tell you about chat messages, control taken or
  asked for, and (if you turn it on) people joining or leaving; unread chat shows on the Dock icon.
- **Download notifications** for files saved to your Mac, with **Show Downloads in Finder**.
- **Clipboard sync** in both directions, including on plain-http servers.
- **Tells you when the server is down**, and tries again every 10 seconds, instead of a blank window. The **Servers**
  menu marks servers that don't answer.
- **Reconnects after sleep or a network change** within seconds, and after a long drop when neko itself has stopped
  trying.
- **Pauses the video, not the audio, while out of sight**, to save power.
- **Disconnects cleanly when you quit** (Cmd+Q or closing the window), so the server stops streaming and frees
  control at once rather than waiting a few seconds for you to come back.
- **Resolution menu** for neko admins, grouped by shape with your display's shape first, and two suggestions: the
  size that fits the window, which is the lightest on the network and both machines, and the highest quality the
  server offers.
- **A title bar that blends in:** no title text, and the colour of the top of the remote picture, so the remote
  browser's tab strip and nekodesk's title bar read as one.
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
| Switch servers | **Servers** menu |
| Add, edit or remove servers | **Servers → Manage Servers…** (Cmd+,) |
| Log in automatically | Fill in **Log in automatically** when adding or editing a server |
| Use plain http | Type `http://` in the address; otherwise `https://` is assumed |
| Reload the page | **View → Reload** |
| Stop taking control at login | Release control in neko; nekodesk remembers that too |
| Keep the video running while out of sight | Untick **View → Pause Video When Hidden** |
| See codec, frame rate and delays | **View → Stream Statistics** |
| Change the remote screen size | **View → Resolution** (neko admins only) |
| Open a page in a new remote tab | **Browser → Open Address…** (Cmd+Shift+L), or drag a link onto the window |
| Go back or forward in the remote browser | Cmd+[ and Cmd+], or the **Browser** menu |
| Open the remote page in your Mac's browser | **Browser → Open Remote Page on This Mac** |
| Mute, or watch in picture in picture | **View → Mute**, **View → Picture in Picture** |
| Keep the window above others | **Window → Float on Top** |
| Size the window to the remote screen | **Window → Fit Window to Remote Screen** |
| Send files to a remote web page | Take control, then drag them from Finder onto the remote screen |
| Save a file the remote browser downloaded | **Browser → Remote Downloads**, then the file |
| Save new remote downloads as they finish | **Browser → Remote Downloads → Save New Remote Downloads Automatically** |
| Put files in the remote Downloads folder | **Browser → Remote Downloads → Upload Files to Remote Downloads…** |
| Find downloaded files | **Browser → Remote Downloads → Show Downloads in Finder** |
| See who is watching, take or release control | **Room** menu |
| Choose which notifications you get | **Room** menu, under "Notify while nekodesk is in the background" |

Downloads go to your Downloads folder. Links that open a new window use your default browser.

The **Browser** menu works while you have control of the remote desktop, and is greyed out otherwise. Its keys suit
Chrome and Firefox, the browsers neko usually runs. Cmd+T, Cmd+L, Cmd+W and Cmd+F already reach the remote browser
directly: neko turns Cmd into Ctrl on a Mac. The menu also works when neko doesn't have the keyboard.

### Sending links from other apps

nekodesk opens `nekodesk://open?url=<address>` links in a new remote tab, bringing its window to the front. To send
the page you are on in Safari, add a bookmark with this as its address:

```
javascript:location.href='nekodesk://open?url='+encodeURIComponent(location.href)
```

Safari asks once whether the page may open nekodesk. Link routers such as Finicky can rewrite chosen sites to
`nekodesk://open?url=…`, so that those always open remotely. A link that arrives before you have control waits a minute
for you to take it.

In **View → Resolution**, **Fit Window** is the largest size whose pixels fit in the space neko gives the picture,
counted in points, so the remote desktop looks the size of your own and no pixels are streamed only to be scaled away.
It follows the window as you resize it or go fullscreen, and keeps the current frame rate where it can.
**Highest Quality** is the largest size, at its highest frame rate. Below them, sizes are grouped by shape (16:10,
16:9, 4:3 and so on), with the shape of the display the window is on first. The size applies to everyone watching
the server.

## If the stream feels slow

Turn on **View → Stream Statistics** and use the remote desktop for a minute.

| You see | Likely cause | Try |
|---|---|---|
| High **Round trip** | Distance or network | Wired network, or a server closer to you |
| Rising **Lost packets** or **Freezes**, high **Jitter buffer** | Unstable network | Wired network, or a lower bitrate on the server |
| High **Decode**, or rising **Dropped** | The Mac is slow to decode this codec | H264, which Macs usually decode in hardware: `NEKO_CAPTURE_VIDEO_CODEC=h264` on the server |
| Low **Frames/s** with the rest fine | The server's CPU or capture settings | **View → Resolution → Fit Window**, or a lower frame rate |

A dash means macOS does not report that value.

## Security

Only connect to servers you trust. A neko page in nekodesk gets a little more access than a normal browser tab:

- **Clipboard:** your server can read the Mac's clipboard while the window is focused, and write to it at any time.
  Other sites, and servers you have switched away from, can't use it.
- **Microphone:** only your server can ask for it, and you are prompted. The camera is always refused.
- **Plain http is not encrypted.** Someone on the same network could alter the page and reach your clipboard, so prefer
  https outside networks you trust.
- **There is no address bar.** If your server sends you to a login page, you can't see its address.
- **Saved passwords** are in the Keychain (service `nekodesk`, account the server's address). nekodesk gives a
  password only to the page of the server it belongs to, which needs it to log in, and only when that server is the
  one open. Over plain http it is sent unencrypted, as when you type it into neko.
- **Opening links goes through the remote clipboard**, so it replaces what was there. Only http and https
  addresses are opened, and only while you have control.
- **Any app or web page can send a `nekodesk://` link**, which can only open an http or https page in a new remote
  tab. Browsers ask before opening it.
- **Remote downloads saved automatically** go into your Downloads folder like any download. Leave **Save New Remote
  Downloads Automatically** off for servers you share with people you don't trust.
- **Names and chat messages** from other people in the room appear in notifications and the Room menu, cut to one
  short line.
- **The Servers menu checks your saved servers** every 30 seconds, with a plain connection to each address and
  nothing sent.
- **Addresses with `?usr=…&pwd=…`**, typed in or saved by version 0.1, have the password moved into the Keychain
  and taken out of the address. The server list in
  `~/Library/Application Support/io.github.nekodesk.client/config.json` holds no passwords.

To report a vulnerability, please use GitHub's private reporting (the repository's **Security** tab) rather than a public
issue.

## Logs

nekodesk keeps a short log of what it did, for reporting problems:

```sh
cat ~/Library/Logs/io.github.nekodesk.client/nekodesk.log
```

It holds server addresses, but no passwords or page content, and starts afresh once it passes 1 MB.

## Known limits

- System shortcuts such as Cmd+Tab, Cmd+Space and Cmd+Q stay on the Mac, as do nekodesk's own: Cmd+[, Cmd+],
  Cmd+Shift+L, Cmd+M and Cmd+,.
- The microphone needs https. A self-signed certificate must be trusted in Keychain first.
- Clipboard sync needs the exact address you entered. It stops after a redirect to another one (such as http to
  https), and doesn't work with a bare IPv6 address.
- The video pause, automatic login, keeping control, the Resolution menu and the Browser menu need a neko v3 server.
- **Remote Downloads** need neko's file transfer on the server (`NEKO_FILETRANSFER_ENABLED=true`). Anyone but an
  admin also needs it to allow downloads or uploads. Only files directly in the remote Downloads folder are listed, at
  most 50.
- Dropping files on the remote screen needs control, and neko's upload drop on the server. Files dropped on neko's
  own panels are left to neko.
- Notifications come only while nekodesk is in the background. Chat needs neko's chat plugin, and who is in the room
  needs a neko v3 server.
- **Open Remote Page on This Mac** relies on neko sending back the remote clipboard; if it doesn't arrive within
  2 seconds, nekodesk says so.
- **Picture in Picture** from the menu may be refused by macOS; neko's own picture-in-picture button then works.
- macOS asks once whether nekodesk may show notifications. Others keep working without them.
- After each rebuild of the app, macOS asks once whether nekodesk may use its saved passwords, because an ad-hoc
  signed app changes its signature with each build. Choose **Always Allow**.
- If automatic login fails (a changed password, for example), neko shows its login form; nekodesk tries again at most
  once a minute.
- Reconnecting reloads the page, which leaves fullscreen. If you press Disconnect in the moments when neko is itself
  between retries, nekodesk may reconnect anyway.
- Quitting from the Dock, or logging out or shutting down, skips the clean disconnect; the server then stops
  streaming about 5 seconds later.
- macOS only.

## Development

```sh
cargo tauri dev --no-dev-server   # the app expects its page at tauri://localhost
cd src-tauri && cargo test
```

| Path | What it is |
|---|---|
| `src/` | Server list and editor (plain HTML, CSS and JavaScript, no build step) |
| `src-tauri/src/lib.rs` | Window, menu, navigation and permissions |
| `src-tauri/src/server.rs` | Server list, address handling, reachability check, saved config |
| `src-tauri/src/clipboard.rs`, `clipboard.js` | Clipboard bridge |
| `src-tauri/src/stream.js` | Video pause, statistics, reconnecting and keeping control, injected into neko's page |
| `src-tauri/src/login.js`, `keychain.rs` | Automatic login and the Keychain |

## License

[MIT](LICENSE)

---

nekodesk is an unofficial client and is not affiliated with the neko project.
