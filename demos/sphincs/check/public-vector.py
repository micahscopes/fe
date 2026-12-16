"""Extract the public standard-profile signature from a local lean-sphincs checkout."""
import hashlib
import re
import subprocess
import sys

revision = "a6d1db60a25539857124079b45ddc0c08d9fca65"
source = subprocess.check_output([
    "git", "-C", sys.argv[1], "show", revision + ":evm/test/LeanSphincs.t.sol"
], text=True)
case = source.split("function test_python_key0_0()", 1)[1].split("}", 1)[0]
signature, = re.findall(r'hex"([0-9a-fA-F]{11292})"', case)
data = bytes.fromhex(signature)
if hashlib.sha3_256(data).hexdigest() != "0e79ea99833c390a8728775dd6268dd04747e6cd2a99058ee35126025f903c70":
    raise ValueError("unexpected public signature")
sys.stdout.buffer.write(data)
