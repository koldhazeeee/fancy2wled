# Third-party software

The Fancy2WLED firmware (the `.bin` files of a release) is built from this repository's own code (MIT, see [LICENSE](LICENSE)) and from the software below, which keeps
its own licence. **The licence texts and copyright notices are in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)**, which every release carries. The exact
versions are pinned in [firmware/Cargo.toml](firmware/Cargo.toml) and [firmware/Cargo.lock](firmware/Cargo.lock).

| Software | Version | Licence | What for |
|---|---|---|---|
| [ESP-IDF](https://github.com/espressif/esp-idf) by Espressif Systems, with the bootloader of the install file | 6.1.1 | Apache-2.0 | the system underneath: tasks, Wi-Fi, networking, the web server, flash storage, updates |
| [mDNS component](https://components.espressif.com/components/espressif/mdns) by Espressif Systems | 1.16.1 | Apache-2.0 | `fancy2wled.local` and finding WLEDs |
| [MQTT component](https://components.espressif.com/components/espressif/mqtt) by Espressif Systems | 1.1.0 | Apache-2.0 | Home Assistant |
| [Rust standard library](https://github.com/rust-lang/rust) | 1.100 (Espressif's build) | MIT (or Apache-2.0) | the language's own library |
| [esp-idf-svc, esp-idf-hal, esp-idf-sys](https://github.com/esp-rs/esp-idf-svc) | 0.54.2, 0.48.0, 0.39.0 | MIT (or Apache-2.0) | ESP-IDF from Rust |
| [serde](https://serde.rs/), [serde_json](https://github.com/serde-rs/json) | 1.0 | MIT (or Apache-2.0) | the JSON of the setup page's API, the config and the Govee commands |
| [ed25519-dalek, curve25519-dalek](https://github.com/dalek-cryptography/curve25519-dalek) | 3.0 | BSD-3-Clause | checking a release's signature |
| [sha2](https://github.com/RustCrypto/hashes) | 0.11 | MIT (or Apache-2.0) | checking a downloaded update |
| Root certificates from [Mozilla's list](https://wiki.mozilla.org/CA), in ESP-IDF's certificate bundle | ESP-IDF 6.1.1 | MPL-2.0 | the secure connection to GitHub |
| [libm](https://github.com/rust-lang/compiler-builtins) | 0.2.16 | MIT, with notices of the code it derives from | the colour mathematics |
| Smaller Rust libraries those use | see the licence file | MIT, Apache-2.0, Zlib or Unlicense | |

ESP-IDF itself carries further components under their own licences: FreeRTOS (MIT), lwIP and wpa_supplicant (BSD), Mbed TLS (taken under Apache-2.0), picolibc (BSD
and similar) and others; ESP-IDF's own list of them is in the licence file.

To rebuild any of this from source, see the README under *Building and testing*. The list of licences is remade with `python tools/third_party_licenses.py`.

## Used when building and testing only (not part of the firmware)

Espressif's Rust toolchain and compilers, espflash, ESP-IDF's build tools, the crates the build scripts and tests use, Python and Node.js.

## Protocols

The Sync Box's sync stream was worked out by observing traffic on the author's own network ([docs/PROTOCOL.md](docs/PROTOCOL.md)). The Govee control and "razer" streaming
commands follow what Govee documents for its LAN API and what is publicly described elsewhere; DDP is the open realtime protocol WLED receives. They are re-implemented
here (and checked against an independent Python version in `tools/reference/`), not copied from another project.

## Trademarks

FancyLEDs, Tuya, WLED, Govee, Home Assistant, M5Stack, Espressif and every other product name used here belong to their owners. This project is not affiliated with or endorsed
by any of them.
