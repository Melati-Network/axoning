import os
import sys
import json
from signer import sign_payload, encode_token


def main() -> None:
    raw = sys.stdin.read()
    payload = json.loads(raw)
    event = payload["event"]
    user = payload["user"]
    secret = os.environ.get("WEBHOOK_SECRET", "dev-secret")
    sig = sign_payload(secret, event, user)
    tok = encode_token(event, sig)
    print(event + "|" + sig + "|" + tok)


if __name__ == "__main__":
    main()
