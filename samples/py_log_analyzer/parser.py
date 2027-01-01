import hashlib
import base64


def digest_entry(service: str, level: str, env: str) -> str:
    raw = env + ":" + service + ":" + level
    h = hashlib.sha256(raw.encode()).hexdigest()
    return h[:16]


def encode_badge(service: str, sig: str) -> str:
    return base64.b64encode((service + "." + sig).encode()).decode()
