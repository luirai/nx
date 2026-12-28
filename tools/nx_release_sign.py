"""Offline nx v2 signing (Python 3.11+, cryptography >= 40).

keygen DIR KID creates encrypted KID.pem and public KID.json outside Git.
Merge public entries into NX_UPDATE_TRUST for the build, e.g.
{"roots":{"root":"..."},"threshold":1,"release":{"daily":"..."}}
Sign with --key PATH/KID.pem once per signer. Keep keys on encrypted offline
media. Only the public trust JSON belongs on the build machine.

update --key daily.pem --out OUT --seq 5 --repo 123 --tag v0.1.0 --exe nx.exe
discovery --key root.pem --out OUT --seq 1 --repo 123 --host cdn.example.org
verify OUT/nx-update-v2.json --trust public.json --exe nx.exe
verify OUT/nx-discovery-v2.json --trust public.json
"""
import argparse
import base64
import getpass
import hashlib
import json
import re
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import serialization as ser
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

DOMAIN = b"nx.desktop.update.v2\0"
LIMIT = 256 * 1024


def require(condition):
    if not condition:
        raise ValueError("invalid release input")


def encode(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


def decode(text):
    data = base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))
    require(encode(data) == text)
    return data


def unique(items):
    result = dict(items)
    require(len(result) == len(items))
    return result


def load(data):
    require(len(data) <= LIMIT)
    return json.loads(data.decode("utf8"), object_pairs_hook=unique)


def dump(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def private_path(path):
    resolved = path.resolve()
    for parent in resolved.parents:
        require(not (parent / ".git").exists() and parent.name.lower() != "_data")
    require(re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", path.stem))
    return resolved


def password():
    require(sys.stdin.isatty())
    secret = getpass.getpass("Key passphrase: ").encode()
    require(secret)
    return secret


def keygen(directory, kid):
    require(re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", kid))
    path = private_path(directory / (kid + ".pem"))
    require(not path.exists() and not path.with_suffix(".json").exists())
    secret = password()
    require(secret == password())
    key = Ed25519PrivateKey.generate()
    encrypted = key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.PKCS8,
                                  ser.BestAvailableEncryption(secret))
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(encrypted)
    with path.with_suffix(".json").open("xb") as stream:
        stream.write(dump({kid: encode(key.public_key().public_bytes_raw())}))


def positive(number):
    require(type(number) is int and 0 < number < 2**53)
    return number


def basename(name):
    require(re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9._-]{0,91}\.[eE][xX][eE]", name))
    require(".." not in name and not re.match(r"(?i)(con|prn|aux|nul|com\d|lpt\d)\.", name))
    return name


def image(path):
    with path.open("rb") as stream:
        data = stream.read(150 * 1024**2 + 1)
    require(1024 <= len(data) <= 150 * 1024**2 and data[:2] == b"MZ")
    offset = int.from_bytes(data[60:64], "little")
    require(data[offset:offset+6] == b"PE\0\0\x64\x86")
    marker = "nx.desktop.windows/".encode("utf-16le")
    require(data.count(marker) == 1)
    tail = data.split(marker)[1][:128]
    version, epoch, build = tail.decode("utf-16le", errors="replace").split("\0")[0].split("/")
    require(re.fullmatch(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}", version))
    identity = dict(display_version=version, release_epoch=positive(int(epoch)),
                    build_number=positive(int(build)))
    return identity, len(data), hashlib.sha256(data).hexdigest()


def payload(args):
    now = datetime.now(timezone.utc).replace(microsecond=0)
    require(1 <= args.days <= 365)
    result = dict(schema=2, product_id="nx.desktop.windows", channel="stable",
                  issued_at=now.strftime("%Y-%m-%dT%H:%M:%SZ"),
                  expires_at=(now + timedelta(days=args.days)).strftime("%Y-%m-%dT%H:%M:%SZ"))
    repo, seq = positive(args.repo), positive(args.seq)
    if args.command == "discovery":
        require(len(args.host) <= 16)
        for host in args.host:
            require("." in host and len(host) <= 253 and all(
                re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", part)
                for part in host.split(".")))
        return dict(result, source_seq=seq, repository_id=repo, hosts=args.host)
    identity, size, digest = image(args.exe)
    name = basename(args.exe.name)
    require(re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9._-]{0,127}", args.tag))
    require(".." not in args.tag and not args.tag.endswith(".") and len(args.notes.encode()) <= 4000)
    artifact = dict(platform="windows-x86_64", asset_name=name,
                    target_name=basename(args.target or name), size=size, sha256=digest,
                    urls=[f"https://nx.lumierex.cn/releases/sha256/{digest}/{name}"])
    return dict(result, **identity, manifest_seq=seq, min_updater=2, notes=args.notes,
                github=dict(repository_id=repo, tag=args.tag), artifacts=[artifact])


def verify(raw, trust, exe):
    envelope = load(raw)
    require(set(envelope) == {"payload", "signatures"})
    data = decode(envelope["payload"])
    root = exe is None
    keys = trust["roots" if root else "release"]
    threshold = positive(trust["threshold"]) if root else 1
    seen = set()
    require(threshold <= len(envelope["signatures"]) <= 8)
    for entry in envelope["signatures"]:
        require(set(entry) == {"kid", "sig"} and entry["kid"])
        public = decode(keys[entry["kid"]])
        require(public not in seen)
        seen.add(public)
        Ed25519PublicKey.from_public_bytes(public).verify(decode(entry["sig"]), DOMAIN + data)
    doc = load(data)
    require(doc["schema"] == 2 and doc["product_id"] == "nx.desktop.windows"
            and doc["channel"] == "stable")
    require(datetime.fromisoformat(doc["issued_at"]) <= datetime.now(timezone.utc)
            < datetime.fromisoformat(doc["expires_at"]))
    if root:
        positive(doc["source_seq"])
        positive(doc["repository_id"])
        require(isinstance(doc["hosts"], list) and "manifest_seq" not in doc)
    else:
        positive(doc["manifest_seq"])
        positive(doc["github"]["repository_id"])
        identity, size, digest = image(exe)
        require(all(doc[k] == v for k, v in identity.items()))
        artifact, = doc["artifacts"]
        basename(artifact["target_name"])
        require(artifact["platform"] == "windows-x86_64" and artifact["asset_name"] == exe.name
                and artifact["size"] == size and artifact["sha256"] == digest)


def sign(args):
    data = dump(payload(args))
    signatures, public = [], {}
    for path in args.key:
        key = ser.load_pem_private_key(private_path(path).read_bytes(), password())
        require(isinstance(key, Ed25519PrivateKey) and path.stem not in public)
        public[path.stem] = encode(key.public_key().public_bytes_raw())
        signatures.append(dict(kid=path.stem, sig=encode(key.sign(DOMAIN + data))))
    raw = dump(dict(payload=encode(data), signatures=signatures))
    verify(raw, dict(roots=public, threshold=len(public), release=public), getattr(args, "exe", None))
    args.out.mkdir(parents=True, exist_ok=True)
    with (args.out / f"nx-{args.command}-v2.json").open("xb") as stream:
        stream.write(raw)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    gen = commands.add_parser("keygen")
    gen.add_argument("directory", type=Path)
    gen.add_argument("kid")
    check = commands.add_parser("verify")
    check.add_argument("document", type=Path)
    check.add_argument("--trust", type=Path, required=True)
    check.add_argument("--exe", type=Path)
    for name in ("update", "discovery"):
        cmd = commands.add_parser(name)
        cmd.add_argument("--key", type=Path, action="append", required=True)
        cmd.add_argument("--out", type=Path, required=True)
        cmd.add_argument("--seq", type=int, required=True)
        cmd.add_argument("--repo", type=int, required=True)
        cmd.add_argument("--days", type=int, default=30)
        if name == "update":
            cmd.add_argument("--exe", type=Path, required=True)
            cmd.add_argument("--tag", required=True)
            cmd.add_argument("--target")
            cmd.add_argument("--notes", default="")
        else:
            cmd.add_argument("--host", action="append", default=[])
    args = parser.parse_args()
    if args.command == "keygen":
        keygen(args.directory, args.kid)
    elif args.command == "verify":
        verify(args.document.read_bytes(), load(args.trust.read_bytes()), args.exe)
    else:
        sign(args)
    print("OK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError, InvalidSignature, RecursionError, OverflowError):
        sys.exit("Offline signing or verification failed. Check inputs, trust and output paths.")
