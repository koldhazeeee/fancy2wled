#!/usr/bin/env python3
"""Write THIRD_PARTY_LICENSES.txt: the licence texts of everything built into the firmware, from the sources it is built
from. Run it again after raising ESP-IDF, a component or a crate (and update the table in THIRD_PARTY_NOTICES.md):

    python tools/third_party_licenses.py

Needs the firmware to have been built once on this computer (cargo, and ESP-IDF under ~/.espressif).
"""
import glob
import json
import os
import re
import subprocess
import sys
import unicodedata

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FIRMWARE = os.path.join(ROOT, "firmware")
IDF = os.path.join(os.path.expanduser("~"), ".espressif", "esp-idf", "v6.1.1")
OUT = os.path.join(ROOT, "THIRD_PARTY_LICENSES.txt")

# (heading, file below ESP-IDF)
IDF_TEXTS = [
    ("ESP-IDF, with Espressif's mDNS and MQTT components and its Wi-Fi libraries; also Mbed TLS as used here: "
     "Apache Licence 2.0", "LICENSE"),
    ("ESP-IDF's own list of the software inside it and its copyright holders", "docs/en/COPYRIGHT.rst"),
    ("FreeRTOS kernel", "components/freertos/FreeRTOS-Kernel/LICENSE.md"),
    ("lwIP", "components/lwip/lwip/COPYING"),
    ("wpa_supplicant (BSD licence, text below)", "components/wpa_supplicant/COPYING"),
    ("HTTP parser", "components/http_parser/LICENSE.txt"),
    ("picolibc, the C library", "components/esp_libc/COPYING.picolibc"),
]

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""

BSD3 = """Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
   disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following
   disclaimer in the documentation and/or other materials provided with the distribution.
3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products
   derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""

ZLIB = """This software is provided 'as-is', without any express or implied warranty. In no event will the authors be held
liable for any damages arising from the use of this software.

Permission is granted to anyone to use this software for any purpose, including commercial applications, and to alter it
and redistribute it freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim that you wrote the original software.
2. Altered source versions must be plainly marked as such, and must not be misrepresented as being the original software.
3. This notice may not be removed or altered from any source distribution."""


def ascii_only(text):
    text = text.replace("\u00a9", "(c)").replace("\u2019", "'").replace("\u201c", '"').replace("\u201d", '"')
    text = text.replace("\u2013", "-").replace("\u2014", "-").replace("\r\n", "\n")
    return unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode("ascii")


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def cargo(*args):
    return subprocess.run(("cargo",) + args, cwd=FIRMWARE, check=True, capture_output=True, encoding="utf-8").stdout


def crates():
    """The crates compiled into the image (no build scripts' or macros' own), with what their files say."""
    tree = cargo("tree", "-e", "normal,no-proc-macro", "--target", "xtensa-esp32s3-espidf", "--prefix", "none",
                 "--locked")
    wanted = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    found = []
    for package in json.loads(cargo("metadata", "--format-version", "1", "--locked"))["packages"]:
        if (package["name"], "v" + package["version"]) not in wanted or package["name"].startswith("fwb"):
            continue
        folder = os.path.dirname(package["manifest_path"])
        notices = []
        for path in sorted(glob.glob(os.path.join(folder, "*"))):
            if re.match(r"(?i)(licen[sc]e|copying|notice)", os.path.basename(path)) and os.path.isfile(path):
                notices += [line.strip() for line in read(path).splitlines()
                            if re.match(r"(?i)\s*copyright\s+(\(c\)|[0-9])", line)]
        authors = ", ".join(a.split("<")[0].strip() for a in package["authors"])
        holder = "; ".join(dict.fromkeys(notices)) or "Copyright (c) " + (authors or "the %s authors" % package["name"])
        found.append((package["name"], package["version"], package["license"], holder, folder))
    return sorted(found)


def main():
    if not os.path.isdir(IDF):
        print("ESP-IDF is not at %s: build the firmware first" % IDF, file=sys.stderr)
        return 1
    parts = ["Licences of the software built into the Fancy2WLED firmware. What each is used for, and which licence is\n"
             "taken where there is a choice: THIRD_PARTY_NOTICES.md. Written by tools/third_party_licenses.py."]

    def section(heading, text):
        parts.append("%s\n%s\n%s\n\n%s" % ("=" * 118, heading, "=" * 118, text.strip("\n")))

    for heading, name in IDF_TEXTS:
        section(heading, read(os.path.join(IDF, name)))

    found = crates()
    listed = "\n".join("%s %s (%s)\n    %s" % (name, version, licence, holder)
                       for name, version, licence, holder, _ in found)
    section("Rust libraries (crates) and their copyright holders", listed)
    libm = next(folder for name, _, _, _, folder in found if name == "libm")
    section("libm: its own notices, which include those of the code it is derived from",
            read(os.path.join(libm, "LICENSE.txt")))
    section("MIT licence: the Rust libraries above that offer it, and the Rust standard library\n"
            "(Copyright (c) The Rust Project Developers)", MIT)
    section("BSD 3-clause licence: wpa_supplicant (Copyright (c) 2002-2022 Jouni Malinen and contributors), the TLSF memory\n"
            "allocator (Copyright (c) 2006-2016 Matthew Conte) and the Rust libraries above under BSD-3-Clause", BSD3)
    section("Root certificates: Mozilla's list as carried by ESP-IDF, under the Mozilla Public License 2.0\n"
            "(https://mozilla.org/MPL/2.0/); the source is components/mbedtls/esp_crt_bundle in ESP-IDF", "")
    section("Zlib licence: const_format, konst, konst_macro_rules", ZLIB)

    with open(OUT, "w", encoding="ascii", newline="\n") as f:
        f.write(ascii_only("\n\n".join(parts)) + "\n")
    print("%s: %d crates, %d KB" % (OUT, len(found), os.path.getsize(OUT) // 1024))
    return 0


if __name__ == "__main__":
    sys.exit(main())
