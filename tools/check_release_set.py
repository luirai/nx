"""Build an unsigned release-set.json or verify a signed set (Python 3.11+).

Keep indexes outside the flat assets directory. Offline sign DOMAIN + exact
index bytes with a release key. Store {kid,sig} as <index>.sig using the
updater's base64url encoding. --previous-index is a trusted, previously
verified signed set. The protected pipeline supplies clean main checkouts
with freshly fetched origin/main and initializes the pointer to the previous
index's lowercase raw SHA-256. Only --verify --advance-pointer FILE changes it.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from . import nx_release_sign as sign
else:
    import nx_release_sign as sign

DOMAIN = b"nx.release-set.v1\0"
MANIFEST = "nx-update-v2.json"
REQUIRED_ASSETS = (MANIFEST, "latest.json", "mobile.hap")
VERSION = r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}"
TEMP_ROOTS = {Path(os.environ[k]).resolve() for k in ("TEMP", "TMP", "TMPDIR") if os.getenv(k)}


def check(ok, reason):
    if not ok:
        raise ValueError(reason)


def temporary(path):
    return (any(p.casefold() in {"_wip", "tmp", "temp", "temporary"} for p in path.parts)
            or bool(TEMP_ROOTS.intersection((path, *path.parents))))


def formal(path):
    resolved = path.resolve()
    for candidate in (path.absolute(), resolved):
        check(not temporary(candidate), f"_wip or temporary path: {candidate}")
    check(not path.is_symlink() and not getattr(path, "is_junction", lambda: False)(),
          f"linked path: {path}")
    return resolved


def signed_index(path, trust):
    raw = path.read_bytes()
    signature = sign.load(formal(Path(str(path) + ".sig")).read_bytes())
    try:
        key = sign.decode(trust["release"][signature["kid"]])
        sign.Ed25519PublicKey.from_public_bytes(key).verify(sign.decode(signature["sig"]), DOMAIN + raw)
    except (sign.InvalidSignature, KeyError, TypeError, ValueError) as exc:
        raise ValueError(f"invalid index signature: {path}") from exc
    doc = sign.load(raw)
    check(type(doc["schema"]) is int and doc["schema"] == 1, f"unsupported schema: {path}")
    for field in ("manifest_seq", "harmonyVersionCode"):
        check(type(doc[field]) is int and 0 < doc[field] < 2**53, f"invalid {field}: {path}")
    check(re.fullmatch(VERSION, doc["version"]), f"invalid version: {path}")
    return doc, hashlib.sha256(raw).hexdigest()


def inventory(directory):
    result = {}
    for path in sorted(directory.iterdir()):
        check(formal(path).parent == directory and path.is_file(), f"not a regular asset: {path}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
            result[path.name] = dict(size=os.fstat(stream.fileno()).st_size, sha256=digest)
    return result


def require_assets(assets):
    # The signed update manifest separately determines the executable name.
    for name in REQUIRED_ASSETS:
        check(name in assets, f"missing asset: {name}")


def verify_assets(actual, expected):
    require_assets(expected)
    for name, record in expected.items():
        check(name in actual, f"missing asset: {name}")
        for field in ("size", "sha256"):
            check(type(record[field]) is type(actual[name][field]) and record[field] == actual[name][field],
                  f"{name}: {field} mismatch")
    extra = actual.keys() - expected.keys()
    check(not extra, f"unregistered assets: {sorted(extra)}")


def update(directory, assets, trust):
    raw = (directory / MANIFEST).read_bytes()
    check(assets["latest.json"] == assets[MANIFEST], "latest.json differs from update manifest")
    doc = sign.load(sign.decode(sign.load(raw)["payload"]))
    artifact, = doc["artifacts"]
    name = sign.basename(artifact["asset_name"])
    check(name in assets, f"missing asset: {name}")
    try:
        sign.verify(raw, trust, directory / name)
    except (sign.InvalidSignature, KeyError, ValueError, TypeError) as exc:
        raise ValueError(f"{MANIFEST}: invalid signature, validity period or executable") from exc
    return doc


def verify_main(repo, expected):
    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", "-C", str(repo), *args]).strip()

    check(not git("rev-parse", "--show-prefix"), f"not a repository root: {repo}")
    for ref in ("HEAD", "refs/heads/main", "refs/remotes/origin/main"):
        check(git("rev-parse", "--verify", ref).decode() == expected, f"{repo}: {ref} SHA mismatch")
    check(not git("status", "--porcelain", "--untracked-files=all"), f"dirty tree: {repo}")


def advance(pointer, previous, current):
    # Serialize compare-and-replace across concurrent pipeline invocations.
    staged = pointer.with_name(pointer.name + ".lock")
    stream = staged.open("x", encoding="ascii")
    try:
        with stream:
            check(pointer.read_text("ascii").strip() == previous, "pointer does not match previousIndexSha256")
            stream.write(current + "\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(staged, pointer)
    except BaseException:
        staged.unlink(missing_ok=True)
        raise


def run(args):
    directory = formal(args.assets)
    index = formal(args.index)
    previous = formal(args.previous_index)
    trust_path = formal(args.trust)
    nx_repo = formal(args.nx_repo) if args.nx_repo else None
    hm_repo = formal(args.hm_repo) if args.hm_repo else None
    check(index != previous, "index must differ from previous index")
    check(all(directory not in p.parents for p in (index, previous, trust_path)),
          "keep indexes and trust outside assets")
    trust = sign.load(trust_path.read_bytes())
    old, old_hash = signed_index(previous, trust)
    assets = inventory(directory)
    require_assets(assets)
    if args.build_index:
        doc = dict(schema=1, version=args.version, harmonyVersionCode=args.harmony_version_code,
                   nxMainSha=args.nx_main_sha, hmMainSha=args.hm_main_sha, webSourcePin=args.web_source_pin,
                   contractSha256=args.contract_sha256, assets=assets,
                   previousIndexSha256=old_hash, previousVersion=old["version"])
    else:
        doc, digest = signed_index(index, trust)
        check(doc["previousIndexSha256"] == old_hash, "previousIndexSha256 mismatch")
        check(doc["previousVersion"] == old["version"], "previousVersion mismatch")
        verify_assets(assets, doc["assets"])
    for field, length in (("nxMainSha", 40), ("hmMainSha", 40), ("webSourcePin", 64), ("contractSha256", 64)):
        check(re.fullmatch(rf"[0-9a-f]{{{length}}}", doc[field]), f"invalid {field}")
    manifest = update(directory, assets, trust)
    if args.build_index:
        doc["manifest_seq"] = manifest["manifest_seq"]
    check(doc["version"] == manifest["display_version"], "version mismatch with signed executable")
    check(doc["manifest_seq"] > old["manifest_seq"], "manifest_seq replay or rollback")
    check(doc["manifest_seq"] == manifest["manifest_seq"], "manifest_seq mismatch with signed manifest")
    check(old["harmonyVersionCode"] < doc["harmonyVersionCode"] < 2**53, "harmonyVersionCode must increase")
    if args.build_index:
        raw = sign.dump(doc)
        check(len(raw) <= sign.LIMIT, "index too large")
        with index.open("xb") as stream:
            stream.write(raw)
    elif args.advance_pointer:
        pointer = formal(args.advance_pointer)
        check(directory not in pointer.parents, "pointer must be outside assets")
        check(nx_repo != hm_repo, "expected two distinct repositories")
        verify_main(nx_repo, doc["nxMainSha"])
        verify_main(hm_repo, doc["hmMainSha"])
        # Git checks can take time. Reject changes to the staged release during verification.
        verify_assets(inventory(directory), doc["assets"])
        check(hashlib.sha256(index.read_bytes()).hexdigest() == digest, "index changed during verification")
        check(hashlib.sha256(previous.read_bytes()).hexdigest() == old_hash, "previousIndexSha256 changed")
        advance(pointer, old_hash, digest)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--build-index", action="store_true")
    mode.add_argument("--verify", action="store_true")
    for name in ("assets", "index", "previous-index", "trust"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("advance-pointer", "nx-repo", "hm-repo"):
        parser.add_argument("--" + name, type=Path)
    fields = ("version", "harmony-version-code", "nx-main-sha", "hm-main-sha", "web-source-pin", "contract-sha256")
    for name in fields:
        parser.add_argument("--" + name, type=int if name == "harmony-version-code" else str)
    args = parser.parse_args(argv)
    for name in fields:
        if args.build_index != (getattr(args, name.replace("-", "_")) is not None):
            parser.error(f"--{name} is required only with --build-index")
    if args.advance_pointer and not (args.verify and args.nx_repo and args.hm_repo):
        parser.error("--advance-pointer requires --verify, --nx-repo and --hm-repo")
    try:
        run(args)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.CalledProcessError,
            RecursionError, OverflowError) as exc:
        print(f"release set: {exc}", file=sys.stderr)
        return 1
    print("OK" if args.verify else "Index built. Offline signature required before verification.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
