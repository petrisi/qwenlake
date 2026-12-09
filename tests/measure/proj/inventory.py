"""Small inventory ledger. Several functions are unfinished (see test_inventory.py)."""
import csv
from dataclasses import dataclass, field


@dataclass
class Item:
    sku: str
    name: str
    qty: int = 0
    unit_price: float = 0.0
    tags: list = field(default_factory=list)


def load_csv(path):
    """Read items from a CSV with columns sku,name,qty,unit_price,tags (tags separated by ';')."""
    raise NotImplementedError


def total_value(items):
    """Sum of qty * unit_price, rounded to 2 decimals."""
    raise NotImplementedError


def restock(items, sku, amount):
    """Add amount to the item's qty; unknown sku raises KeyError; amount must be > 0 (ValueError)."""
    raise NotImplementedError


def low_stock(items, threshold=5):
    """SKUs with qty below threshold, sorted by qty then sku."""
    raise NotImplementedError


def by_tag(items):
    """Dict tag -> sorted list of SKUs having that tag."""
    raise NotImplementedError


def apply_discount(items, tag, percent):
    """Reduce unit_price of items with tag by percent (0-100), rounded to 2 decimals; returns count changed."""
    raise NotImplementedError
