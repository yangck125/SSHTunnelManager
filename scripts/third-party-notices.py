"""Writes THIRD-PARTY-NOTICES.txt for the crates and fonts built into the application.

usage: python scripts/third-party-notices.py <target-triple> <output-file>

Walks the normal (non-build, non-dev) dependency graph for the given target from
`cargo metadata` and includes each crate's license files (LICENSE*, COPYING*, NOTICE*).
"""
import json
import os
import subprocess
import sys

FONT_LICENSE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../web/fonts/OFL.txt")
LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense")
FALLBACK_TEXT = {
    # The vendored crate ships without a license file; upstream (webview2-rs) is MIT, as are its sibling crates.
    "webview2-com-sys": "MIT License\n\nCopyright (c) Microsoft Corporation.\n",
}
FALLBACK_TEXT["webview2-com"] = FALLBACK_TEXT["webview2-com-macros"] = FALLBACK_TEXT["webview2-com-sys"]


def main():
    target = sys.argv[1]
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        check=True, capture_output=True, text=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]

    seen, stack = set(), [root]
    while stack:
        for dep in nodes[stack.pop()]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                stack.append(dep["pkg"])

    out = open(sys.argv[2], "w", encoding="utf-8", newline="\n")
    out.write("SSH Tunnel Manager includes the following third-party software.\n\n")
    out.write("The Rust standard library (https://github.com/rust-lang/rust) is licensed under\n"
              "the MIT license or the Apache License 2.0.\n\n")
    with open(FONT_LICENSE, encoding="utf-8") as f:
        out.write("=" * 78 + "\nInter and JetBrains Mono fonts\n\n" + f.read() + "\n")
    printed = {}  # license text -> first crate that printed it
    for pkg in sorted((packages[i] for i in seen), key=lambda p: (p["name"].lower(), p["version"])):
        directory = os.path.dirname(pkg["manifest_path"])
        files = sorted(f for f in os.listdir(directory)
                       if f.lower().startswith(LICENSE_PREFIXES) and os.path.isfile(os.path.join(directory, f)))
        out.write("=" * 78 + "\n")
        out.write(f"{pkg['name']} {pkg['version']}\n")
        out.write(f"License: {pkg.get('license') or 'see below'}\n")
        if pkg.get("repository"):
            out.write(f"Source: {pkg['repository']}\n")
        out.write("\n")
        texts = []
        for name in files:
            with open(os.path.join(directory, name), encoding="utf-8", errors="replace") as f:
                texts.append(f.read().strip() + "\n")
        if not texts and pkg["name"] in FALLBACK_TEXT:
            texts.append(FALLBACK_TEXT[pkg["name"]])
        body = "\n".join(texts) if texts else "(no license file shipped with the crate)\n"
        if body in printed:
            out.write(f"Same license text as {printed[body]} above.\n")
        else:
            printed[body] = f"{pkg['name']} {pkg['version']}"
            out.write(body)
        out.write("\n")
    out.close()


if __name__ == "__main__":
    main()
