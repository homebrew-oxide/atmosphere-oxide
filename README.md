# atmosphere-oxide

[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

atmosphere-oxide is custom firmware for the Nintendo Switch, a Rust rewrite of [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere) and not a binding to it.

> [!WARNING]
> This firmware is in development and has not run on a console. It controls power, memory and storage at boot. Do not install it on a console that you want to keep.

## Parts

| Folder | What it is |
|---|---|
| `fusee` | Boot loader |
| `exosphere` | Secure monitor |
| `mesosphere` | Kernel and its loader |
| `stratosphere` | System programs |
| `troposphere` | Homebrew programs, such as daybreak |
| `thermosphere` | Start of a hypervisor |
| `emummc` | Redirects the internal storage to the SD card |
| `crates` | Libraries that the parts share |

## Development

Put [libnx-oxide](https://github.com/homebrew-oxide/libnx-oxide) and [deko3d-oxide](https://github.com/homebrew-oxide/deko3d-oxide) in the same folder as this repository, then run the tests on your computer:

```sh
cargo test
```

Keys are not part of this repository. The build reads them from a file that you create from the original source.

## Contributing

Issues are welcome, and so are changes with a test. Run `cargo test` first. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/).

## License

[GPL-2.0-only](LICENSE), the license of Atmosphere. [NOTICE](NOTICE) names the upstream version. A few crates have their own license file.

## Acknowledgments

The design and behavior come from [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere) by SciresM, TuxSH, hexkyz, fincs and its contributors. emuMMC comes from [m4xw](https://github.com/m4xw/emuMMC) and CTCaer.
