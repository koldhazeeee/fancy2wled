#!/usr/bin/env python3
"""Make the two files of a release from a built Rust firmware, and check them.

    python tools/package_firmware.py                        # after `cargo build --release` in firmware/
    python tools/package_firmware.py --check-version v0.6.0  # does the tag match the version? (nothing is built)

  fancy2wled-atoms3-<version>.bin          the app alone: what the setup page's *Firmware updates* takes
  fancy2wled-atoms3-<version>-install.bin  a first install over USB, written at address 0: bootloader, partition table
                                           and app. Its settings area is blank, so it ERASES the settings of a board.
  update.json                              what boards are told about this release (version, size, SHA-256 of the app);
                                           signed afterwards, away from GitHub (release-tool/)
  SHA256SUMS.txt                           checksums of the two images

Needs espflash (docs/rust-port/PLAN.md). The build directory is CARGO_TARGET_DIR, or firmware/target.
"""
import argparse
import csv
import hashlib
import json
import os
import re
import struct
import subprocess
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FIRMWARE = os.path.join(ROOT, "firmware")
PARTITIONS = os.path.join(FIRMWARE, "partitions.csv")

MARK = b"FANCY2WLED-IMAGE-MARK-1"
# byte 2 is the flash mode (2 = DIO; a quad bootloader switches to QIO by itself), byte 3 the size and speed (8 MB,
# 80 MHz): the bootloader installed with the C++ firmware takes both from the application's header
FLASH_HEADER = bytes((0x02, 0x3F))
CHIP_ESP32S3 = 9
TABLE_AT = 0x8000
SETTINGS_AT, APP_AT = 0x9000, 0x10000
PARTITION_TYPES = {"app": 0, "data": 1}
PARTITION_SUBTYPES = {"ota": 0x00, "nvs": 0x02, "coredump": 0x03, "spiffs": 0x82, "ota_0": 0x10, "ota_1": 0x11}


def version():
    """The firmware's version, which the workspace's must equal (the board reports the firmware's)."""
    found = []
    for path in (os.path.join(FIRMWARE, "Cargo.toml"), os.path.join(ROOT, "Cargo.toml")):
        with open(path, encoding="utf-8") as f:
            match = re.search(r'^version = "([^"]+)"', f.read(), re.M)
        if not match:
            raise ValueError("no version in %s" % path)
        found.append(match.group(1))
    if found[0] != found[1]:
        raise ValueError("firmware/Cargo.toml says %s, Cargo.toml says %s" % tuple(found))
    return found[0]


def partitions(path=PARTITIONS):
    """[(name, type, subtype, offset, size)] as the CSV gives them."""
    rows = []
    with open(path, encoding="utf-8") as f:
        for row in csv.reader(line for line in f if line.strip() and not line.startswith("#")):
            name, kind, subtype, offset, size = (cell.strip() for cell in row[:5])
            rows.append((name, PARTITION_TYPES[kind], PARTITION_SUBTYPES[subtype], int(offset, 0), int(size, 0)))
    return rows


def table_in(image):
    """The partition table stored in a whole-flash image, in the same form."""
    rows = []
    for at in range(TABLE_AT, TABLE_AT + 0xC00, 32):
        magic, kind, subtype, offset, size, name = struct.unpack_from("<2sBBII16s", image, at)
        if magic != b"\xaa\x50":
            break
        rows.append((name.split(b"\0")[0].decode("ascii"), kind, subtype, offset, size))
    return rows


def app_problems(app, slot):
    """What would stop a board taking this image as an update."""
    problems = []
    if len(app) < 36 or app[0] != 0xE9:
        return ["not an app image"]
    if app[2:4] != FLASH_HEADER:
        problems.append("flash settings %s, not DIO 80 MHz 8 MB" % app[2:4].hex())
    if struct.unpack_from("<H", app, 12)[0] != CHIP_ESP32S3:
        problems.append("not built for the ESP32-S3")
    if struct.unpack_from("<I", app, 32)[0] != 0xABCD5432:
        problems.append("no application descriptor")
    if MARK not in app:
        problems.append("the Fancy2WLED mark is missing, so the setup page would refuse it")
    if len(app) > slot:
        problems.append("%d bytes does not fit a %d byte slot" % (len(app), slot))
    return problems


def install_problems(image, app, rows):
    """What would stop a blank board starting from this image."""
    problems = []
    if len(image) < APP_AT + len(app):
        return ["too short to hold the app"]
    if image[0] != 0xE9 or image[2:4] != FLASH_HEADER:
        problems.append("no bootloader for DIO 80 MHz 8 MB at address 0")
    if table_in(image) != rows:
        problems.append("its partition table is not the one in firmware/partitions.csv")
    if image[SETTINGS_AT:APP_AT].count(0xFF) != APP_AT - SETTINGS_AT:
        problems.append("the settings and update-slot records are not blank")
    if image[APP_AT:APP_AT + len(app)] != app:
        problems.append("the app inside differs from the update image")
    return problems


def description(name_version, app):
    """update.json: what a board believes about a release once the signature over it checks out."""
    doc = {"product": "fancy2wled-atoms3", "version": name_version, "size": len(app),
           "sha256": hashlib.sha256(app).hexdigest()}
    return json.dumps(doc, sort_keys=True) + "\n"


def espflash(elf, out, extra):
    subprocess.run(["espflash", "save-image", "--chip", "esp32s3", "--flash-mode", "dio", "--flash-freq", "80mhz",
                    "--flash-size", "8mb", "--skip-update-check"] + extra + [elf, out], check=True)


def read(path):
    with open(path, "rb") as f:
        return f.read()


def package(target, out):
    built = os.path.join(target, "xtensa-esp32s3-espidf", "release")
    elf, bootloader = os.path.join(built, "fwb-firmware"), os.path.join(built, "bootloader.bin")
    for path in (elf, bootloader):
        if not os.path.isfile(path):
            raise ValueError("%s is missing: build the firmware first" % path)
    os.makedirs(out, exist_ok=True)
    name = "fancy2wled-atoms3-%s" % version()
    app_file = os.path.join(out, name + ".bin")
    install_file = os.path.join(out, name + "-install.bin")
    espflash(elf, app_file, [])
    espflash(elf, install_file, ["--merge", "--skip-padding", "--bootloader", bootloader,
                                 "--partition-table", PARTITIONS, "--target-app-partition", "app0"])

    rows = partitions()
    app, install = read(app_file), read(install_file)
    slot = next(size for part, _, _, _, size in rows if part == "app0")
    problems = ["%s: %s" % (app_file, p) for p in app_problems(app, slot)]
    problems += ["%s: %s" % (install_file, p) for p in install_problems(install, app, rows)]
    if problems:
        raise ValueError("\n".join(problems))

    with open(os.path.join(out, "update.json"), "w", encoding="ascii", newline="\n") as f:
        f.write(description(version(), app))
    with open(os.path.join(out, "SHA256SUMS.txt"), "w", encoding="ascii", newline="\n") as sums:
        for path, data in ((app_file, app), (install_file, install)):
            sums.write("%s  %s\n" % (hashlib.sha256(data).hexdigest(), os.path.basename(path)))
    print("%s: %d bytes, %.0f %% of the update slot" % (app_file, len(app), 100.0 * len(app) / slot))
    print("%s: %d bytes" % (install_file, len(install)))
    return app_file


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--target-dir", default=os.environ.get("CARGO_TARGET_DIR") or os.path.join(FIRMWARE, "target"))
    ap.add_argument("--out", default=os.path.join(FIRMWARE, "out"))
    ap.add_argument("--check-version", metavar="TAG", help="only check that TAG is v<version>")
    a = ap.parse_args(argv)
    try:
        if a.check_version:
            if a.check_version != "v" + version():
                raise ValueError("tag %s does not match version %s in Cargo.toml" % (a.check_version, version()))
            print(version())
        else:
            package(a.target_dir, a.out)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
