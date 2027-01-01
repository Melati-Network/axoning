from models import Account
from analytics import classify_amount, compute_total, is_valid_code


def main() -> int:
    acct = Account("ops", 500)
    updated = acct.deposit(250)
    total = compute_total(updated, 10)
    tier = classify_amount(total)
    note = open("data/ledger.txt").read()
    valid = is_valid_code("AXN-10")
    print("tier=" + tier)
    print("total=" + str(total))
    print("valid=" + str(valid).lower())
    print("note=" + note.strip())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
