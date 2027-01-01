import os
import sys
import json
from parser import digest_entry, encode_badge


def main() -> None:
    raw = sys.stdin.read()
    payload = json.loads(raw)
    service = payload["service"]
    level = payload["level"]
    msg = payload["msg"]
    env = os.environ.get("APP_ENV", "dev")
    sig = digest_entry(service, level, env)
    badge = encode_badge(service, sig)
    print(env + "|" + level + "|" + service + "|" + msg + "|" + sig + "|" + badge)


if __name__ == "__main__":
    main()
