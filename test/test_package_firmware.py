"""The release files' checks (tools/package_firmware.py), on made-up images: python test/test_package_firmware.py"""
import contextlib
import io
import json
import os
import struct
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tools"))

import package_firmware as pf  # noqa: E402

SLOT = 0x330000


def app(mode=b"\x02\x3f", chip=9, mark=True):
    data = bytearray(256)
    data[0] = 0xE9
    data[2:4] = mode
    struct.pack_into("<H", data, 12, chip)
    struct.pack_into("<I", data, 32, 0xABCD5432)
    if mark:
        data[64:64 + len(pf.MARK)] = pf.MARK
    return bytes(data)


def install(body, rows):
    data = bytearray(b"\xff" * (pf.APP_AT + len(body)))
    data[0:4] = b"\xe9\x03\x02\x3f"
    for i, (name, kind, subtype, offset, size) in enumerate(rows):
        struct.pack_into("<2sBBII16sI", data, pf.TABLE_AT + 32 * i, b"\xaa\x50", kind, subtype, offset, size,
                         name.encode("ascii"), 0)
    data[pf.APP_AT:] = body
    return data


def check(name, found, expected):
    if expected is None:
        assert not found, "%s: %s" % (name, found)
    else:
        assert any(expected in problem for problem in found), "%s: %s" % (name, found)
    print("ok", name)


def main():
    check("a good app", pf.app_problems(app(), SLOT), None)
    check("quad flash settings in the header", pf.app_problems(app(mode=b"\x00\x3f"), SLOT), "DIO")
    check("another chip", pf.app_problems(app(chip=5), SLOT), "ESP32-S3")
    check("no mark", pf.app_problems(app(mark=False), SLOT), "mark")
    check("too big", pf.app_problems(app(), 100), "slot")
    check("not an image", pf.app_problems(b"hello", SLOT), "not an app image")

    rows = pf.partitions()
    # the layout on every board in use: moving any of it would lose settings or break updates
    assert [(r[0], r[3], r[4]) for r in rows] == [
        ("nvs", 0x9000, 0x5000), ("otadata", 0xE000, 0x2000), ("app0", 0x10000, 0x330000),
        ("app1", 0x340000, 0x330000), ("spiffs", 0x670000, 0x180000), ("coredump", 0x7F0000, 0x10000)], rows
    print("ok the partition table is the installed one")
    check("a good install image", pf.install_problems(install(app(), rows), app(), rows), None)
    check("another table", pf.install_problems(install(app(), rows[:-1]), app(), rows), "partition table")
    dirty = install(app(), rows)
    dirty[pf.SETTINGS_AT] = 0
    check("settings not blank", pf.install_problems(dirty, app(), rows), "blank")
    check("another app inside", pf.install_problems(install(app(), rows), app(mark=False), rows), "differs")

    told = json.loads(pf.description("1.2.3", b"abc"))
    assert told == {"product": "fancy2wled-atoms3", "version": "1.2.3", "size": 3,
                    "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}, told
    print("ok the description of a release")

    good, errors = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(good), contextlib.redirect_stderr(errors):
        assert pf.main(["--check-version", "v" + pf.version()]) == 0
        assert pf.main(["--check-version", "v0.0.0"]) == 1
    print("ok the tag must match the version")


if __name__ == "__main__":
    main()
