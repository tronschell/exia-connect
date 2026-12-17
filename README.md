# Exia Connect

Exia Connect is a macOS and Windows utility for installing and updating Exia on Apple devices. Keep it in the menu bar or system tray to track downloads, check for updates and automatically renew signatures.

<p align="center">
  <img src="docs/devices.jpg" width="51%" alt="Exia Connect downloading an update, showing transfer speed and signing time remaining">
  &nbsp;
  <img src="docs/menu.jpg" width="40%" alt="Device menu with individual statuses, Open Exia Connect and Quit Exia Connect">
  <br>
  <sub>Prototype screenshots with example devices</sub>
</p>

## Build from source

With Rust installed, run `cargo run --locked`. Connect an iPhone or iPad by USB and tap **Trust**. Windows needs Apple Devices. Apple TV requires pairing in Xcode on a Mac and an available tvOS release.

Connect downloads available releases separately. Signing requires an Apple Account and uses [isideload](https://github.com/nab138/isideload) with `ani.iloader.app` for authentication metadata. Auto-renewal requires an active session and a reachable device.

The [MIT license](LICENSE) covers Connect’s source code. It excludes the Exia player and branding.
