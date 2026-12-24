# Compatibility

For users and authors of homebrew, system modules, overlays, mods, cheats and patches that exist for Atmosphere. The goal is that they work unchanged. None of this was tried on a console.

## Ran unchanged

These programs were built from their sources with devkitA64 and the original libraries. They ran in a virtual machine on this firmware and on Atmosphere, where stand-ins took the place of the services of the system. Both gave the same results. Requests and messages differed in a few places without effect.

| Software | Version | Kind |
| --- | --- | --- |
| MissionControl | 0.16.2 | mitm module for Bluetooth |
| ldn_mitm | Source of 2026-04-07 | mitm module for local wireless |
| emuiibo | Source of 2026-04-05 | mitm module for amiibo |
| sys-con | Source of 2026-12-08 | mitm module for controllers |
| sys-clk | 2.0.2 | System module |
| sys-ftpd | 1.0.5 | System module |
| sys-botbase | Source of 2026-06-02 | System module that uses debug calls. It ran until it waits for clients |
| SaltyNX | 2.1.5 | Injector. It injected on 9.2.0, and ran up to its main loop on 20.0.0 |
| nx-ovlloader | Source of 2024-10-16 | Overlay loader, with a small test overlay |
| nx-ovlloader-ppk | 2.0.4 | Overlay loader, with a small test overlay |
| nx-hbloader | 2.4.5 | Homebrew loader, with small test programs |

Parts of two more programs ran: the cheat client of EdiZon-Overlay (source of 2026-07-11) and the reboot code of aio-switch-updater 2.23.3.

Own test programs also gave the same results on both: cheats through `dmnt:cht`, patches of a program and of a loaded module, and a crash report. A small system module built with the original libraries ran on one version of each range from 1.0.0 to 23.6.1.

Modules that are built with [atmosphere-libs-oxide](https://github.com/homebrew-oxide/atmosphere-libs-oxide) also ran on the original Atmosphere in the same virtual machine.

No program that draws on the screen ran, and nothing used real Bluetooth, USB or network.

## Compared by reading only

The source of these was read against both firmwares. Nothing they use differs, but they did not run.

| Kind | Software |
| --- | --- |
| Overlays | Tesla-Menu and libtesla 1.2.3, Ultrahand, Status-Monitor-Overlay, ovl-sysmodules 1.3.1 |
| Homebrew | EdiZon 3.1.0, nx-hbmenu, Goldleaf, the rest of aio-switch-updater |
| System modules | Fizeau 2.8.3, SysDVR, sys-tune |
| Other | exlaunch, hekate 6.5.6 |

## Same interfaces

| Interface | What is the same |
| --- | --- |
| SD card | `atmosphere/contents/<program ID>/` with `exefs.nsp`, `exefs/`, `romfs/`, `romfs.bin`, `flags/boot2.flag`, `mitm.lst` and `cheats/` |
| Patches | `atmosphere/exefs_patches/` and `atmosphere/nro_patches/` |
| Initial processes | `atmosphere/kips/` |
| Settings | `system_settings.ini`, `override_config.ini` and `stratosphere.ini` in `atmosphere/config/`, `exosphere.ini`, `atmosphere/hosts/` |
| Homebrew | `atmosphere/hbl.nsp`, the override keys, `hbmenu.nro` |
| Reports | `atmosphere/crash_reports/` and `atmosphere/fatal_errors/` |
| Services | Service names, command numbers, layouts and result codes, including the extensions of Atmosphere for `sm`, `pm`, `ldr`, `ro`, `bpc:ams` and `dmnt:cht` |
| Kernel and monitor | System calls, limits for processes and threads, the monitor calls and the configuration items from 65000 |
| Versions | Programs see Atmosphere 1.12.3 with support up to 23.6.0 |
| Boot loaders | `package3`, `exosphere.bin` and `warmboot.bin` have the layout that hekate reads. This was checked against its source, not tried |

Where the behavior differs on purpose, [Differences](differences.md) says so.

A system module that fits in memory with Atmosphere also fits here. The system programs take about 5 MB less, and a system module of somebody else can get 4 MB more.

Copy all files of a release together. A `fusee.bin` and a `package3` from different builds are not meant to be mixed.

## What cannot work

A binary patch that was made for the program code of Atmosphere itself does not apply. This covers patches for its system modules, its kernel and its boot loader, such as IPS files or KIP patches that name the hash of a program of an Atmosphere release. The programs here are other binaries.

Patches for the programs of the system are not affected.

As in Atmosphere, the boot loader does not read `atmosphere/kip_patches/`. Other boot loaders apply such patches themselves.
