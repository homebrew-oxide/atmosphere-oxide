# Building

For people who build a release or one of its programs. The [README](../README.md#quick-start) has the commands for a whole release.

`cargo ams-pack build <out>` builds every program with cargo and packs them. It stops before the build if the key file or `tsec_keygen.bin` is missing, or if the key file does not have every key. It never writes over a release: the names of the output contain the commit, so a second build of the same commit needs another `<out>` or an empty one.

## Keys

The repository has no keys and no firmware of the console's vendor. Both come from the source of Atmosphere. Use the version that [NOTICE](../NOTICE) names, because a newer one can lay out its keys differently.

```sh
cargo ams-pack keys --from ../Atmosphere ../ams-keys.txt
```

The file has one `name = hexadecimal digits` per line. `#` starts a comment. Keep it out of every repository.

A plain cargo build reads the file from the variable `AMS_KEYS`, as an absolute path. Without the variable the programs still build, but they cannot start a console. `cargo ams-pack build` sets the variable from `--keys`.

The build checks that the names and sizes are right. It cannot check the values, and wrong values fail on the console. A program that a plain cargo build made without its keys does this:

| Keys (name starts with) | Program | Without them |
| --- | --- | --- |
| `fusee_` | Boot loader | Stops with an error |
| `exosphere_` | Secure monitor | Does not boot |
| `spl_` | `spl` | Stops at start |
| `fs_acid_` | `loader` | Refuses to start programs |
| `ro_nrr_` | `ro` | Refuses the modules that programs load at run time |
| `updater_` | `boot`, `ams_mitm` | Both stop at start |
| `ams_mitm_bis_`, `fs_nca_` | `ams_mitm` | Stops at start |
| `erpt_` | `erpt` | Nobody can read the encrypted parts of error reports |
| `gc_` | No program of a release | Nothing, but `build` asks for them like for all others |

`tsec_keygen.bin` is in `fusee/program/tsec_keygen/` of the Atmosphere source. It goes into `package3` and has at most 0x2000 bytes.

## Variants

| Option | What you get |
| --- | --- |
| None, or `--variant release` | Small programs. A panic ends the program without a message |
| `--variant debug` or `--variant audit` | Debug assertions. System programs keep their panic messages and write logs. The kernel prints on the serial port |
| `--debug` (with any variant) | An extra `.zip` with the ELF files |

`debug` and `audit` build the same here.

## Single programs

The `build-switch` alias builds for the console's main processor. Add `-p` with the package name of one program. Packing single files is the job of `ams-pack` from [atmosphere-libs-oxide](https://github.com/homebrew-oxide/atmosphere-libs-oxide):

```sh
# The packing tool, into ~/.cargo/bin
cargo install --locked --git https://github.com/homebrew-oxide/atmosphere-libs-oxide --features cli ams-pack
# One system module, here ro. Programs that use keys need AMS_KEYS.
AMS_KEYS=$PWD/../ams-keys.txt cargo build-switch --release -p ro
ams-pack nsp target/aarch64-nintendo-switch-freestanding/release/ro stratosphere/ro/ro.json exefs.nsp
```

A file on the SD card replaces the one in the release, so you can try a program without packing a release:

| Program | Pack with | Put it at |
| --- | --- | --- |
| System module of `stratosphere.romfs` | `ams-pack nsp` | `atmosphere/contents/<program ID>/exefs.nsp` |
| Initial process (`loader`, `ncm`, `pm`, `sm`, `boot`, `spl`, `ams_mitm`) | `ams-pack kip` | `atmosphere/kips/<any name>.kip` |

The program ID is `title_id` in the JSON file next to the program's source. The secure monitor, the kernel and the boot loader take several build steps, so build them with a whole release.

## emuMMC

emuMMC redirects the internal storage to the SD card. Its program is in [emummc-oxide](https://github.com/homebrew-oxide/emummc-oxide). `cargo ams-pack build` builds it from the folder `emummc-oxide` next to this repository and puts it into `package3`. Without the folder the build fails.

A release does not create an emuMMC. You create one with your usual tool. The boot loader reads `emummc/emummc.ini` on the SD card, as Atmosphere does.

## Output

`<out>` gets these files. The name has the release version, the branch and the commit, with `-dirty` if there are changes that are not committed.

| Path | What it is |
| --- | --- |
| `atmosphere-<version>-<branch>-<commit>/` | The files for the root of the SD card |
| The same name with `.zip` | The same files, packed |
| The same name with `-debug.zip` | ELF files, with `--debug` |
| `fusee.bin` | The payload that your launcher sends. It is not in the `.zip` |

The SD card folder has:

| Path | Contents |
| --- | --- |
| `atmosphere/package3` | Boot loader program, secure monitor, kernel, emuMMC and the initial processes |
| `atmosphere/stratosphere.romfs` | The other system modules |
| `atmosphere/reboot_payload.bin` | A copy of `fusee.bin` |
| `atmosphere/config_templates/` | Examples of the settings. Copy one to `atmosphere/config/` to change it (`exosphere.ini` goes to the root of the card) |
| `atmosphere/hbl_html/` | The list of web pages for the homebrew loader |
| `switch/` | `daybreak.nro`, `haze.nro`, `reboot_to_payload.nro` |

## Size limits

Many parts run in small, fixed memory. The build fails if a part is too large, and prints the sizes at the end:

```text
fusee.bin: 0x1a760 of 0x20000 bytes
```

| Part | Limit in bytes |
| --- | --- |
| `fusee.bin` | 0x20000 |
| `exosphere.bin` | 0xE000 |
| `warmboot.bin` | 0x1800 |
| `mariko_fatal.bin` | 0x1C000 |
| `rebootstub.bin` | 0x1000 |
| `mesosphere.bin` | 0xAA000 |
| Initial processes together | 0x300000 |

The build also prints the free bytes of each fixed memory region of the boot programs, one per line, such as `fusee start: 0x7fe8 of 0x8000 bytes free`. The linker fails if a region is too full.

The build of a release also fails if a program uses a system call that its JSON file does not allow, or has no stack.
