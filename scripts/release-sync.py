#!/usr/bin/env python3
"""Shared release helpers: version stamping + cnb.cool mirror sync.

Usage:
  python scripts/release-sync.py stamp <version>
  python scripts/release-sync.py prepare-cnb <version>   # reads CNB_TOKEN from env
  python scripts/release-sync.py upload-cnb <version> <file> [file...]
"""
import json
import os
import pathlib
import re
import subprocess
import sys

SLUG = "innerseacn/rsTxtSearcher"
API = f"https://api.cnb.cool/{SLUG}"


def run(cmd, **kwargs):
    # Windows 默认 cp1252 无法解码 cnb 响应里的中文；强制 UTF-8。
    return subprocess.run(cmd, check=True, encoding="utf-8", errors="replace", **kwargs)


def token():
    t = os.environ.get("CNB_TOKEN", "")
    if not t:
        raise SystemExit("CNB_TOKEN missing")
    return t


def stamp(version):
    def replace(path, pattern):
        p = pathlib.Path(path)
        with p.open("r", encoding="utf-8", newline="") as f:
            s = f.read()
        s2, n = re.subn(pattern, lambda m: m.group(1) + version + m.group(3), s, count=1)
        if n != 1:
            raise SystemExit(f"version field not found in {path}")
        with p.open("w", encoding="utf-8", newline="") as f:
            f.write(s2)

    replace("Cargo.toml", r'(?m)^(version = ")([^"]+)(")')
    replace("crates/app/tauri.conf.json", r'("version": ")([^"]+)(")')
    replace("package.json", r'("version": ")([^"]+)(")')
    print("stamped version", version)


def find_cnb_release(tag, t):
    out = run(
        ["curl", "-s", "-H", "Accept: application/json", "-H", f"Authorization: Bearer {t}",
         f"{API}/-/releases?tag_name={tag}"],
        capture_output=True, text=True,
    ).stdout
    data = json.loads(out)
    return data[0]["id"] if data else ""


def ensure_cnb_release(version, t):
    tag = f"v{version}"
    # Token only in the push URL, never written into git remote/config.
    push_url = f"https://cnb:{t}@cnb.cool/{SLUG}.git"
    run(["git", "push", push_url, "HEAD:main"])
    # Re-running a release must not try to clobber an existing tag on cnb.
    tags = run(["git", "ls-remote", "--tags", push_url, f"refs/tags/{tag}"],
               capture_output=True, text=True).stdout.strip()
    if tags:
        print("cnb tag already exists:", tag)
    else:
        run(["git", "push", push_url, f"HEAD:refs/tags/{tag}"])

    rid = find_cnb_release(tag, t)
    if not rid:
        body = json.dumps({
            "tag_name": tag,
            "name": f"rsTxtSearcher {version}",
            "body": (f"与 GitHub Release v{version} 一致，含 Windows 安装包与 macOS 安装包。"
                     "均未做代码签名。校验请用同目录的 .sha256 文件。"),
            "is_draft": False,
            "is_prerelease": False,
            "make_latest": "true",
        })
        out = run(
            ["curl", "-fsS", "-X", "POST", "-H", "Accept: application/json",
             "-H", "Content-Type: application/json", "-H", f"Authorization: Bearer {t}",
             f"{API}/-/releases", "-d", body],
            capture_output=True, text=True,
        ).stdout
        rid = json.loads(out).get("id", "")
        if not rid:
            raise SystemExit(f"cnb release create failed: {out}")
    print("cnb release id:", rid)


def upload_cnb(version, files, t):
    tag = f"v{version}"
    rid = find_cnb_release(tag, t)
    if not rid:
        raise SystemExit(f"cnb release not found for {tag}; run prepare-cnb first")
    for f in files:
        name = pathlib.Path(f).name
        size = pathlib.Path(f).stat().st_size
        out = run(
            ["curl", "-fsS", "-X", "POST", "-H", "Accept: application/json",
             "-H", "Content-Type: application/json", "-H", f"Authorization: Bearer {t}",
             f"{API}/-/releases/{rid}/asset-upload-url",
             "-d", json.dumps({"asset_name": name, "overwrite": True, "size": size})],
            capture_output=True, text=True,
        ).stdout
        info = json.loads(out)
        url, verify = info.get("upload_url", ""), info.get("verify_url", "")
        if not url or not verify:
            raise SystemExit(f"upload url failed for {name}: {out}")
        run(["curl", "-fsS", "-X", "PUT", "-H", "Accept: application/json",
             "-H", f"Authorization: Bearer {t}", "-T", f, url])
        run(["curl", "-fsS", "-X", "POST", "-H", "Accept: application/json",
             "-H", f"Authorization: Bearer {t}", verify],
            stdout=subprocess.DEVNULL)
        print("uploaded", name)
    print("cnb sync done")


def main():
    cmd = sys.argv[1]
    if cmd == "stamp":
        stamp(sys.argv[2])
    elif cmd == "prepare-cnb":
        ensure_cnb_release(sys.argv[2], token())
    elif cmd == "upload-cnb":
        upload_cnb(sys.argv[2], sys.argv[3:], token())
    else:
        raise SystemExit(f"unknown command: {cmd}")


if __name__ == "__main__":
    main()
