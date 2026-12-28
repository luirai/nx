"""Exercise the offline CLI without creating private key files."""
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import nx_release_sign as signer


class SigningTests(unittest.TestCase):
    def test_repository_is_never_a_key_destination(self):
        with self.assertRaises(ValueError):
            signer.private_path(Path(__file__).with_name("fixture.pem"))

    def test_offline_update_and_root_threshold(self):
        with tempfile.TemporaryDirectory() as folder:
            directory = Path(folder)
            exe = directory / "nx.exe"
            image = bytearray(1024)
            image[:2] = b"MZ"
            image[60] = 128
            image[128:134] = b"PE\0\0\x64\x86"
            marker = "nx.desktop.windows/0.1.1/2/2\0".encode("utf-16le")
            image[256:256+len(marker)] = marker
            exe.write_bytes(image)
            secret = os.urandom(32)
            keys, public = {}, {}
            for kid in ("daily", "root1", "root2"):
                key = signer.Ed25519PrivateKey.generate()
                public[kid] = signer.encode(key.public_key().public_bytes_raw())
                keys[kid] = key.private_bytes(signer.ser.Encoding.PEM, signer.ser.PrivateFormat.PKCS8,
                                               signer.ser.BestAvailableEncryption(secret))
            trust = dict(roots={k: public[k] for k in ("root1", "root2")}, threshold=2,
                         release={"daily": public["daily"]})
            base = ["--out", folder, "--seq", "1", "--repo", "123"]
            for command, args in [
                ("update", ["--key", "daily.pem", "--tag", "v0.1.1", "--exe", str(exe)]),
                ("discovery", ["--key", "root1.pem", "--key", "root2.pem"]),
            ]:
                with patch.object(sys, "argv", ["sign", command, *base, *args]), \
                        patch.object(signer, "password", return_value=secret), \
                        patch.object(signer, "private_path", side_effect=lambda p: Mock(
                            read_bytes=Mock(return_value=keys[p.stem]))), \
                        redirect_stdout(StringIO()):
                    signer.main()
                raw = (directory / f"nx-{command}-v2.json").read_bytes()
                artifact = exe if command == "update" else None
                signer.verify(raw, trust, artifact)
                envelope = signer.load(raw)
                if artifact:
                    envelope["payload"] = signer.encode(signer.decode(envelope["payload"]) + b" ")
                    with self.assertRaises(signer.InvalidSignature):
                        signer.verify(signer.dump(envelope), trust, artifact)
                else:
                    envelope["signatures"].pop()
                    with self.assertRaises(ValueError):
                        signer.verify(signer.dump(envelope), trust, artifact)


if __name__ == "__main__":
    unittest.main()
