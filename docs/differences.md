# Differences from Atmosphere

For users and authors of software who know Atmosphere. It lists what you can notice from outside, grouped by who notices it. Most rows only show after an error or with broken input. None of this was tried on a console.

## Users

| Situation | Atmosphere | Here |
| --- | --- | --- |
| A mistake in `system_settings.ini`, a key or calibration backup that cannot be written, or a hosts file that cannot be read | Stops the console | Starts without it, with no message |
| An error on the SD card with stored Bluetooth pairings | The system gets the error | The system's own store is used, or the error is logged |
| Damaged entry in a content database | Stops the console | Returns an error, and the system rebuilds the database |
| Crash reports | `esr` and part of the stack dump hold random data | Both are filled, and modules have names |
| Fatal error screen on Mariko | Asks to contact the authors and names their Discord servers | Own font, and these hints are not there |
| Moving a folder into itself on the SD card | Loses the folder | Refused |
| Damaged SD cards | | A few unusual volumes mount in one firmware and not in the other |
| Card read error while the parts of a file based emuMMC are counted | Goes on with a storage that is too small | Stops the console |

## Authors of mods

| Situation | Here |
| --- | --- |
| Large LayeredFS mods | Need less memory, so a mod that fits in Atmosphere fits here. A game with 100,000 files of which a mod replaces 500 needs 6.5 MB instead of 14.5 MB |
| Damaged `romfs.bin` | The game gets an error. Atmosphere can stop, loop or read outside of the image |

## Authors of homebrew and system modules

| Situation | Here |
| --- | --- |
| A service runs out of memory or handles for a new session | The client gets an error. Atmosphere stops the module |
| No room for more objects in a domain | The session ends. Atmosphere stops the module |
| Converting a domain into a domain again | Error 2010-0001, and the session goes on. In Atmosphere every later request fails |
| Output buffer for a server without pointer buffer | Error 2011-0141. Atmosphere passes an invalid address |
| Unused bytes in a reply | Zero. Atmosphere leaves old data |
| Removed commands of `htc` and `htcs` | Return an error. Atmosphere stops the module |
| Wrong arguments to `pgl`, to the system updater or to `dmnt` when a program ends | Return an error. Atmosphere stops the module |
| A log message that is larger than the whole log buffer | Dropped. Atmosphere waits forever |
| Large writes to a file that a mitm module serves | Copied in pieces of 256 KB. A write that fails in the middle has written the first pieces |
| Progressive JPEG files or ones with arithmetic coding in `jpegdec` | Error. The console writes neither |
| Monitor configuration item 65003 | Holds the commit of this repository |

## Debuggers and tools on a computer

| Situation | Here |
| --- | --- |
| Damaged or hostile packets to `htc`, `htclow`, `htcfs` or `TioServer` | The connection or channel ends. Atmosphere often stops the module |
| Too much data on a bulk channel | The console waits. Atmosphere aborts |
| Program names with quotes or `&` in GDB | Escaped, so that GDB accepts the reply |
| GDB `M` packet with too few digits | Fails |
| Thread numbers in a debugger | Threads of programs start at 15 instead of 22 |

## Kernel and boot

| Item | Here |
| --- | --- |
| Output registers after a failed system call | Zero |
| Messages with descriptors behind the message buffer | Error. Atmosphere reads outside of the buffer |
| Replies longer than one page from a user buffer | Work. Atmosphere refuses some |
| Floating point registers after a system call | Keep their values more often |
| Kernel build options for tracing, performance counters, process creation time, memory controller interrupts and logging to memory or semihosting | Not there |

The kernel has fixed reserves for some objects. They are smaller than in Atmosphere for events and sessions, and still above the limits that all programs share:

| Free slots for | Atmosphere | Here | Normal limit of all programs |
| --- | --- | --- | --- |
| Events | 11,718 | 2,948 | 900 |
| Sessions | 2,966 | 2,157 | 1,133 |
| Light sessions | 100 | 164 | |

Speed was measured in a virtual machine, not on a console. A system call takes at most 1.15 times as long as in the original there:

| Operation | Time (Atmosphere = 1) |
| --- | --- |
| Simple system calls | 1.01 to 1.06 |
| Waiting for objects | 1.13 |
| Requests | 1.02 to 1.10 |
| Thread switches | 1.01 to 1.03 |
| Mapping 16 pages | 1.09 |
| `SetMemoryPermission` | 1.15 |
| Creating and closing an event | 0.32 |

## Bugs of Atmosphere that are not copied

The main ones that you can run into:

| Bug in Atmosphere | Here |
| --- | --- |
| GDB cannot change registers | Registers change |
| `monitor wait homebrew` hangs the GDB server | Answers "Unknown command" |
| A computer never finds the console over the network with `htclow` | Works |
| Programs that wait for a computer to connect through `htc` are never woken | Woken |
| `usb` enables an interface when a program disables it, before 11.0.0 | Disables it |
| Failed USB control transfers report success | Report the error |
| Sockets cannot be opened again after a program closed them | Can |
| Rebuilding a content database never ends if other files lie in `registered` | Ends |
| The first mount of a save data folder fails after a power loss | Works |
| An SD card transfer that makes no progress can wait forever | Ends with an error |
| A full heap damages memory in `ncm`, `fs.mitm` and `htclow` | Does not |
| A read from a layered RomFS can clear bytes behind the buffer | Stops at the end |

## Bugs that are kept

Software or settings may depend on these.

| Behavior |
| --- |
| An unknown word for `override_address_space` in `override_config.ini` means 32 bits without reserved regions |
| Programs outside the secure world can use the I2C port of the HDMI connector, which the code of Atmosphere means to prevent |
| The monitor ignores bits 2 to 7 of the option of a modular exponentiation with a storage key |
| The security engine stays locked if a program fetches a result too early |
| The check of the memory that sleeps depends only on its last block, so that `warmboot.bin` of either firmware works with the other |
| The argument that turns screenshots off has no effect in `creport` |
| `loader` stops if an IPS file on the SD card ends too early |
