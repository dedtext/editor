import os
from dataclasses import dataclass, field


@dataclass
class Account:
    """A customer's account, with its balance in cents."""

    name: str
    balance: int = 0
    history: list[int] = field(default_factory=list)

    def deposit(self, cents: int) -> None:
        if cents <= 0:
            raise ValueError(f"cannot deposit {cents} cents")
        self.balance += cents
        self.history.append(cents)

    def report(self) -> str:
        # The last few movements, newest first.
        recent = ", ".join(str(c) for c in reversed(self.history[-5:]))
        return f"{self.name}: {self.balance / 100:.2f} ({recent})"


def load(path: str) -> list[Account]:
    accounts = []
    with open(os.path.join("data", path)) as lines:
        for line in lines:
            name, _, cents = line.strip().partition(",")
            account = Account(name)
            account.deposit(int(cents or 1))
            accounts.append(account)
    return sorted(accounts, key=lambda a: a.balance)
