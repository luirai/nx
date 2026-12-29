<div align="right">

[简体中文](README.md) · **English**

</div>

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/nx-mark-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/nx-mark-light.png">
  <img src="docs/images/nx-mark.png" width="76" alt="nx">
</picture>

<h1>nx</h1>

<p><strong>Multi-agent usage & quota · account pool relay · automatic continuation · phone remote control</strong></p>

<p>A single-file app that lives in your system tray: every account's quota at a glance, automatic account switching with task continuation when a quota runs out, and full control of your PC from your phone browser when you are away.</p>

<p>
  <a href="https://github.com/luirai/nx/releases/latest/download/ChatGPTnx.exe"><b>Download ChatGPTnx.exe</b></a>
  &nbsp;·&nbsp;
  <a href="ChatGPTnx-v0.1.0.html">Offline demo (no install)</a>
  &nbsp;·&nbsp;
  <a href="USAGE.md">User Guide (Chinese)</a>
  &nbsp;·&nbsp;
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p>
  <img src="docs/images/badges/platform.svg" alt="Supported operating systems" height="20">
  &nbsp;
  <img src="docs/images/badges/version.svg" alt="Current release" height="20">
</p>

<br>

| Account pool · handoff | All accounts · switch vendor | Usage detail · switch vendor |
| :---: | :---: | :---: |
| <img src="docs/images/home.gif" width="260" alt="Account pool home: active account, next up, handoff confirmation"> | <img src="docs/images/quota.gif" width="260" alt="All accounts: combined quota and vendor switching"> | <img src="docs/images/usage.gif" width="260" alt="Usage detail: vendor switching and trends"> |

| QR pairing · three routes | Phone remote · touch control | Switching windows on the phone |
| :---: | :---: | :---: |
| <img src="docs/images/pairing.gif" width="260" alt="Remote connection: QR pairing over three routes"> | <img src="docs/images/remote-control.gif" width="260" alt="Phone remote: touchpad, zoom bar, keyboard input"> | <img src="docs/images/window-switch.gif" width="260" alt="Switching app windows from the phone"> |

</div>

> The desktop interface, mobile remote, and offline demo are presented in Chinese.

<p align="center">
  <a href="#1-multi-agent-usage--quota">Usage & Quota</a> ·
  <a href="#2-account-pool--quota-relay">Account Pool & Relay</a> ·
  <a href="#3-tasks-continue-after-the-switch">Continuation</a> ·
  <a href="#4-phone-remote-real-control-not-screen-mirroring">Phone Remote</a> ·
  <a href="#5-interface-design">Design</a> ·
  <a href="#6-security--migration">Security</a> ·
  <a href="#quick-start">Quick Start</a>
</p>

---

## Why nx

Working across multiple AI accounts means repeating three chores every day:

1. **Watching quotas** — logging in account by account to see what is left and when it resets;
2. **Switching accounts** — a task dies mid-run at the quota limit, and you manually swap accounts, reopen the conversation, and type "continue";
3. **Being away from the PC** — a task is stuck or needs a switch, and all you can do is wait until you are back at your desk.

nx folds all three into one tray panel, plus your phone.

---

## 1. Multi-Agent Usage & Quota

Every agent running on your machine — how much it used, how much is left — read periodically by nx in the tray, visible the moment the panel opens. Both the all-accounts page and the usage detail page carry a vendor switcher at the top: tap an icon to see that vendor's accounts and usage.

| Platform | What you see |
| :--- | :--- |
| ChatGPT / Codex | Per-account 5-hour and weekly quota left, reset countdowns, membership expiry, token usage |
| Antigravity | Current account quota (via the locally signed-in agy) |
| Claude Code / Gemini CLI / GitHub Copilot | Account detection and local usage; quota where the platform exposes it |
| OpenCode / ZCode / DSH | Local usage and plan windows; input, cache hits, and output counted separately |
| DeepSeek / Moonshot | API balance and official wallet, per currency |

- **All accounts**: combined quota on one screen; switch vendor to see each account's remaining quota and reset times.
- **Usage detail**: totals across platforms; switch vendor for its accounts, model distribution, and daily trend, with switchable ranges.
- **Subscription cost**: import a billing period to see API-equivalent value, amount paid, and the difference.
- Paired phones see the full pool quota and can refresh queries too.

<div align="center">

| All accounts · switch vendor | Usage detail · switch vendor |
| :---: | :---: |
| <img src="docs/images/quota.gif" width="260" alt="Switching vendors on the all-accounts page"> | <img src="docs/images/usage.gif" width="260" alt="Switching vendors on the usage detail page"> |

</div>

## 2. Account Pool & Quota Relay

- **Whole pool at a glance**: 5-hour and weekly remaining quota, reset countdowns, and membership expiry for every account, visible the moment the tray panel opens.
- **Next account**: pin the next handoff target — the panel, manual switching, and automatic relay all read the same choice. Unpinned, nx ranks by quota.
- **Automatic relay**: when a quota runs out (including hitting 0%), nx verifies the target's sign-in and quota, then switches. If the first choice fails verification, it checks one fallback in the same round.
- **Recovery relay**: reserve an exhausted account to switch back automatically once its quota recovers and verifies; combinable with a pinned next account.
- **Warm-up**: while a desktop task runs, nx sends one short request on a standby Plus account to start its 5-hour window early, so the window is already ticking when its turn comes.
- **Model-aware selection**: if the current account cannot use the selected model, nx tries an available Pro first, then Plus; rejections are remembered for 24 hours, with at most two such switches per conversation in 10 minutes.
- **Yields to other tools**: if another tool is selecting accounts itself, nx goes read-only and says so, then resumes when the conflict clears.
- **Isolated sign-in**: adding or re-signing-in accounts happens in a dedicated window with instant quota refresh, while your active session keeps running; switch immediately or stay on the current account.

<div align="center">

<img src="docs/images/home.gif" width="260" alt="Account pool home: next account and handoff confirmation">

</div>

## 3. Tasks Continue After the Switch

Switching credentials is the easy half; resuming the interrupted task is the work. After verifying the new account, nx:

- uses the desktop app's native **Continue**, or sends your configured continuation prompt;
- resumes **Codex terminal** sessions with the native resume command and full local history — terminals reading the standard `~/.codex/auth.json` follow the relay with zero configuration;
- in **Orca** collaboration windows, sends exactly one continuation prompt only when it can identify a single eligible idle conversation, skipping orchestration tasks and external bot sessions;
- records every continuation with progress, result, and retry, and opens the original task on click.

## 4. Phone Remote: Real Control, Not Screen Mirroring

Scan to pair, and your phone browser becomes the remote — **no app to install**.

|  | Typical screen mirroring / remote | nx phone remote |
| :--- | :--- | :--- |
| View | Whole screen, windows mixed together | **Single-window control**, file picker follows |
| Input | Keystroke-by-keystroke, CJK text scrambles | **Local draft, sent as one block**; voice to draft |
| Accounts | Controls the PC, not the quota | **Quota, switching and continuation on the phone** |
| Connection | One channel; a drop ends the session | **Three routes, automatic failover**, no key replay |
| Contention | Phone and desktop fight for input | **Desktop first**; control resumes ~2s after you stop |

<div align="center">

| QR pairing · three routes | Phone remote · touch control | Switching windows on the phone |
| :---: | :---: | :---: |
| <img src="docs/images/pairing.gif" width="260" alt="Remote connection: QR pairing over three routes"> | <img src="docs/images/remote-control.gif" width="260" alt="Phone remote: touchpad, zoom bar, keyboard input"> | <img src="docs/images/window-switch.gif" width="260" alt="Switching app windows from the phone"> |

</div>

### What you control

- **Single window or full display**: control one application window, or a whole monitor with multi-display switching; repeated window switches stay connected and in sync with the desktop.
- **Grab to switch**: one window per app in the picker — slide the target to the center and grab it to take control; flick the bottom bar to jump between recent windows.
- **System file picker following**: during single-window control, file pickers opened by the target window appear on your phone automatically; confirming or canceling returns to the original window with zoom and control mode intact.
- **Account management from the phone**: check pool quotas, switch accounts, and toggle post-switch continuation without opening the screen stream first.

### How you control it

- **Dedicated touchpad**: one finger moves the cursor, tap to click, long-press or two-finger tap to right-click, two-finger swipe to scroll; tap and pinch directly on the picture. Portrait stacks picture over touchpad; landscape splits side by side.
- **Zoom bar**: hold the bar between picture and touchpad and slide sideways to zoom smoothly around the cursor, with the magnification shown live; drag vertically to adjust the split, double-tap to cycle ratios.
- **Real text input**: compose with your phone IME in a local draft — candidate selection and backspace never touch the PC — then send the finished text into the focused window in one go. Voice input lands in the same editable draft first.
- **Shortcuts and phrases**: an Fn layer with customizable key combinations and quick phrases, including terminal keys like Ctrl+C and Enter.
- **File upload** from phone to PC.
- **Desktop-first input**: touching the PC mouse or keyboard instantly pauses phone control; after about two seconds of desktop idle, the connected phone resumes automatically.

### Quality and routes

- **HD streaming**: large frames are split for transport, zoomed regions refresh at device pixel density, still frames are PNG-sharpened, and your quality choice is remembered.
- **Three routes with automatic failover**:
  | Route | Best for | Mechanism |
  | :--- | :--- | :--- |
  | Self-hosted cloud relay | Public, campus, or cellular networks | HTTPS with end-to-end encrypted payloads; [deploy it yourself](tools/nx-relay/README.md), the cloud only sees ciphertext |
  | Tailscale private network | Both devices on the same virtual network | WebRTC encrypted direct connection after cloud pairing; keeps working if the relay drops |
  | Wi-Fi | Trusted LAN | Low-latency local connection (plaintext HTTP, trusted networks only) |
- After cloud pairing, the phone prefers LAN, then private-network direct connections; if the main route drops while a backup is ready, it fails over without replaying unconfirmed keys or clicks.
- **Pair once, reconnect anytime**: QR codes live for two minutes and pairing is approved on the PC; after restarts or updates, reopening the same URL in the same browser reconnects. Removing a device revokes it immediately; pairing keys are DPAPI-encrypted on the PC.

## 5. Interface Design

nx is built on a design system, not a utilitarian skin — desktop and mobile share one token set:

- **Liquid frosted glass or solid** materials, each in light and dark; panel corners adapt to Windows display scaling with complete frosted-window corner clipping.
- **312×458 tray panel** tuned for a glance: active account, both quotas, and the next handoff are all on the first screen — no scrolling, no drilling in.
- **One token source** (`src/ui/tokens.css`) for color, type scale, spacing, shadow, and radius: 16px card radius, rows and controls always at height × 3/8, four surface layers (card / nested / field / floating) separated by 1px inner edges, shadows reserved for floating surfaces.
- **On the phone**: top-arc dock with dynamic search, two-way fullscreen entry, nebula ambience, and landscape/split layouts shaped around thumb reach.
- **Measured motion**: 120ms press, 220ms UI, 300ms sheets, one spring curve, honoring reduced-motion settings.
- **No layout jumps**: toasts, countdowns, and QR-expiry overlays render in place without changing scroll range; returning to a page restores expansion state, scroll position, and focus.
- **Demo equals product**: the [offline demo](ChatGPTnx-v0.1.0.html) shares the desktop panel's components, so you can try the full interface in light and dark without installing.

<div align="center">

| Confirm handoff | Continuation history | Passwords & 2FA | Updates |
| :---: | :---: | :---: | :---: |
| <img src="docs/images/handoff-confirm.png" width="210" alt="Confirm active and next accounts"> | <img src="docs/images/continue-history.png" width="210" alt="Continuation times, results, retry"> | <img src="docs/images/account-security.png" width="210" alt="Password, authenticator, live code"> | <img src="docs/images/version-update.png" width="210" alt="Current version and release notes"> |

</div>

## 6. Security & Migration

- **Local DPAPI encryption**: login credentials, saved passwords, 2FA secrets, and paired-device keys are encrypted by Windows DPAPI and stored locally.
- **Password & 2FA vault**: live TOTP codes (30-second refresh, turning red near expiry), authenticator binding by QR image or screenshot, bulk import from Google Authenticator transfer codes, and email-matched bulk credential completion; the re-sign-in page carries that account's own vault card.
- **Whole-vault migration**: password-encrypted `.nxbackup` archives (AES-256-GCM, PBKDF2-HMAC-SHA256 with 600,000 iterations) move accounts, nicknames, membership, usage, and settings to a new PC; single-account credentials import/export separately.
- **Smooth upgrades**: first launch discovers the previous installation and copies accounts, settings, usage, and continuation history, leaving the old folder untouched.
- **Redacted diagnostics**: one-click export of a sanitized diagnostic report for bug reports.

---

## Quick Start

| Component | Requirement |
| :--- | :--- |
| Operating system | Windows 10 / 11 (64-bit) |
| Desktop client | A supported desktop app with at least one signed-in account |
| Runtime | WebView2 Runtime |

1. **Download and run**: [ChatGPTnx.exe](https://github.com/luirai/nx/releases/latest/download/ChatGPTnx.exe); pick a program folder on first launch, then open nx from the system tray.
2. **Add accounts**: sign in inside the isolated window, then choose **Done** or **Switch to this account**.
3. **Enable relay**: switch manually via **Next account**, or turn on automatic relay and task continuation in Settings.
4. **Pair your phone**: open **Remote**, pick a route, scan the QR code, approve on the PC.
5. **Stay updated**: check and install releases under **Settings → About → Version update**; accounts, usage, and settings are preserved.

> Upgrading from 2.3.2 or earlier, or if an old version rejects the release URL: quit from the tray, then replace only `ChatGPTnx.exe` in the original folder and keep all other files.

See the [User Guide](USAGE.md) (Chinese) for details and the [Changelog](CHANGELOG.md) for version history.

## Building from Source

```cmd
cd rust
cargo build --locked --release -p nx-desktop
```

See [rust/README.md](rust/README.md) for single-file build instructions and [docs/DESIGN.md](docs/DESIGN.md) for the design system.

<div align="center">

[Latest Release](https://github.com/luirai/nx/releases/latest) · [Offline Demo](ChatGPTnx-v0.1.0.html) · [User Guide (Chinese)](USAGE.md) · [Self-Hosted Relay](tools/nx-relay/README.md) · [Changelog](CHANGELOG.md) · [Issues](https://github.com/luirai/nx/issues) · [MIT License](LICENSE)

</div>
