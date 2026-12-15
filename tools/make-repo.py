#!/usr/bin/env python3
"""Build a static Synology Package Center source for GitHub Pages.

    tools/make-repo.py <dir-with-spks> <site-dir> <base-url>

DSM asks a package source for its catalogue with a GET request like
``<source-url>?language=enu&arch=alpine&major=7&...``. GitHub Pages ignores the
query string, so the site gets one folder per (DSM major, CPU family); each
folder's ``index.html`` is the JSON catalogue for exactly that combination:

    <base-url>/dsm7/armv7/     DS1515 (alpine), DS715, DS2015xs, ...
    <base-url>/dsm7/x86_64/    DS1515+ (avoton), DS918+, ...
    <base-url>/dsm6/i686/      DS214play / DS415play (evansport)

The .spk files are copied next to the catalogue so Package Center downloads
them from the same host without redirects.
"""
import hashlib
import json
import os
import re
import shutil
import sys
import tarfile

NAME_RE = re.compile(r"^PBSAgent-(?P<arch>[a-z0-9_]+)-(?P<version>[0-9.]+-\d+)-dsm(?P<dsm>\d)\.spk$")


def read_info(spk_path):
    with tarfile.open(spk_path, "r:") as tar:
        data = tar.extractfile("INFO").read().decode()
    info = {}
    for line in data.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            info[k.strip()] = v.strip().strip('"')
    return info


def md5(path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main():
    if len(sys.argv) != 4:
        print(__doc__)
        return 1
    src, site, base = sys.argv[1], sys.argv[2], sys.argv[3].rstrip("/")
    os.makedirs(site, exist_ok=True)
    found = []
    for name in sorted(os.listdir(src)):
        m = NAME_RE.match(name)
        if not m:
            continue
        found.append((m, os.path.join(src, name)))
    if not found:
        print("no .spk files found", file=sys.stderr)
        return 1

    icons = os.path.join(site, "icons")
    os.makedirs(icons, exist_ok=True)
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    for icon in ("icon_72.png", "icon_256.png"):
        shutil.copy(os.path.join(root, "package", "ui", "images", icon), os.path.join(icons, icon))

    index_rows = []
    for m, path in found:
        arch, version, dsm = m["arch"], m["version"], m["dsm"]
        info = read_info(path)
        rel = f"dsm{dsm}/{arch}"
        out_dir = os.path.join(site, rel)
        os.makedirs(out_dir, exist_ok=True)
        spk_name = os.path.basename(path)
        shutil.copy(path, os.path.join(out_dir, spk_name))
        pkg = {
            "package": info.get("package", "PBSAgent"),
            "version": version,
            "dname": info.get("displayname", "PBS Agent"),
            "desc": info.get("description", ""),
            "price": 0,
            "download_count": 0,
            "recent_download_count": 0,
            "link": f"{base}/{rel}/{spk_name}",
            "size": os.path.getsize(path),
            "md5": md5(path),
            "thumbnail": [f"{base}/icons/icon_72.png", f"{base}/icons/icon_256.png"],
            "thumbnail_retina": [f"{base}/icons/icon_256.png"],
            "snapshot": [],
            "qinst": True,
            "qstart": True,
            "qupgrade": True,
            "depsers": None,
            "deppkgs": None,
            "conflictpkgs": None,
            "start": True,
            "maintainer": info.get("maintainer", ""),
            "maintainer_url": info.get("maintainer_url", ""),
            "distributor": info.get("distributor", ""),
            "distributor_url": info.get("distributor_url", ""),
            "support_url": info.get("support_url", ""),
            "changelog": "",
            "beta": False,
            "thirdparty": True,
            "category": 0,
            "subcategory": 0,
            "type": 0,
            "silent_install": False,
            "silent_uninstall": False,
            "silent_upgrade": True,
            "auto_upgrade_from": None,
        }
        catalogue = {"packages": [pkg], "keyrings": []}
        text = json.dumps(catalogue, indent=1)
        # index.html is what Pages serves for the folder URL; packages.json for humans/tools.
        for fname in ("index.html", "packages.json"):
            with open(os.path.join(out_dir, fname), "w") as f:
                f.write(text)
        index_rows.append((dsm, arch, info.get("arch", ""), f"{base}/{rel}/", spk_name, version))
        print(f"{rel}: {spk_name}")

    rows = "\n".join(
        f"<tr><td>DSM {d}</td><td>{a}</td><td><code>{u}</code></td><td><a href=\"{u}{s}\">{s}</a></td>"
        f"<td class=p>{p}</td></tr>"
        for d, a, p, u, s, v in sorted(index_rows, key=lambda r: (-int(r[0]), r[1]))
    )
    # The docs site owns index.html when both are published together.
    landing = "packages.html" if os.path.exists(os.path.join(site, "index.html")) else "index.html"
    with open(os.path.join(site, landing), "w") as f:
        f.write(PAGE.replace("@ROWS@", rows).replace("@BASE@", base))
    print(f"landing page: {landing}")
    with open(os.path.join(site, ".nojekyll"), "w") as f:
        f.write("")
    return 0


PAGE = """<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>PBS Agent for Synology - package source</title>
<style>body{font:14px/1.5 system-ui,sans-serif;max-width:1000px;margin:40px auto;padding:0 16px;color:#223}
code{background:#f1f4f7;padding:1px 5px;border-radius:3px}table{border-collapse:collapse;width:100%}
td,th{border-bottom:1px solid #e5e8ec;padding:6px 8px;text-align:left;vertical-align:top}.p{font-size:11px;color:#778}</style></head>
<body><h1><img src="icons/icon_72.png" width="40" style="vertical-align:middle"> PBS Agent for Synology</h1>
<p>Back up Synology shared folders to a Proxmox Backup Server.
Source code and documentation: <a href="https://github.com/jwklijnsma/pbs-synology">github.com/jwklijnsma/pbs-synology</a>.</p>
<h2>Add as a Package Center source</h2>
<ol><li>Package Center &rsaquo; Settings &rsaquo; General: set <b>Trust Level</b> to <i>Any publisher</i>.</li>
<li>Package Center &rsaquo; Settings &rsaquo; Package Sources &rsaquo; Add: use the URL of the row that matches your DSM version and CPU.</li>
<li>Open the <i>Community</i> tab and install <b>PBS Agent</b>. Updates show up there too.</li></ol>
<p>Or download the .spk and use <b>Manual Install</b>.</p>
<table><tr><th>DSM</th><th>CPU family</th><th>Package source URL</th><th>Download</th><th>Synology platforms</th></tr>
@ROWS@</table>
<p>Not sure? DS1515/DS715/DS2015xs (Annapurna Alpine) = <b>armv7</b>; DS1515+/DS415+/DS918+ and other Intel/AMD = <b>x86_64</b>;
DS214play/DS415play (Atom CE5335) = <b>i686</b>.</p>
</body></html>
"""

if __name__ == "__main__":
    sys.exit(main())
