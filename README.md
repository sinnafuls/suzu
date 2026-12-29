<p align="center"><img src="assets/suzu.ico" alt="" width="96"></p>
<h1 align="center">Suzu</h1>
<p align="center"><strong>Tuned in tin.</strong><br>A small system-wide parametric EQ for Windows 11, made for IEMs on a USB DAC.</p>

Suzu changes the sound of everything that plays on one output. It has its own audio engine, so it needs no other EQ software.

- Up to 20 bands: peak, low shelf and high shelf. Drag them on the graph or type in the table.
- Automatic preamp, so that boosts cannot clip.
- Profiles grouped by IEM. Each output remembers its last one.
- **Find an EQ** (Ctrl+K): search [AutoEq](https://github.com/jaakkopasanen/AutoEq)'s measurements, hear one, and add it.
- Compare your changes with the saved profile at the same loudness.
- Import and export of AutoEq and Equalizer APO text files.
- A tray icon for switching profiles.

The EQ runs inside Windows Audio. It keeps working with the window and the tray icon closed.

> [!NOTE]
> Suzu is new, and has only been used on one PC, with one DAC. It has not been tested on a fresh Windows 11.

## What this changes on your system

Nothing changes until you press **Install** in Settings and answer Windows' question about administrator rights. Then:

1. **A Windows protection is turned off for the whole PC.** Windows only loads signed audio effects, and Suzu has no such signature. So it sets `DisableProtectedAudioDG` to 1. Any audio effect that an administrator installs could then load, not only Suzu's, and some apps may refuse to play protected music or video.
2. **The engine runs inside Windows Audio.** If it crashed, all sound would stop until Windows starts it again.
3. A restore point named `Before Suzu engine` is made. This needs System Restore to be on.
4. Files go to `C:\Program Files\Suzu`, with a backup of the audio settings in `backup`.
5. The engine is registered in two keys under `HKEY_LOCAL_MACHINE\SOFTWARE\Classes`, and set as the effect of the output you chose. Suzu refuses outputs that already have an effect.
6. Windows Audio restarts, so all sound stops for a few seconds.

**Repair** does whatever part of this a Windows or driver update has undone. It also turns audio enhancements for that output on again.

**Uninstall** puts all of it back, for every output, and turns the protection on again if Suzu turned it off. It leaves the backup, the restore point and your profiles. Without the EQ, music can be louder.

"Start tray with Windows" is off. Turning it on adds one value to your own `Run` key.

The exact keys, all under `HKEY_LOCAL_MACHINE\SOFTWARE`:

| Key | What Suzu writes |
|---|---|
| `Classes\CLSID\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}` | The engine's COM class, a new key |
| `Classes\AudioEngine\AudioProcessingObjects\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}` | The engine in Windows' list of audio effects, a new key |
| `Microsoft\Windows\CurrentVersion\Audio` | `DisableProtectedAudioDG` = 1 |
| `Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\<output>\FxProperties` | `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6` = the engine's ID |

`suzu-setup.exe repair <output>` prints every change without making it, unless you add `--apply`.

### If there is no sound

Open PowerShell as administrator and run:

```powershell
powershell -ExecutionPolicy Bypass -File "C:\Program Files\Suzu\recover.ps1"
```

It takes the engine out without needing Suzu itself.

## Good to know

- **Windows cannot see which IEMs you wear,** only the DAC. You choose the profile.
- **Exclusive mode skips the EQ.** This includes ASIO, and players set to WASAPI exclusive.
- **AutoEq's presets are a starting point.** They aim for its default target. For another one, use [autoeq.app](https://autoeq.app) and import the result.
- **Suzu goes online only for "Find an EQ",** and only to `raw.githubusercontent.com`.

| What | Where |
|---|---|
| Profiles | `%APPDATA%\Suzu` |
| The EQ that plays now | `%ProgramData%\Suzu` |
| Downloaded presets, safe to delete | `%LOCALAPPDATA%\Suzu` |

## Install

Download the setup from [Releases](https://github.com/sinnafuls/suzu/releases/latest). It puts the app in `C:\Program Files\Suzu\App` and a shortcut in the Start menu. It changes nothing about your sound: that starts with **Install** in Suzu's Settings. Windows warns about an unknown publisher, because Suzu is not signed.

Removing Suzu in Windows' settings takes the audio engine out first. Your profiles stay.

## Build

Needs Windows 11 (x64) and [Rust](https://rustup.rs) with the MSVC tools.

```powershell
cargo build --release
```

`suzu.exe`, `suzu-setup.exe` and `suzu_apo.dll` in `target\release` must stay together. `cargo test --workspace` never touches the real registry or audio service.

`packaging\package.ps1` builds the installer with [Inno Setup](https://jrsoftware.org/isinfo.php) 6.7. After changing a dependency, run `packaging\licences.ps1`.

## Licence

MIT or Apache-2.0, as you prefer: [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE). The licences of what is built in are in [THIRD-PARTY.txt](THIRD-PARTY.txt).
