import re


def classify_amount(amount: int) -> str:
    if amount >= 1000:
        return "VIP"
    elif amount >= 200:
        return "STD"
    else:
        return "MICRO"


def compute_total(base: int, bonus: int) -> int:
    total = base
    for i in range(3):
        total += bonus + i
    return total


def is_valid_code(code: str) -> bool:
    if re.search("^[A-Z]{3}-[0-9]{2}$", code):
        return True
    else:
        return False
