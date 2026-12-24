# atmosphere-oxide

[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

Custom firmware for the Nintendo Switch, a Rust rewrite of [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere) 1.12.3 and not a binding to it.

[Features](#supported-features) · [Quick start](#quick-start) · [Options](#options) · [Documentation](#documentation)

> [!WARNING]
> This firmware has not run on a console. It controls power, memory and storage from the first moment. Use [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere/releases) until it has.

## Supported features

It is made for system versions 1.0.0 to 23.6.1, which were tried in a virtual machine only. It uses the SD card files of Atmosphere and offers the same services and system calls.

| Area | What is there |
| --- | --- |
| Boot | `fusee` payload, secure monitor, kernel, boot screen, sleep and wake |
| emuMMC | On a partition or in files, through [emummc-oxide](https://github.com/homebrew-oxide/emummc-oxide) |
| Homebrew | Homebrew loader override, overlay loaders, `daybreak`, `haze`, reboot to payload |
| System modules | `boot2.flag`, mitm, the service extensions of Atmosphere |
| Mods | LayeredFS, `exefs` replacement, IPS patches, hosts file for DNS |
| Cheats | `dmnt:cht`, cheat files on the SD card |
| Debugging | GDB server, crash and fatal error reports, log manager, connection to a computer |

[Compatibility](docs/compatibility.md) lists the third-party software that ran unchanged.

## Quick start

**A release needs keys, and this repository has none.** Without keys the programs still compile, but the console does not start, so the release command stops before it builds. You make the key file from the source of Atmosphere. With wrong keys the build works too, and the console does not start. The release command also needs `tsec_keygen.bin`, a firmware file that the same source has.

You need [rustup](https://rustup.rs/), which reads `rust-toolchain.toml`, and git. devkitPro is not needed.

```sh
# The repositories must lie next to each other. A release contains emuMMC.
git clone https://github.com/homebrew-oxide/atmosphere-oxide
git clone https://github.com/homebrew-oxide/emummc-oxide
git clone https://github.com/Atmosphere-NX/Atmosphere
# The version of Atmosphere that atmosphere-oxide/NOTICE names.
git -C Atmosphere checkout 5a18bc2f00f87a53d229c65d8060e29eeff40b17
cd atmosphere-oxide
# Read the keys from the source of Atmosphere. Keep the file out of every repository.
cargo ams-pack keys --from ../Atmosphere ../ams-keys.txt
# Build every program and write the release into ../release.
cargo ams-pack build ../release --keys ../ams-keys.txt \
  --tsec-keygen ../Atmosphere/fusee/program/tsec_keygen/tsec_keygen.bin
```

The build takes a few minutes and about 1 GB of disk space. `../release` then has the SD card folder, the same as a `.zip`, and `fusee.bin`. See [Building](docs/building.md).

To use the crates in your own programs, see [atmosphere-libs-oxide](https://github.com/homebrew-oxide/atmosphere-libs-oxide).

## Options

Add these to `cargo ams-pack build`:

| Option | Use it to |
| --- | --- |
| `--variant debug` or `audit` | Build with debug assertions, panic messages and logs. Both build the same |
| `--debug` | Also write a `.zip` with the ELF files |
| `--splash <file>` | Set the boot screen, a BMP of 1280x720 or 720x1280 |
| `--target-dir <folder>` | Set the build folder of cargo |
| `--revision <hex>` | Set the commit that the release names |
| `--allow-missing` | Pack without programs that the source tree does not have. The release is marked as incomplete |

## Documentation

| Guide | Contents |
| --- | --- |
| [Docs index](docs/README.md) | Every page |
| [Building](docs/building.md) | Keys, variants, single programs, output, size limits |
| [Compatibility](docs/compatibility.md) | Existing homebrew, system modules, mods, cheats and patches |
| [Differences from Atmosphere](docs/differences.md) | What behaves differently and why |
| [Testing on a console](docs/testing.md) | How to try it, how to go back, what to try first |
| [Architecture](docs/architecture.md) | Parts, boot order, crates, `unsafe`, tests |

## Development

```sh
cargo test
```

The tests run on your computer and need no console and no keys. To build a release, `emummc-oxide` must lie next to this repository.

## Contributing

Issues are welcome, and so are changes with a test. Run `cargo test` first. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/).

## License

[GPL-2.0-only](LICENSE), the license of Atmosphere. [NOTICE](NOTICE) names the upstream version. `ams-jpeg`, which a release contains, has [its own license](https://github.com/homebrew-oxide/atmosphere-libs-oxide/blob/main/crates/ams-jpeg/LICENSE), and this software is based in part on the work of the Independent JPEG Group.

## Acknowledgments

The design and behavior come from [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere) by SciresM, TuxSH, hexkyz, fincs and its contributors.
