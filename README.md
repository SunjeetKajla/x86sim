<div align="center">

# x86Sim

**iPhone, iPad, Mac, Apple TV, Apple Watch and Vision Pro, on your Linux PC.**

Run Apple's simulators and real macOS and iOS. Build, test and debug your apps. No Mac needed.

[![Latest release](https://img.shields.io/github/v/release/x86sim/x86sim?label=release)](https://github.com/x86sim/x86sim/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

[**Download**](https://github.com/x86sim/x86sim/releases/latest) ·
[Get started](docs/GETTING-STARTED.md) ·
[Guides](docs/README.md) ·
[What's new](https://github.com/x86sim/x86sim/releases)

<img src="docs/screens/hero.webp" alt="Eight Apple devices running in x86Sim: a MacBook Air with macOS, an iPad, an iPhone, an iPhone Duo half open, an Apple Watch, an Apple TV, an Apple Vision Pro and a HomeView" width="100%">

</div>

x86Sim runs Apple's own systems on an ordinary x86-64 computer. Devices draw on your GPU and live in one window: tap
them with your mouse, type on your keyboard, drop an app on one to install it.

- **[85 simulators](#every-device)**, from the iPhone 11 to the folding iPhone Duo, with the tools you know from Xcode
- **[Real macOS and iOS](#real-macos-and-ios)**, the systems Apple ships on a MacBook Air, an iPhone, an iPad and more
- **[Your apps, built on Linux](#build-your-app)**: Swift, React Native, Flutter, Kotlin, .NET, Rust, Unity and others
- **[Tests, a debugger and a network inspector](#test-and-debug)** that work from the window and from a terminal
- **[Made for AI agents](#let-an-ai-agent-use-it)**: Claude, Codex or Cursor can use a device as a person does

<a href="docs/screens/demo.mp4"><picture>
<source srcset="docs/screens/demo.avif" type="image/avif">
<img src="docs/screens/demo.webp" alt="A short tour of x86Sim: macOS with Safari and Maps, an iPhone and an iPad using Maps, the iPhone Duo folding, an Apple TV and an Apple Watch" width="100%">
</picture></a>

## Get started

**1. Install it.** On any recent Linux, without root:

```sh
curl -fsSL https://raw.githubusercontent.com/x86sim/x86sim/main/build/release/install.sh | sh
```

It adds x86Sim to your app menu and the `x86sim` command to your terminal, and x86Sim updates itself from then on. You
can [read the script](build/release/install.sh) first, or
[download the AppImage](https://github.com/x86sim/x86sim/releases/latest) and run it yourself: it is one file.

**2. Open x86Sim** from the app menu, or type `x86sim`.

**3. Follow Setup.** It checks your computer, downloads iOS from Apple (about 8 GB, no Apple ID), and makes your first
iPhone.

[Getting started](docs/GETTING-STARTED.md) has the details, and covers Windows (WSL 2), NixOS and containers. Please read
[Apple's software and terms](#apples-software-and-terms) first.

## Real macOS and iOS

<img src="docs/screens/mac.webp" alt="macOS 27.3.1 on a MacBook Air in x86Sim's window on Linux, with Maps showing the Golden Gate Bridge" width="100%">

Simulators run a version of iOS made for simulators. x86Sim also runs **what Apple ships on the devices themselves**:
macOS with the Finder, Safari and forty of Apple's apps, or the iOS your customers have on their iPhone. It is not a
virtual machine, and needs no KVM.

<table>
<tr>
<td width="50%"><img src="docs/screens/iphone.webp" alt="A retail iPhone 14 with iOS 27.3.1, showing Maps, with the device's tools beside it"></td>
<td width="50%"><img src="docs/screens/ipad.webp" alt="A retail iPad mini with iPadOS 27.3.1 in landscape, showing Maps"></td>
</tr>
</table>

```sh
x86sim firmware fetch MacBookAir10,1          # macOS 27.3.1, straight from Apple
x86sim device create --retail --model "MacBook Air (M1)" "My Mac"
x86sim start "My Mac"
```

Or in the window: **Add device** › **Retail**. There is also an Apple Watch, an Apple TV and HomeView.

Retail devices are **experimental**. They want 16 GB of memory or more, and the App Store and protected video don't
work. **[Real macOS and iOS →](docs/RETAIL.md)**

## Build your app

Apple's compilers for Linux, the iOS SDK and x86Sim's stand-ins for Xcode's tools build your project where you are:

```sh
x86sim dev setup              # install the tools, once
x86sim dev run ~/src/MyApp    # build, install and open it on a device
```

| | |
|---|---|
| **Apple** | Xcode projects and workspaces, Swift packages, SwiftUI, UIKit, Metal, widgets and extensions, CocoaPods, Carthage, XcodeGen, Tuist |
| **Cross-platform** | React Native and Expo, Flutter, Kotlin Multiplatform, .NET for iOS and MAUI, Capacitor, Ionic, Cordova, NativeScript |
| **Rust and games** | Tauri, Dioxus, Bevy, Unity, Godot |

You can put the app on a real iPhone, send it to TestFlight, and build Mac apps too. The SDK comes from Apple's Xcode
download, with a free Apple ID. **[Building apps →](docs/BUILDING-APPS.md)**

## Test and debug

| | |
|---|---|
| **XCTest and XCUITest** | `x86sim test` runs your test bundles, on several devices at once, with JUnit reports and videos of failures |
| **Breakpoints** | LLDB, with Swift values |
| **Network** | Every request of your app, HTTPS too, with no proxy. Answer with mocks, or pretend to be offline |
| **Web Inspector** | WebKit's own, for Safari and your app's web views |
| **Accessibility** | Inspect any element, and audit a screen for missing labels, contrast and text size |
| **Performance** | A CPU profiler, slow motion, and exact-time screen recordings |
| **Hardware** | Location and routes, push, Face ID, camera, motion, Bluetooth, NFC, ARKit, game controllers |
| **CI** | A GitHub Action, and the same steps for GitLab. No Mac runners, no KVM |

**[Testing →](docs/TESTING.md)** · **[Debugging →](docs/DEBUGGING.md)** · **[CI →](docs/CI.md)**

## Let an AI agent use it

<img src="docs/screens/agent.webp" alt="An agent's view of an iPhone: the screen as a list of elements with references, beside the screen itself" width="100%">

x86Sim gives a coding agent the screen as text and lets it tap, type and check the result, without a screenshot at each
step. More than 120 tools cover the loop from building the app to reading its crash report.

```sh
claude mcp add x86sim -- ~/.local/share/x86sim/x86sim.AppImage mcp
```

Any MCP client works, and so does a plain shell. Several agents can share a pool of devices, and you can watch or take
over at any time. **[For AI agents →](docs/AGENT-TOOLS.md)**

## Share a device

Send a colleague a link, and they see your device live in their browser, on a computer or a phone. Let them watch, or let
them use it. **[Sharing →](docs/SHARING.md)**

## Every device

<img src="docs/screens/devices.webp" alt="x86Sim's Devices page: an Apple Watch, an iPhone, an iPhone Duo and a MacBook Air with their live screens, and the devices that are off below them" width="100%">

| Simulators | Models |
|---|---|
| **iPhone** | iPhone 11 to iPhone 18 Pro Max, and the folding iPhone Duo |
| **iPad** | iPad, iPad mini, iPad Air, iPad Pro |
| **Apple TV** | Apple TV 4K |
| **Apple Watch** | Series 9 to 12, SE 3, Ultra 2 to 4 |
| **Apple Vision Pro** | At 4K or 1080p |

These run version 27 of iOS, iPadOS, tvOS, watchOS and visionOS. The **Versions** page lists the other releases Apple
offers.

| Retail devices (experimental) | System | Download | On disk |
|---|---|---|---|
| **MacBook Air (M1)** | macOS 27.3.1 | 13.7 GB | about 30 GB |
| **iPhone 14** | iOS 27.3.1 | 10.9 GB | about 22 GB |
| **iPad mini** (6th generation) | iPadOS 27.3.1 | 10.6 GB | about 21 GB |
| **Apple Watch Series 9** | watchOS 27.3.1 | 5.0 GB | about 12 GB |
| **Apple TV 4K** (3rd generation) | tvOS 27.3.1 | 5.0 GB | about 13 GB |
| **Apple HomeView** | HomeView Software 27.3.1 | 7.4 GB | about 14 GB |

<table>
<tr>
<td width="50%"><img src="docs/screens/duo.webp" alt="The folding iPhone Duo half open in 3D, with its hinge controls beside it"></td>
<td width="50%"><img src="docs/screens/vision-pro.webp" alt="An Apple Vision Pro showing its Home View in a room"></td>
</tr>
<tr>
<td width="50%"><img src="docs/screens/apple-tv.webp" alt="A retail Apple TV 4K with tvOS 27.3.1 and its Siri Remote on screen"></td>
<td width="50%"><img src="docs/screens/apple-watch.webp" alt="A retail Apple Watch Series 9 with watchOS 27.3.1"></td>
</tr>
</table>

## Requirements

| | |
|---|---|
| **System** | x86-64 Linux with glibc 2.39 or newer: Ubuntu 24.04, Debian 13, Fedora 40, Arch, or later. NixOS, WSL 2, containers and Firecracker VMs [work too](docs/GETTING-STARTED.md#windows) |
| **Kernel** | 6.11 or newer recommended. On Ubuntu 24.04: `linux-generic-hwe-24.04` |
| **Processor** | Any PC of the last decade (SSE4.1, POPCNT, CX16) |
| **Graphics** | A GPU with a Vulkan driver: NVIDIA, AMD or Intel. Without one, devices draw on the CPU |
| **Memory** | 8 GB, better 16. For retail devices 16 GB, better 32 |
| **Disk** | 45 GB free while iOS downloads and unpacks |

`x86sim check` tells you what is missing and how to get it.

## What doesn't work yet

- **App Store apps.** They are encrypted for the device they were bought on. x86Sim doesn't remove that and refuses them.
  Use a development, ad-hoc or enterprise build.
- **Retail devices:** XCTest, app commands, the screen as text, LLDB and network capture work on the retail iPhone and
  iPad. The Apple TV, Watch and Vision Pro have the app commands, the screen as text and network capture; the
  Mac has the app commands and the screen as text.
- **Parts of Instruments:** there is no Allocations, Leaks, memory graph or view debugger.
- **Apple Pencil, external displays and CarPlay.**
- **Apple Intelligence** needs a Mac to answer, as in Apple's own Simulator.

[Compared with Apple's Simulator](docs/PARITY.md), feature by feature.

## How it works

Apple's programs run unmodified. x86Sim provides what is around them:

- **A translator** turns their ARM code into x86-64 code, mostly ahead of time, so devices start fast.
- **A system layer** answers their system calls on Linux: [Darling](https://github.com/darlinghq/darling) for simulators,
  a changed version of [iDroid](https://github.com/tiann/iDroid)'s `ikernel` for retail devices.
- **Metal on Vulkan** draws their graphics on your GPU.

There is no virtual machine and no Apple kernel. [Architecture](docs/ARCHITECTURE.md) has the full picture.

## Documentation

| | |
|---|---|
| **Start** | [Getting started](docs/GETTING-STARTED.md) · [Using x86Sim](docs/USAGE.md) · [Real macOS and iOS](docs/RETAIL.md) |
| **Develop** | [Building apps](docs/BUILDING-APPS.md) · [Testing](docs/TESTING.md) · [Debugging](docs/DEBUGGING.md) |
| **Automate** | [For AI agents](docs/AGENT-TOOLS.md) · [CI](docs/CI.md) · [Many devices on one computer](docs/LIMITS.md) · [JSON output](docs/JSON.md) |
| **Everything** | [All guides and the reference](docs/README.md) |

Questions, bugs and ideas are welcome in [Issues](https://github.com/x86sim/x86sim/issues).

## Building from source

Everything builds on Linux:

```sh
git lfs install                                  # Darling's ICU keeps its data in Git LFS
git config --global url.https://github.com/.insteadOf git@github.com:   # only without an SSH key on GitHub
git clone https://github.com/x86sim/x86sim.git
cd x86sim
make submodules
cp x86sim.env.example x86sim.env

make darling-install                             # the simulators' system layer; asks for sudo
make mtlvk                                       # Metal on Vulkan
(cd tools/launcher && cargo build --release)     # the x86sim program and the hub's server
cli/x86sim build arm64jit                        # the translator
make retail                                      # optional: retail devices and macOS
cli/x86sim open                                  # open the hub
```

[Developing x86Sim](docs/DEVELOPMENT.md) lists the dependencies and shows you around.

## Apple's software and terms

**x86Sim contains no Apple software and redistributes none.** Simulators and device firmware download from Apple's public
servers to your own computer, and SDK pieces come from your own copy of Xcode.

**Apple's license agreements allow its SDKs, simulators and operating systems only on Apple-branded computers.** Running
them on any other PC is outside Apple's terms. That is your decision to make.

**If you publish apps** or run a commercial service with x86Sim, read the Apple Developer Program License Agreement too.
To be completely safe, develop and test with x86Sim, and build your releases on Apple hardware or a macOS CI or build
service (Xcode Cloud, GitHub Actions macOS runners, Codemagic, Bitrise and others). `x86sim dev ship` and the other
publishing commands say this and ask you to accept the risk before they go on.

*This is not legal advice.*

## License and credits

x86Sim is free software under the [GNU General Public License v3.0 or later](LICENSE). Bundled components keep their own
licenses, listed in [NOTICE](NOTICE). [TRADEMARKS.md](TRADEMARKS.md) covers using the x86Sim name.

x86Sim stands on the work of these projects, and thanks their authors:

| Project | What it does here |
|---|---|
| [Darling](https://github.com/darlinghq/darling) ([fork](https://github.com/x86sim/darling)) | macOS's system layer on Linux, in which every simulator runs |
| [dynarmic](https://github.com/azahar-emu/dynarmic) ([fork](https://github.com/x86sim/dynarmic)) | Translates ARM code for every device |
| [metal2vulkan](https://github.com/steelbrain/metal2vulkan) ([fork](https://github.com/x86sim/metal2vulkan)) | Metal on Vulkan, every device's graphics |
| [iDroid](https://github.com/tiann/iDroid) | The stand-in for Apple's kernel under retail devices. x86Sim uses its own changed version, which the iDroid project does not make, test or support |
| [reims-vgpu](https://github.com/steelbrain/reims-vgpu) | The graphics device of retail devices |
| [omarchy-apple-dev](https://github.com/joshuaswarren/omarchy-apple-dev) | The app toolchain that `x86sim dev` derives from |
| [AssetKit](https://github.com/joshuaswarren/AssetKit) ([fork](https://github.com/x86sim/AssetKit)) | Compiles asset catalogs |
| [vrooom](https://github.com/google/vrooom) ([fork](https://github.com/x86sim/vrooom)) | Vulkan on the CPU |
| [WebKit](https://webkit.org) | The Web Inspector |
| [rcodesign](https://github.com/indygreg/apple-platform-rs) | Signs apps without a Mac |
| [ipsw](https://github.com/blacktop/ipsw), [7-Zip](https://www.7-zip.org) | Unpack Apple's downloads |
| [astcenc](https://github.com/ARM-software/astc-encoder), [lzfse](https://github.com/lzfse/lzfse) | Texture and compression formats |

Much of x86Sim's work on these has gone back upstream: Darling and metal2vulkan have merged its fixes, and Darling now
uses x86Sim's forks of dynarmic and AssetKit.

<sub>Apple, Mac, MacBook Air, iPhone, iPad, Apple TV, Apple Watch, Apple Vision Pro, HomeView, macOS, iOS, iPadOS, tvOS,
watchOS, visionOS, Xcode and Metal are trademarks of Apple Inc. x86Sim is not affiliated with or endorsed by Apple.</sub>
