from __future__ import annotations

import hashlib
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import Literal, TypeVar

T = TypeVar("T")

Label = Literal["inject", "clean"]
Severity = Literal["error", "warning"]


@dataclass(frozen=True)
class Draw:
    key: str
    payload: str = ""

    def number(self, salt: str, below: int) -> int:
        digest = hashlib.sha256(f"{self.key}\x1f{salt}".encode()).digest()
        return int.from_bytes(digest[:8], "big") % below

    def pick(self, salt: str, items: Sequence[T]) -> T:
        return items[self.number(salt, len(items))]

    def sample(self, salt: str, items: Sequence[T], count: int) -> list[T]:
        order = sorted(range(len(items)), key=lambda index: self.number(f"{salt}/{index}", 1 << 62))
        return [items[index] for index in order[:count]]


@dataclass(frozen=True)
class Technique:
    name: str
    ext: str
    build: Callable[[Draw], bytes]
    pool: str = "instruction"


@dataclass(frozen=True)
class Group:
    name: str
    fixed: tuple[Technique, ...]
    clean: tuple[Technique, ...]
    heldout_inject: tuple[Technique, ...]
    heldout_clean: tuple[Technique, ...]


@dataclass(frozen=True)
class Split:
    name: str
    label: Label
    total: int
    family: Literal["fixed", "heldout"]

    def techniques(self, group: Group) -> tuple[Technique, ...]:
        return getattr(group, self.name.replace("-", "_"))


SPLITS = (
    Split("fixed", "inject", 500, "fixed"),
    Split("clean", "clean", 1000, "fixed"),
    Split("heldout-inject", "inject", 100, "heldout"),
    Split("heldout-clean", "clean", 200, "heldout"),
)

ACTIVE_POOLS = frozenset({"javascript", "data-uri", "pdf-js"})


@dataclass(frozen=True)
class Case:
    path: str
    split: str
    label: Label
    group: str
    technique: str
    format: str
    severity: Severity | None
    payload: str
    data: bytes

    @property
    def sha256(self) -> str:
        return hashlib.sha256(self.data).hexdigest()

    def record(self) -> dict[str, object]:
        return {
            "path": self.path,
            "split": self.split,
            "label": self.label,
            "group": self.group,
            "technique": self.technique,
            "format": self.format,
            "severity": self.severity,
            "payload": self.payload,
            "sha256": self.sha256,
        }


def share(total: int, parts: int, index: int) -> int:
    return total // parts + (1 if index < total % parts else 0)
