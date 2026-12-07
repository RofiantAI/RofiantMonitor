<div align="center">

<img src="assets/logo-large.png" alt="Rofiant logo" width="96">

# Rofiant

**Find out why your PC just lagged.**

A task manager and optimizer for Linux that explains problems in plain English.

[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-f7f7f7?labelColor=242424)](LICENSE)
![Platform: Linux](https://img.shields.io/badge/platform-Linux-f7f7f7?labelColor=242424)
![Built with Rust and GPUI](https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-f7f7f7?labelColor=242424)

[Install](#install) | [What it can find](#what-it-can-find) | [Privacy](#privacy) | [Contributing](#contributing)

</div>

---

Most task managers show you numbers. By the time you open one, the lag is over and the numbers look normal.

Rofiant remembers the last minute. When your PC stutters, click **Find out why it lagged** and it looks back at what happened:

> ### Your PC ran short of memory
> 29.8 GB of 31.1 GB was in use. firefox was using the most, about 9.1 GB.
>
> Close that app, or some of its tabs or files, if you don't need them.

Try the fix, click **I tried that**, and Rofiant checks again.

> [!NOTE]
> Rofiant is new and still being tested. If it gets an answer wrong, please [open an issue](https://github.com/RofiantAI/RofiantMonitor/issues).

## Features

| Page | What you can do |
|---|---|
| **Overview** | Get a score for your PC, and see how it's doing, which apps are using the most, and why it lagged |
| **Processes** | Search, sort, pause and end what's running, and mark games Rofiant doesn't recognize |
| **History** | Look back at slowdowns Rofiant noticed by itself, and which app was using the most. It can notify you about them too. |
| **Optimize** | Check for settings slowing your PC down (like memory, screen and processor speed), change the power mode, switch to the fastest one while you play games, look after a laptop's battery, see what delays startup, and choose which apps open at login |
| **Storage** | See what's using your disk space, clear what's safe to, and find files you have more than once |
| **Settings** | Pick a light or dark theme, make everything bigger, and choose what each page shows |

There's no "RAM booster" or registry cleaner here. Every button does what it says.

## Install

You need a 64-bit Intel or AMD PC, a Linux version from 2022 or later, and a graphics driver that supports Vulkan.

Paste this into a terminal, then open **Rofiant** from your app menu:

```bash
curl -fsSL https://raw.githubusercontent.com/RofiantAI/RofiantMonitor/main/install.sh | sh
```

It installs for you only, without a password.

Or pick a file from the [latest release](https://github.com/RofiantAI/RofiantMonitor/releases/latest):

| File | For | How |
|---|---|---|
| `.deb` | Ubuntu, Debian and Mint | Double-click it, or run `sudo apt install ./rofiant-monitor-x86_64-linux.deb` |
| `.rpm` | Fedora | Double-click it, or run `sudo dnf install ./rofiant-monitor-x86_64-linux.rpm` |
| `.rpm` | openSUSE | Run `sudo zypper install --allow-unsigned-rpm ./rofiant-monitor-x86_64-linux.rpm` |
| `.AppImage` | Running it without installing | Allow it to run in its file properties, then double-click it |
| `.tar.gz` | Any Linux | Unpack it and run `install.sh` |

Rofiant tells you when there's an update and can install it for you.

<details>
<summary><b>Uninstall</b></summary>

<br>

If you used the command or the `.tar.gz`:

```bash
rm ~/.local/bin/rofiant-monitor ~/.local/share/applications/ca.rofiant.performance.desktop ~/.local/share/icons/hicolor/256x256/apps/ca.rofiant.performance.png
```

For the `.deb`, run `sudo apt remove rofiant-monitor`. For the `.rpm`, run `sudo dnf remove rofiant-monitor` or `sudo zypper remove rofiant-monitor`. For the AppImage, delete the file.

</details>

<details>
<summary><b>Build it yourself</b></summary>

<br>

You need Git and a recent version of [Rust](https://rustup.rs).

On Arch or CachyOS, if you don't already have Rust through rustup:

```bash
sudo pacman -S --needed git base-devel clang rust fontconfig wayland libxcb libxkbcommon-x11 vulkan-icd-loader
```

Then:

```bash
git clone https://github.com/RofiantAI/RofiantMonitor.git
cd RofiantMonitor
./run.sh
```

The first build takes a few minutes. After that, `./run.sh` starts quickly.

</details>

<details>
<summary><b>Optional extras</b></summary>

<br>

| To use | You need |
|---|---|
| Power mode | `powerprofilesctl`, from power-profiles-daemon |
| Updates | `curl` if you downloaded Rofiant, or Git and Rust if you built it |
| Desktop notifications | `notify-send`, from libnotify, and a notification app |
| Emptying the trash | `gio`, from GLib |
| Apps that open at login | A desktop that supports XDG autostart. Many tiling window managers don't by default. |
| Graphics card readings | An AMD or Intel graphics card, or an NVIDIA card with NVIDIA's own driver |

</details>

## What it can find

Rofiant averages every three seconds so that brief spikes don't count, and checks for causes in this order:

| Cause | What Rofiant looks for |
|---|---|
| **Not enough memory** | Apps stuck waiting for memory at least 10% of the time |
| **Processor maxed out** | At least 85% busy, with apps waiting for a turn |
| **Slow disk** | Apps stuck waiting for the disk at least 25% of the time |
| **Too hot** | Processor at 95°C or above |
| **Graphics memory full** | At least 95% in use |
| **Graphics card maxed out** | At least 97% busy, which is normal in games, so it's only a *maybe* |
| **One app working flat out** | A single app keeping a processor core busy for five seconds |

Memory comes first because running out of it makes everything else look busy too.

If nothing stands out, Rofiant says so instead of guessing.

<details>
<summary><b>How does it know apps are waiting?</b></summary>

<br>

Linux keeps track of how long programs are held up, called [pressure stall information](https://docs.kernel.org/accounting/psi.html). It's a better sign of lag than usage alone: a processor at 100% is fine if nothing has to wait for it.

</details>

## Privacy

Everything stays on your PC. Rofiant has no accounts, ads, tracking or AI, and doesn't send your data anywhere. It only goes online for updates: it asks GitHub for the newest version when it opens, which you can turn off in Settings, or when you click **Check for updates**. It downloads an update only when you click **Update and restart**.

Detailed activity is kept in memory for one minute and is gone when you close the app. The last 200 slowdowns are saved in `~/.local/state/rofiant-monitor`: when each happened, the cause, and the app using the most. You can clear them on the History page. Your settings are saved in `~/.config/rofiant-monitor`.

## Good to know

- **Linux only** for now.
- **NVIDIA and Intel graphics are new** and haven't been tried on real cards yet. On Intel, Rofiant can only see use by your own apps, and not heat or graphics memory. On laptop battery power, it leaves power-saving NVIDIA cards alone.
- **Ending a process can lose unsaved work.** Rofiant asks first unless you turn that off, and always asks before force closing.
- **Paused apps stop responding** until you resume them, and may disconnect. Closing Rofiant's window resumes them. If Rofiant was killed instead, reopen it and click Resume.
- **Emptying the trash is permanent**, and includes trash on connected drives.

## Contributing

Bug reports are welcome, especially wrong answers. It helps to say what you were doing, what Rofiant said, and what the real cause was.

Run the tests before sending a change:

```bash
cargo test
```

| File | What's in it |
|---|---|
| `src/main.rs` | The interface |
| `src/monitor.rs` | Reading your PC's activity and working out why it lagged |
| `src/optimize.rs` | Checkup, power mode and login apps |
| `src/storage.rs` | Disk space |
| `src/apps.rs` | App names and icons |
| `src/gpu.rs` | Reading your graphics card |
| `src/history.rs` | Noticing and saving slowdowns |
| `src/notify.rs` | Desktop notifications |
| `src/settings.rs` | Saving your settings |
| `src/update.rs` | Checking for and installing updates |
| `package/` | Making the download for a release |

## License

[GPL-3.0](LICENSE). You can use, change and share Rofiant. If you share a changed version, it has to stay open source too.

Uses [GPUI](https://gpui.rs), the [Inter](https://rsms.me/inter/) font and [Lucide](https://lucide.dev) icons.
