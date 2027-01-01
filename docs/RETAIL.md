# Real macOS and iOS

Simulators run a version of iOS made for simulators. x86Sim can also run **the systems Apple ships on real devices**,
unmodified: macOS on a MacBook Air, iOS on an iPhone, and four more. They live in the same hub, beside your simulators.

<img src="screens/mac.webp" alt="macOS 27.3.1 in x86Sim's hub on Linux: Maps showing the Golden Gate Bridge on a MacBook Air" width="100%">

> [!NOTE]
> Retail devices are **experimental**. They are newer than the simulators and need more memory and disk, and
> [some things don't work yet](#what-doesnt-work-yet).

- [The devices](#the-devices)
- [Start one](#start-one)
- [Using the Mac](#using-the-mac)
- [Using the iPhone and iPad](#using-the-iphone-and-ipad)
- [The Watch, the TV and HomeView](#the-watch-the-tv-and-homeview)
- [What doesn't work yet](#what-doesnt-work-yet)
- [Questions](#questions)
- [Under the hood](#under-the-hood)

## The devices

| Device | System | Download | On disk |
|---|---|---|---|
| **MacBook Air (M1)** | macOS 27.3.1 | 13.7 GB | about 30 GB |
| **iPhone 14** | iOS 27.3.1 | 10.9 GB | about 22 GB |
| **iPad mini** (6th generation) | iPadOS 27.3.1 | 10.6 GB | about 21 GB |
| **Apple Watch Series 9** | watchOS 27.3.1 | 5.0 GB | about 12 GB |
| **Apple TV 4K** (3rd generation) | tvOS 27.3.1 | 5.0 GB | about 13 GB |
| **Apple HomeView** | HomeView Software 27.3.1 | 7.4 GB | about 14 GB |

Each comes straight from Apple to your computer. Several devices of one kind share its system on disk; each adds only
what it writes. While a system is prepared, the download and the result are both on disk, so have room for both: 44 GB
for the Mac, 33 GB for the iPhone.

**Memory:** plan for 16 GB, better 32. An iPhone uses about 5 GB while it runs, and gives some of that back when idle.
The first start of a new iPhone or iPad takes 7 to 8 GB, that of a Vision Pro 9, and that of a Watch, an Apple TV or a
HomeView 4 to 6, and that of a Mac with some apps open 12.

## Start one

**In the hub:** **Add device** › **Retail**, pick a device, and press **Download**.

**In a terminal:**

```sh
x86sim firmware fetch MacBookAir10,1
x86sim device create --retail --model "MacBook Air (M1)" "My Mac"
x86sim start "My Mac"
```

```sh
x86sim firmware fetch iPhone14,7
x86sim device create --retail --model "iPhone 14 (retail)" "My iPhone"
x86sim start "My iPhone"
```

The other names are `iPad14,1`, `Watch7,1`, `AppleTV14,1` and `HomeAccessory17,1`. The first start of a new device takes
a few minutes while the system settles in. Later ones take from half a minute to a minute.

To free the space, delete the device, then its system: `x86sim firmware delete iPhone14,7`.

## Using the Mac

It is a whole Mac: the Finder, the Dock, Spotlight, System Settings, and forty of Apple's apps, among them Safari, Maps,
Notes, Photos, Terminal and TextEdit.

- **Signing in.** The user is **Darwin**, and the password is `darwin`.
- **Mouse.** Hover, click, right-click, drag and scroll work as they do on a Mac. The cursor is macOS's own, and it
  moves without delay because your browser draws it.
- **Keyboard.** The left Ctrl is Command, so Ctrl+C copies. The right Ctrl is Control.
- **Video.** H.264, HEVC, VP9 and AV1 play on your GPU, if your system's FFmpeg supports it.
- **Sound** plays in the hub.
- **In a terminal,** `x86sim --phone "My Mac" pointer click`, `type`, `key` and `screenshot` drive it.

To build a Mac app on Linux, see [Building apps](BUILDING-APPS.md#mac-apps).

## Using the iPhone and iPad

<img src="screens/iphone.webp" alt="A retail iPhone 14 running iOS 27.3.1 in x86Sim's hub, with Maps over San Francisco and the device's tools beside it" width="100%">

Nearly everything a simulator does works here, on the system your customers have:

- **Apps:** install an `.ipa` or `.app` that isn't encrypted, launch it, read its logs and crash reports.
- **Settings:** dark mode, text size, language, status bar, location, permissions, push notifications.
- **Debugging:** LLDB, network capture with mock answers, Web Inspector, memory warnings.
- **Hardware:** Face ID and Touch ID, shake, motion, haptics, NFC tags, ARKit sessions and background tasks for your app.
- **Finding problems:** the CPU profiler and the whole system log.
- **Testing:** XCTest and UI tests, accessibility audits, screen comparison, recorded flows.
- **AI agents:** the screen as text, and every action on it.
- **Copies:** clone, erase, saved states and pools.
- **A lighter device:** under Features, **Lean** switches off what most app tests never need, such as Siri, iCloud and
  widgets. It starts faster and takes about a quarter less memory. Everything can be switched back on.

## The Watch, the TV and HomeView

They start to their real home screens, with graphics and sound, and with their own controls: the Watch's Digital Crown
and side button, the TV's Siri Remote, HomeView's touchscreen. You can take screenshots and videos, and copy, save and
erase them, install and start your apps, and read the screen as text.

**A Watch pairs with an iPhone**, as on a simulator: `x86sim pair my-watch my-iphone`, then start both (`x86sim device
create --retail` makes one of each). Install an app on the iPhone and its Watch app follows by itself. The two can talk to
each other with WatchConnectivity. The first sync takes about half a minute. After it the iPhone's own Watch app shows the
Watch with its faces, settings and the Face Gallery, and notifications of a locked iPhone appear on the Watch.

## What doesn't work yet

- **The App Store and protected video.** They need keys that only Apple's hardware has. For the same reason the Weather
  widget stays empty.
- **Tests, Web Inspector and virtual hardware** (camera, Bluetooth, motion and so on) work on the iPhone and iPad only.
- **Apple Vision Pro** needs a GPU, shows one flat picture and has no sound or camera image. A click is a look and a
  pinch, `button home` the crown. The first start takes some minutes. The Home View opens by itself: wait for its icons.
  The crown opens and closes it, so a press before they are there closes it again. Three quick presses turn VoiceOver
  on, as on the real one, and then a click only selects; three more turn it off. Whenever something is drawn for the
  first time, the picture stands still for some seconds while its shaders are compiled. A click in that time can get
  lost or count as a long press, which lets you move the icons: click Done and try again. On WSL 2 the pause takes up to
  half a minute with a Dozen without x86sim/mesa#19. It needs about 6 GB of memory.

A command that isn't available says so at once.

## Parity

[Every command on every retail device](reference/RETAIL.md#parity), with what works and what doesn't.

## Questions

**Should I use a simulator or a retail device?** A simulator for daily work: it starts faster and uses less memory.
A retail device to see your app on the system people really have, or when you need macOS.

**Is this virtualization?** No. There is no virtual machine and no Apple kernel. Apple's programs run as ordinary Linux
processes, and x86Sim answers their system calls and translates their ARM code. It does not use KVM.

**Can I use my Apple Account on it?** Don't count on it. Services that check for real Apple hardware refuse.

**May I?** Apple's license allows macOS and iOS only on Apple-branded computers. See
[Apple's software and terms](../README.md#apples-software-and-terms).

## Under the hood

Retail devices run on a changed version of [iDroid](https://github.com/tiann/iDroid)'s `ikernel`, a clean-room stand-in
for Apple's kernel, and draw through [reims-vgpu](https://github.com/steelbrain/reims-vgpu) on Vulkan. The iDroid project
doesn't make, test or support x86Sim's version.

The [reference](reference/RETAIL.md) explains each part:
[GPU](reference/RETAIL.md#gpu) ·
[Video](reference/RETAIL.md#video) ·
[A Mac's mouse](reference/RETAIL.md#a-macs-mouse) ·
[Jetsam](reference/RETAIL.md#jetsam) ·
[Memory overhead](reference/RETAIL.md#memory-overhead) ·
[Saved translations](reference/RETAIL.md#saved-translations) ·
[Network, sound, apps](reference/RETAIL.md#network-sound-apps) ·
[x86Sim's guest parts](reference/RETAIL.md#x86sims-guest-parts) ·
[Measurements](reference/RETAIL.md#measured-wsl-2-14-cores-23-gb-intel-igpu-through-mesa-dozen)
