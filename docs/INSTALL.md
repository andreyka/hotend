# Installing Hotend on Windows

Hotend's Setup for Windows installs Hotend for one person, without administrator rights. The
file is about 380 MB. It is built from this repository (`scripts/installer/hotend-setup.iss`,
after `scripts/installer/build-payload.sh`) and is available on the
[v0.1.6 pre-release page](https://github.com/andreyka/hotend/releases/tag/v0.1.6).
The installer contains the tagged code. Later development changes require a source build.

Tests on one Windows 11 PC with earlier builds included a first installation, with and
without the download of Bambu Studio; Setup run again over an installed Hotend, with a later
build of the same version; the window from the Start menu; and slicing a small part inside
the distribution, in PLA and in TPU. On that PC the watch view has also shown the moving
picture of one real X2D during a print; its rate was not measured.
Not yet tried: updating from one release to the next, uninstalling, and Windows 10. Where this
page speaks of those it says what Setup is built to do.

Before updating, close Hotend and back up your entire data folder. If upgrading from 0.1.0,
sharing camera stills with AI requires a fresh opt-in. To use AI checks, enable them separately in
Settings after verifying the selected provider.

## What you need

- Windows 10 version 2004 or later, or Windows 11, on a 64-bit Intel or AMD processor.
- The Windows Subsystem for Linux (WSL), version 2.4.4 or later. Setup stops with a plain
  line when it is missing (install it with `wsl --install --no-distribution` in a terminal,
  then restart Windows) or too old (update it with `wsl --update`).
- About 8 GB free on the drive of your user folder, for Hotend's Linux distribution.
- An internet connection. There is no offline installation.

## What Setup does

1. It says what it downloads and from whom (below).
2. It asks for the hand-off folder: where Hotend puts the files you send to Bambu Connect
   or open in Explorer. The default is a `Hotend` folder in your user folder, not in
   Documents, which cloud drives often synchronise and would then upload every print file.
   The folder must be on a fixed drive of the computer, at most 240 characters long.
3. It asks whether to download Bambu Studio now. Hotend needs its own Bambu Studio inside
   its Linux distribution to slice; it cannot use one you have in Windows, and does not
   touch it. Download now is the default; with Not now, Hotend designs and checks models
   but cannot slice until you run Setup again and choose the download.
4. On the first run, WSL installs Ubuntu 24.04 as a distribution named `Hotend`. Setup
   records WSL's identifier of it at once, so a later run knows it as its own, also after a
   run that failed half-way. A distribution named `Hotend` that Setup did not make is left
   alone, and Setup stops.
5. Inside the distribution, as its root user, Setup puts Hotend in `/opt/hotend`, updates
   Ubuntu's packages and installs the ones Hotend needs, creates the user `maker` (no
   password, no administrator rights), mounts only `C:\Windows` (read-only) and the
   hand-off folder, restarts the distribution, and downloads and unpacks Bambu Studio if
   you chose it.
6. It puts Hotend in the Start menu. The entry starts Hotend's window through WSL's
   launcher for graphical programs, so no console window opens.
   Setup's last page offers the same start, "Start Hotend now".

If a step fails, Setup stops with the reason and the last lines it saw. Run Setup again to
try once more; it goes on from where the distribution is.

## Open a STEP file from Windows

Copy a self-contained `.step` or `.stp` file with closed solids (up to 64 MiB) into
the hand-off folder you chose in Setup. Choose **Open STEP** in Hotend. With the
default folder, press **Ctrl+L** in the file picker and enter
`/mnt/c/Users/<name>/Hotend`, replacing `<name>` with your Windows profile folder name.
For a custom folder such as `D:\Parts`, use `/mnt/d/Parts`. Select your file and open it.

Hotend saves a local copy as the first project version. Edits leave the Windows
file unchanged. Opening the file works without an AI key. If you ask the AI to edit
it, your provider can receive derived measurements, images and code.

## What it downloads, and from whom

| What | From | Size |
| --- | --- | --- |
| Ubuntu 24.04 for WSL | Microsoft's list of WSL distributions (Canonical's image), through `wsl --install` | WSL's own download |
| The Ubuntu packages Hotend needs, and updates of the packages already installed | Ubuntu's archive | depends on what is already up to date |
| Bambu Studio 02.09.01.70 for Linux, if you choose it (GNU AGPL-3.0) | Bambu Lab's release page on GitHub (`github.com/bambulab/BambuStudio`) | about 244 MB |

Hotend itself is inside Setup. The Bambu Studio download is checked against the SHA-256 Setup
expects; if it differs, nothing is kept. Bambu Studio's network plug-in is never downloaded.
Ubuntu's packages are updated only when Setup runs, not in between.

## Setup is not signed

Setup carries no code signature, so nothing but its SHA-256 tells you that the file is the
one that was published. Compare it before you open Setup. In PowerShell, in the folder of the
download:

```powershell
Get-FileHash .\Hotend-Setup-0.1.6.exe -Algorithm SHA256
```

The result must be the SHA-256 the release states; capital and small letters do not matter.
If it differs, delete the file.

When you open Setup, Windows may show "Windows protected your PC"; choose More info, then Run
anyway. Your browser may also warn about the download. Run Setup only if you got it from a
place you trust.

## Updating

Not yet tried from one release to the next (a later build of the same version has been
installed over an earlier one).

Run a newer Setup. It updates Hotend in place and keeps the distribution, your projects and
your settings. Before it changes anything it checks that Hotend is not running (close Hotend
and its jobs when it asks) and stops the distribution. A Setup older than the installed
Hotend changes nothing.

## Uninstalling

Not yet tried on a PC. If what you made matters to you, save a copy first when Uninstall
offers it.

Use Windows' Settings, Apps, Installed apps, Hotend, Uninstall. Uninstall then asks whether to
delete Hotend's distribution:

- No (the default) keeps the distribution with all projects, settings and pictures in it;
  only the Start menu entry and Setup's few files go. Installing Hotend again finds it.
- Yes asks once more: save a copy first (exported to a `.tar` file in your user folder,
  which `wsl --import` brings back), delete without a copy (asked again, because all
  projects, settings and pictures are then gone for good), or cancel. A copy that cannot be
  saved deletes nothing.

Before a copy or a deletion, Uninstall checks that Hotend is not running.

## Hotend and Windows

Hotend runs inside its own Linux distribution and sees only two Windows folders:
`C:\Windows`, read-only, from which it starts Bambu Connect's link and Explorer, and the
hand-off folder. Programs placed in the hand-off folder do not start from Hotend's side; that
is a small extra, not a wall. Hotend itself acts with your rights on Windows and can start
programs under `C:\Windows`, as any Windows program can. The code a model writes runs only in
Hotend's sandbox, which sees neither folder and cannot start a Windows program; Hotend's
doctor checks that.

## If the window does not open

The window has no console, so what it reports while it starts goes to a small log inside
the distribution. From Windows it is at
`\\wsl.localhost\Hotend\home\maker\.local\state\hotend\window.log`. The first line says
when the window was started and which Hotend it was; `window.previous.log` beside it is
the log of the start before. A window that hangs without reporting anything leaves a log
with nothing but its first line.

When the window is what starts WSL, it waits up to 15 seconds for WSL's display and its
mouse and keyboard, and the log says how long that took. If mouse and keyboard did not come, the
window's title says so: it would react to nothing, so close it and open Hotend again. The title
and the log also say so if WSL's display takes the mouse and the keyboard away while the
window is open.

To let Hotend check itself, run this in a Windows terminal:

```
wsl -d Hotend -- /usr/local/bin/hotend doctor
```

## Where your AI key is kept

The distribution has no keychain, so the installed Hotend keeps the keys you enter in a
file inside the distribution: `.config/hotend/secrets.json` in the home folder of its
user, `maker`. The file and its folder are open to that user only, and Hotend refuses to
use them when others can read or change them.

- This is weaker than a keychain: the file is not encrypted, and any program running as
  that user can read it.
- A program running as you on Windows can reach the distribution's files, and so this one.
- Setup puts nothing but Hotend and what it needs in the distribution. The assistant's
  code and the code a model writes run in Hotend's sandbox, which cannot read that
  folder; Hotend's doctor checks that.
- Deleting the distribution deletes the keys. A copy of the distribution, such as the one
  Uninstall offers to save, holds them too: keep it as you would keep the keys.

## Licences

The licence files of everything Hotend ships are inside the distribution in
`/opt/hotend/licences` (from Windows: `\\wsl.localhost\Hotend\opt\hotend\licences`, while
the distribution is installed). `INDEX.txt` there lists every component, its version, and the
licence its package declares; Hotend's own `LICENSE` and `NOTICE` are at the top of the
folder, and also in Setup's folder, `%LOCALAPPDATA%\Programs\Hotend`.

FreeImage 3.17.0, inside the `cadquery-ocp-novtk` wheel, is used under the FreeImage Public
License 1.0 (https://freeimage.sourceforge.io).

### Where the source of each copyleft library can be got

| Library | Version | Licence | Source |
| --- | --- | --- | --- |
| Open CASCADE Technology (inside the `cadquery-ocp-novtk` wheel) | 8.0.1 | LGPL-2.1 with Open CASCADE's exception | https://github.com/Open-Cascade-SAS/OCCT |
| LibRaw (inside the `cadquery-ocp-novtk` wheel) | 0.19.5 | LGPL-2.1 (the project also offers CDDL-1.0) | https://github.com/LibRaw/LibRaw |
| libgomp, GCC's OpenMP runtime (inside the `cadquery-ocp-novtk` and `scikit-learn` wheels) | 8.5.0 | GPL-3.0-or-later with the GCC Runtime Library Exception | https://gcc.gnu.org |
| libgfortran, GCC's Fortran runtime (inside the `scipy` wheel, and linked into numpy's OpenBLAS) | 8.5.0; as built by numpy 2.5.5 | GPL-3.0-or-later with the GCC Runtime Library Exception | https://gcc.gnu.org |
| libquadmath, GCC's quad-precision maths (inside the `scipy` wheel) | 8.5.0 | LGPL-2.1-or-later | https://gcc.gnu.org |
| certifi (Python) | 2026.10.23 | MPL-2.0 | https://pypi.org/project/certifi/2026.10.23/ |
| cssparser (Rust) | 0.37.0 | MPL-2.0 | https://crates.io/crates/cssparser/0.37.0 |
| selectors (Rust) | 0.38.0 | MPL-2.0 | https://crates.io/crates/selectors/0.38.0 |
| dtoa-short (Rust) | 0.3.5 | MPL-2.0 | https://crates.io/crates/dtoa-short/0.3.5 |
| option-ext (Rust) | 0.2.0 | MPL-2.0 | https://crates.io/crates/option-ext/0.2.0 |

Bambu Studio (GNU AGPL-3.0) is not part of Hotend or of Setup: Setup downloads Bambu Lab's
own build when you choose it, and its source is at https://github.com/bambulab/BambuStudio
(tag `v02.09.01.70`). The Ubuntu packages Setup installs come from Ubuntu's archive, with
their sources there.

## Web research in the installed Hotend

The installed Hotend does web research as a build from a checkout does. The search service
Keenable can be used without a key; such requests are identified by your internet address
and are logged by the service (`docs/WEB_RESEARCH.md`, section 16).
