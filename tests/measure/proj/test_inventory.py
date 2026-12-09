import unittest
from inventory import Item, load_csv, total_value, restock, low_stock, by_tag, apply_discount


class T(unittest.TestCase):
    def setUp(self):
        self.items = load_csv("stock.csv")

    def test_load(self):
        self.assertEqual(len(self.items), 5)
        self.assertEqual(self.items[0], Item("A100", "Bolt M6", 120, 0.12, ["hardware", "metal"]))

    def test_total(self):
        self.assertEqual(total_value(self.items), 75.15)

    def test_restock(self):
        restock(self.items, "A101", 10)
        self.assertEqual(self.items[1].qty, 13)
        with self.assertRaises(KeyError):
            restock(self.items, "ZZZ", 1)
        with self.assertRaises(ValueError):
            restock(self.items, "A101", 0)

    def test_low_stock(self):
        self.assertEqual(low_stock(self.items), ["C300", "A101", "B200"])
        self.assertEqual(low_stock(self.items, 3), ["C300"])

    def test_by_tag(self):
        t = by_tag(self.items)
        self.assertEqual(t["metal"], ["A100", "A101", "C300"])
        self.assertEqual(t["office"], ["B201"])

    def test_discount(self):
        self.assertEqual(apply_discount(self.items, "metal", 10), 3)
        self.assertEqual(self.items[4].unit_price, 3.42)
        with self.assertRaises(ValueError):
            apply_discount(self.items, "metal", 120)


if __name__ == "__main__":
    unittest.main()
