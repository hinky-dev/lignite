#!/usr/bin/env python3
"""Writes the notices of everything that is built into a Lignite release.

A release is one binary with the web console inside it. The Rust crates it is
compiled from and the libraries and fonts of the console are other people's
work, under licences (MIT, Apache 2.0, BSD, ISC, the Open Font License) that
ask for their copyright notice and licence text to travel with copies. This
gathers those into one text file:

    scripts/third-party-notices.py OUTPUT

It reads what is already on disk: the crates Cargo has downloaded (run
`cargo fetch` or a build first) and `ui/node_modules` (run `npm ci` first).
Only what ends up in the binary is listed: crates for Linux, without those
used for tests only, and the console's runtime packages. Identical licence
texts are printed once, with every component they apply to. A component that
ships no licence file is listed with the licence it declares.

The release build runs this and puts the result in the console (the
"Licences" link in its footer) and beside the binary in the release archive.
"""
import collections
import hashlib
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OWN = {"lignite", "lignite-core"}
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|unlicense|notice)([-_.].*)?$", re.I)


def licence_files(folder):
    """The licence and notice files at the top of a package, by name."""
    try:
        names = sorted(n for n in os.listdir(folder) if LICENCE_FILE.match(n) and os.path.isfile(os.path.join(folder, n)))
    except OSError:
        return []
    out = []
    for name in names:
        try:
            text = open(os.path.join(folder, name), encoding="utf-8", errors="replace").read().strip()
        except OSError:
            continue
        if text:
            out.append((name, text))
    return out


def crates():
    """Every crate compiled into the Linux binary: (name, version, declared licence, folder)."""
    found = {}
    for target in ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"):
        meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target], cwd=HERE, check=True, capture_output=True, text=True).stdout)
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        start = [i for i, p in packages.items() if p["name"] == "lignite"]
        seen, queue = set(start), list(start)
        while queue:
            for dep in nodes[queue.pop()]["deps"]:
                # Not what is only needed to run the tests.
                if dep["pkg"] not in seen and any(k.get("kind") in (None, "build") for k in dep["dep_kinds"]):
                    seen.add(dep["pkg"])
                    queue.append(dep["pkg"])
        for i in seen:
            p = packages[i]
            if p["name"] not in OWN:
                found[(p["name"], p["version"])] = (p["name"], p["version"], p.get("license") or "see its licence file", os.path.dirname(p["manifest_path"]))
    return sorted(found.values())


def console_packages():
    """The console's runtime packages and what they in turn need: (name, version, declared licence, folder)."""
    modules = os.path.join(HERE, "ui", "node_modules")
    wanted = list(json.load(open(os.path.join(HERE, "ui", "package.json"))).get("dependencies", {}))
    found = {}
    while wanted:
        name = wanted.pop()
        folder = os.path.join(modules, *name.split("/"))
        if name in found or not os.path.isfile(os.path.join(folder, "package.json")):
            continue
        package = json.load(open(os.path.join(folder, "package.json")))
        licence = package.get("license")
        found[name] = (name, package.get("version", ""), licence if isinstance(licence, str) else "see its licence file", folder)
        wanted.extend(package.get("dependencies", {}))
    return sorted(found.values())


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    groups = collections.OrderedDict()  # text hash -> (file name, text, [components])
    bare = []
    count = 0
    for kind, components in (("Rust crate", crates()), ("console package", console_packages())):
        for name, version, declared, folder in components:
            count += 1
            label = f"{name} {version} ({kind}; {declared})"
            files = licence_files(folder)
            if not files:
                bare.append(label)
            for file_name, text in files:
                key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
                # A package that ships the same text under two names is still one component.
                labels = groups.setdefault(key, (file_name, text, []))[2]
                if label not in labels:
                    labels.append(label)
    rule = "=" * 78
    out = [
        "Lignite: notices for the software built into it",
        "",
        "Lignite itself is licensed under the Apache License, Version 2.0 (see LICENSE).",
        f"A release also contains the {count} components below, each under its own",
        "licence. Identical licence texts are printed once, after the list of the",
        "components they apply to.",
        "",
    ]
    if bare:
        out += [rule, "These ship no licence file of their own; each is used under the licence it declares:", ""] + [f"  {b}" for b in bare] + [""]
    for file_name, text, labels in sorted(groups.values(), key=lambda g: (-len(g[2]), g[2][0])):
        out += [rule] + [f"  {label}" for label in labels] + ["", f"  ({file_name})", rule, "", text, ""]
    with open(sys.argv[1], "w", encoding="utf-8") as f:
        f.write("\n".join(out))
    print(f"{sys.argv[1]}: {count} components, {len(groups)} distinct licence texts, {len(bare)} without a licence file", file=sys.stderr)


if __name__ == "__main__":
    main()
