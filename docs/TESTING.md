# Testing

Run your XCTest and XCUITest suites, check your screens, and start every run from the same place.

- [Run your tests](#run-your-tests)
- [Faster, and on several devices](#faster-and-on-several-devices)
- [When a test fails](#when-a-test-fails)
- [Accessibility](#accessibility)
- [Start from a known device](#start-from-a-known-device)
- [Compare screens](#compare-screens)
- [Tests without code](#tests-without-code)
- [Differences from Xcode](#differences-from-xcode)

Everything on this page works on a [retail iPhone or iPad](RETAIL.md) too. Its tests have to be built for a real device.

## Run your tests

With a project on this computer:

```sh
x86sim test work --spm MyPackage                    # a Swift package
xcodebuild test -scheme MyApp \
  -destination 'platform=iOS Simulator,name=work'   # an Xcode project, with x86Sim's xcodebuild
```

With tests that are built already, here or on a Mac:

```sh
x86sim test work --xctestrun MyApp.xctestrun
x86sim test work --app MyApp.app                                       # unit tests inside the app
x86sim test work --ui-test-runner MyAppUITests-Runner.app --app MyApp.app
```

XCTest comes from your copy of Xcode: [set it up once](BUILDING-APPS.md#set-up).

**Only some tests:** `--only-testing MyAppTests/LoginTests/testBadPassword`, or `--skip-testing`.

**What you get:** the log as it runs, a summary with file and line for each failure, `results.json` and `junit.xml`.
Add `--result-bundle R.xcresult` for the result bundle Xcode and its tools read, and `--coverage` for code coverage.
The command exits with 0 when everything passed.

Test plans, retries, time limits, performance baselines, Swift Testing and Appium all work. See the
[reference](reference/TESTING.md#tests-xctest-xcuitest).

## Faster, and on several devices

```sh
x86sim test work --xctestrun F.xctestrun --parallel-testing       # on copies of the device, as Xcode does
x86sim test work --xctestrun F.xctestrun --also-on "iPad Pro"     # the same tests on two devices at once
x86sim test --xctestrun F.xctestrun --shards 3                    # one run spread over a pool of three
```

`--shards` uses devices that are already running, so nothing has to start first:
[device pools](LIMITS.md#device-pools).

## When a test fails

A failed UI test keeps a screen recording. `--no-screen-recording` keeps a screenshot instead, and runs lighter.

### Captures

Add `--capture-on-failure DIR` to keep everything about each failure: the screen, the last seconds of video, the screen
as text, the app's log and the state of the device, with a web page that lists them all.

For something you found by hand:

```sh
x86sim capture work --app com.example.myapp --label "login hangs" --out bug-123
```

Its summary says when the screen stood still or kept going round the same few screens. Ask the same of any recording:

```sh
x86sim capture check recording.mp4
```

[What is in a capture](reference/TESTING.md#captures-on-failure)

## Accessibility

```sh
x86sim ax-audit work                  # check the app in front
x86sim ax-audit work --dynamic-type   # and at the largest text size
```

The audit finds missing labels, touch targets that are too small, weak contrast, text that is cut off, and controls
VoiceOver can't reach. Each finding comes with a fix.

In the hub, open **Accessibility** on a device's page. **Inspect** shows what VoiceOver sees in any element you click,
and **Run audit** marks the problems on the screen.

## Start from a known device

`x86sim env` sets up a device in one go:

```sh
x86sim env work --appearance dark --content-size large --language fr-CA --locale fr_CA \
  --status-bar time=9:41,batteryLevel=100 --location 48.8584,2.2945 --grant photos=com.example.myapp
x86sim env work --file test-env.toml --restart    # the same, from a file
```

**Saved devices** skip the setup altogether. Log in once, save the device, and start each run from there:

```sh
x86sim stop work
x86sim saved save work logged-in
x86sim test --from-saved logged-in --xctestrun F.xctestrun    # a fresh copy for this run, deleted after
```

## Compare screens

```sh
x86sim compare work baselines/home.png --record-missing       # the first time: save the baseline
x86sim compare work baselines/home.png --diff home-diff.png   # later: pass or fail, with a picture of what changed
```

Set a tolerance with `--threshold 0.1%`, and leave out what always changes with `--mask-element "Last updated"`.

## Tests without code

A **flow** is a short file of steps. Record one by using the device, then run it any time:

```sh
x86sim --phone work flow record start --app com.example.myapp
# ... use the app ...
x86sim --phone work flow record stop login
x86sim --phone work flow run login --junit report.xml
```

```toml
[setup]
app = "com.apple.Preferences"

[[steps]]
tap = "General"
[[steps]]
expect = { target = "About", timeout = 5 }
```

When a long flow fails, `flow shrink` finds the shortest one that still does.
[Everything a flow can do](reference/AGENT-TOOLS.md#flows)

**Rules** hold all through a flow, not only where a step looks:

```toml
[[rules]]
name = "one charge per tap"
at_most = 1
of = { request = "POST /charge" }
per = { tap = "Pay" }
```

Put them in the flow, or in a file for all your flows: `flow run login.toml --rules rules.toml`.
[What a rule can say](reference/AGENT-TOOLS.md#rules)

**Disturb a flow** to see whether your app forgets things: the same steps again, with the app left, the phone locked or
turned, or a large text size after each one.

```sh
x86sim --phone work flow run login --disturb all
```

It says which disturbance made a difference and after which step.
[The disturbances](reference/AGENT-TOOLS.md#disturbances)

**Vary the replies** of your servers to find what only some timing shows, such as a payment sent twice:

```sh
x86sim --phone work flow run pay --rules rules.toml --vary-replies 20
```

With `--shards 3` the runs are spread over three devices of a [pool](LIMITS.md#device-pools); `--disturb` and `walk` take it
too. Each run delays the app's requests in another way, and a failing one can be made again by its number.
[How it works](reference/AGENT-TOOLS.md#varied-replies)

**Maestro tests** run as they are, one file or a whole folder:

```sh
x86sim --phone work flow run .maestro/login.yaml -e USERNAME=ann
x86sim --phone work flow run .maestro --include-tags smoke --junit report.xml
```

Install your app first (`x86sim install work MyApp.app`). Maestro itself is not needed. Tests with JavaScript need Node.
[What works and what differs](reference/TESTING.md#maestro-flows)

**Look for crashes without writing anything.** `walk` taps through every screen of an app and fails when it crashes:

```sh
x86sim --phone work walk com.example.myapp
```

It prints the command that writes the shortest way to the crash as a flow. With `--rules rules.toml` it also checks your
[rules](reference/AGENT-TOOLS.md#rules) after every tap, and it reports pages nobody can leave. `--inputs` gets it past a
login.

What it found becomes your first tests, and shows what the next build changed:

```sh
x86sim walk tests com.example.myapp.map.json -o flows     # a flow per screen
x86sim walk diff old.map.json new.map.json
```
[Walking an app](reference/AGENT-TOOLS.md#walking-an-app)

## Differences from Xcode

Results match Xcode's on x86Sim's test projects, on iPhone, iPad, Apple TV, Apple Watch and Vision Pro. What still differs
is in the timing and in details of the output, and is
[listed in full](reference/TESTING.md#differences-from-xcode). StoreKit configuration files are not supported yet: tests
that use one run without it.

**In CI:** [Running in CI](CI.md). **More:** the [test reference](reference/TESTING.md).
