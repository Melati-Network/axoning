class Account:
    def __init__(self, label: str, balance: int):
        self.label = label
        self.balance = balance

    def deposit(self, amount: int) -> int:
        return self.balance + amount
