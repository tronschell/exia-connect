# Exia Connect

[Project Exia](https://projectexia.com/) · [Mac (Apple silicon)](https://github.com/tronschell/exia-connect/releases/download/v0.2.5/Exia-Connect-macOS-arm64.zip) · [Windows (x64)](https://github.com/tronschell/exia-connect/releases/download/v0.2.5/Exia-Connect-Windows-x64.exe) · [Release notes](https://github.com/tronschell/exia-connect/releases/tag/v0.2.5)

Exia Connect is a macOS and Windows utility for installing and updating Exia on Apple devices. It lives in the menu bar or taskbar: click its icon and your devices drop down on glass, with downloads, updates and automatic signature renewals.

<p align="center">
  <img src="docs/devices.jpg" width="48%" alt="Exia Connect on a Mac: the panel under its menu bar icon, with an iPhone downloading an update at 62%, an iPad to update, an Apple TV that is up to date, an iPhone to plug in and Exia for Mac">
  &nbsp;
  <img src="docs/menu.jpg" width="48%" alt="Exia Connect Settings on a Mac: Auto-Renew, Notifications, the signed-in Apple Account, Add a Device and Quit">
  <br>
  <sub>Exia Connect on macOS with example devices</sub>
</p>

## Get started

These are preview builds. The Mac installer (0.2.5) is signed and notarized. The Windows installer (0.2.5) is unsigned. From 0.1.3 on, an installed Connect downloads new versions in the background and replaces itself when nothing is installing.

Open the installer and click **Install**, then click the Exia Connect icon in the menu bar or taskbar. Connect your iPhone or iPad by USB, tap **Trust**, then choose **Install**. Windows needs Apple Devices.

For Apple TV, keep the TV and computer on the same network. On Windows, open Settings › Remotes and Devices › Remote App and Devices on the TV, choose **Pair** in Connect and enter the code the TV shows. On a Mac, pair the TV in Xcode.

The version on each device comes from the same release feed as the [website](https://projectexia.com/). Connect downloads the player separately and checks GitHub releases for its own updates. It verifies each download against the release’s SHA256SUMS.txt, and on a Mac also checks the Developer ID signature and notarization before replacing itself. Signing requires an Apple Account and uses [isideload](https://github.com/nab138/isideload) with a public identity server for authentication metadata: `ani.iloader.app`, or `ani.sidestore.io` or `mac-ani.jkcoxson.com` when it doesn’t answer. These servers never see your email or password. The list comes from `projectexia.com/connect/sign-in.json`, so it can change without a new Connect. Connect keeps Apple’s session beside your saved sign-in and signs in again only once Apple ends it. Connect saves your Apple Account email and password only in the macOS Keychain or Windows Credential Manager, never in a file and never on an Exia server, so renewals sign in again without asking. Sign Out deletes them. Auto-renewal requires a reachable device. Connect asks an Apple TV about Exia once and remembers the answer, so a sleeping TV stays asleep; **Check for Updates** asks again. Two settings keep it reachable, both on from the start: Renew over Wi-Fi reaches an iPhone or iPad on the same network once it has been plugged in, and Open at Login starts Connect with your computer, hidden. Connect recognizes Exia on a device no matter which computer installed it and reads the days left from the device, renews with 5 days left (3 on an Apple TV, between 10 AM and 9 PM), so a Mac and a PC signed in with the same Apple Account can both keep it renewed. Update All updates or renews every connected device that already runs Exia, one after another. Connect notifies you 3 days and 1 day before Exia expires on a device it can’t renew right then, when it couldn’t renew, and when a new Exia version is out; turn Notifications off in Settings.

To build from source, install Rust and run `cargo run --locked`.

The [MIT license](LICENSE) covers Connect’s source code. It excludes the Exia player and branding.
