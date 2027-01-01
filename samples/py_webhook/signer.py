import hashlib
import base64


def sign_payload(secret: str, event: str, user: str) -> str:
    digest = hashlib.sha256((secret + ":" + event + ":" + user).encode()).hexdigest()
    return digest[:16]


def encode_token(event: str, sig: str) -> str:
    return base64.b64encode((event + "." + sig).encode()).decode()
