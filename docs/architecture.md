# Architecture

For contributors.

## Parts

| Folder | What it is | Runs on |
| --- | --- | --- |
| `fusee` | Boot loader, its loader stub and the memory training | Boot processor (ARMv4T) |
| `exosphere` | Secure monitor, sleep and wake programs, fatal error screen for Mariko | Main processor at the highest level, some on the boot processor |
| `mesosphere` | Kernel and its loader | Main processor |
| `stratosphere` | System programs | Main processor, as processes |
| `troposphere` | Homebrew programs: `daybreak`, `haze`, reboot to payload | Main processor, as homebrew |
| `thermosphere` | Start of a hypervisor, not part of a release | |
| `tests` | Programs that check the system from inside | Main processor |
| `crates` | What several parts share | |

Two more repositories are part of a release. [atmosphere-libs-oxide](https://github.com/homebrew-oxide/atmosphere-libs-oxide) has the libraries that system programs build on, and cargo fetches it. [emummc-oxide](https://github.com/homebrew-oxide/emummc-oxide) has the emuMMC program and lies next to this repository.

## Boot order

1. A launcher starts `fusee.bin`. Its stub unpacks the boot loader.
2. `fusee` trains the memory, reads the settings and `package3`, and loads the system's own packages from the internal storage or the emuMMC.
3. `fusee` sets up the secure monitor, the kernel and the initial processes: `Loader`, `NCM`, `ProcessManager`, `sm`, `boot`, `spl`, `ams_mitm` and the file system of the system. It patches the latter and adds emuMMC to it.
4. The secure monitor starts and hands over to the kernel loader, which starts the kernel.
5. The kernel starts the initial processes. `boot` sets up the hardware.
6. `boot2` starts the system modules of `stratosphere.romfs` and those on the SD card with `boot2.flag`.

Files on the SD card can [replace single programs](building.md#single-programs).

## Crates

The crates in `crates/` belong to one part each:

| Group | Crates | For |
| --- | --- | --- |
| Kernel | `ams-kern`, `ams-kern-arch`, `ams-kern-base`, `ams-kern-boot`, `ams-kern-core`, `ams-kern-memory`, `ams-kern-svc` | `mesosphere` |
| Secure monitor and boot | `ams-exo-arch`, `ams-exo-boot`, `ams-exo-se`, `ams-exo-se-model`, `ams-exo-soc`, `ams-display` | `exosphere`, `fusee` |
| `ams_mitm` | `ams-mitm-core`, `ams-bpc-mitm`, `ams-dns-mitm`, `ams-fs-mitm`, `ams-ns-mitm`, `ams-set-mitm`, `ams-sysupdater`, `ams-mitm-mock` | `stratosphere/ams_mitm` |
| Other system programs | `ams-cheat`, `ams-gdb-server`, `ams-memlet`, `ams-creport`, `ams-spl-server` | `dmnt`, `dmnt.gen2`, `memlet`, `creport`, `spl` |
| Release | `ams-dist`, `ams-key-input` | Build tools on the computer |

Dependencies point one way:

- Programs in `stratosphere`, `troposphere`, `fusee`, `exosphere` and `mesosphere` use the crates here and in atmosphere-libs-oxide. No library depends on a program.
- atmosphere-libs-oxide does not depend on this repository.
- Inside the kernel, `ams-kern-core` is pure logic at the bottom. `ams-kern-arch` adds the processor, `ams-kern-base` threads and locks, `ams-kern-memory` memory, `ams-kern` the objects and `ams-kern-svc` the system calls. `ams-kern-boot` sets them up.
- The mitm crates share `ams-mitm-core`.
- `ams-dist` uses `ams-pack` from atmosphere-libs-oxide for the file formats. `ams-key-input` gives build scripts the [keys](building.md#keys).
- Homebrew here and `fatal` also use [libnx-oxide](https://github.com/homebrew-oxide/libnx-oxide), and `daybreak` uses [deko3d-oxide](https://github.com/homebrew-oxide/deko3d-oxide) and [nanovg-deko3d-oxide](https://github.com/homebrew-oxide/nanovg-deko3d-oxide).

## Unsafe code

`unsafe` is where code reaches what the compiler cannot check:

| Place | Why |
| --- | --- |
| `ams-kern-arch`, `ams-kern-base`, `ams-kern-memory`, `ams-kern` | Processor registers, locks, page tables, memory of processes |
| Programs in `exosphere` and `fusee` | Start code, fixed addresses, hardware registers |
| `ams-exo-arch`, `ams-exo-soc`, `ams-exo-se` | Instructions and register blocks of the chip |
| `ams-spl-server`, `ams-fs-mitm` and some programs | Memory that is shared with a device or another process |

The workspace lints require a `// SAFETY:` comment on every `unsafe` block, a safety section on every `unsafe` function, and an `unsafe` block inside it. Many crates forbid `unsafe` in their library, among them `ams-kern-core`, `ams-dist` and `ams-creport`.

The promises that safe code relies on:

- A driver owns its register block. A program makes each block once, which is where it states that nothing else uses it.
- Kernel memory of processes is accessed only through `linear::LinearMap`. The rest of the memory code works with addresses.
- Kernel objects live in fixed slabs and never move. A counted reference keeps one alive.
- Threads are reached through a table that is never freed and has only atomic fields.
- Memory that a device keeps is owned by a value until the device is done.

## Tests

| Kind | How |
| --- | --- |
| Host tests | `cargo test`. The kernel runs on a simulated core, where each kernel thread is a host thread and only one runs at a time. Services run against mocks |
| Comparison with Atmosphere | Many tests hold results that the original code produced for the same input. They run without the original |
| Release | `cargo test -p ams-dist --release -- --ignored` builds a whole release with made-up keys. Needs `emummc-oxide` next to this repository |
| Kernel tests in QEMU | `tests/TestKernel` runs as an initial process on the kernel |

To run the kernel tests you need `qemu-system-aarch64` and `ams-pack` from atmosphere-libs-oxide, see [Single programs](building.md#single-programs). The kernel prints only when it is built with debug assertions:

```sh
# The kernel for the virt board of QEMU
CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build-kernel --release \
  --features mesosphere-kernel/qemu-virt,mesosphere-kernel-ldr/qemu-virt
cargo build-switch --release -p test-kernel
# Pack the test as an initial process behind the kernel
B=target/aarch64-unknown-none-softfloat/release
ams-pack kip target/aarch64-nintendo-switch-freestanding/release/test-kernel \
  tests/TestKernel/test-kernel.json target/test-kernel.kip
ams-pack bin $B/kernel_ldr target/kernel_ldr.bin
ams-pack bin $B/kernel target/kernel.bin
cargo ams-pack mesosphere target/kernel_ldr.bin target/kernel.bin target/mesosphere.bin target/test-kernel.kip
# Run it. The last line is "TestKernel: ok", then the machine turns off.
qemu-system-aarch64 -M virt,gic-version=2 -cpu cortex-a57 -smp 4 -m 4G -nic none -display none \
  -monitor none -serial stdio -no-reboot -kernel target/mesosphere.bin
```

The other programs in `tests/` check system calls, threads and events, files, sockets, the runtime and the stack of the main thread.
