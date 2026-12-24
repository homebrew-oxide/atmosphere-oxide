# Testing on a console

For people who try atmosphere-oxide on a Switch and accept that it can go wrong. The [README](../README.md) says to use Atmosphere, and everyone else should.

## What is tested

Parts of this firmware and of Atmosphere got the same input on a computer: in host tests, in virtual machines and in QEMU with invented keys and simulated devices. Other parts were compared by reading the code. Third-party programs [ran in a virtual machine](compatibility.md#ran-unchanged).

**Nothing has run on a console.** A virtual machine has no real memory training, caches, timing, power controllers, screen or storage. The firmware can fail to start, crash, damage data or leave the console unable to start. Harm to the hardware cannot be excluded.

## Before you start

1. Use only a console that you can afford to lose. Never use one that you want to keep.
2. Make a NAND backup, and back up BOOT0 and BOOT1, with a tool you trust such as hekate. Copy them to a computer and check that you can restore them.
3. Use an SD card for this test only. Keep your usual card as it is.
4. Set up an emuMMC on the test card and use it. It keeps normal writes away from the internal storage, but it does not protect against every bug.
5. Keep a way to start a payload that does not depend on this firmware.

## Try it

1. Build a release with [real keys](building.md#keys).
2. Turn the console off.
3. Copy the SD card folder of the release to the root of the test card. Add the homebrew menu and your emuMMC settings.
4. Send `fusee.bin` from the [output folder](building.md#output) with your launcher.

## Go back

1. Turn the console off. Hold the power button if it does not react.
2. Put your usual SD card back and start as before.
3. If the console does not start that way, restore BOOT0, BOOT1 and the NAND from your backup.

## What to try first

Do these in order. Stop at the first problem.

1. Start `fusee.bin` with emuMMC until the HOME menu appears. Watch for errors on the screen. Memory training, the SD card and the screen have never run.
2. Check that the system settings show `AMS 1.12.3|E` behind the system version. `E` stands for emuMMC.
3. Restart and power off many times. Restart into the payload from the power menu.
4. Sleep and wake up many times, also on battery and with a game open.
5. Start the homebrew menu and a few programs.
6. Cause a crash in a test program and look at the report and the fatal error screen.
7. Load a system module with `boot2.flag`, then an overlay loader and an overlay.
8. Try a game with a LayeredFS mod, an `exefs` patch and cheats.
9. Try USB with `haze`, the network, the GDB server and `daybreak`. Run `daybreak` on the emuMMC only.
10. Start through hekate from `package3`.
11. Repeat on other system versions, on both Erista and Mariko, and with SD cards in FAT32 and exFAT.

Report problems in the issues of the repository. Name the console model, the system version and what you did, and attach the files from `atmosphere/crash_reports/` and `atmosphere/fatal_errors/`. Never attach keys or backups.
