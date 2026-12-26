-- An invented shop. Nothing in it comes from a real one.
CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    city VARCHAR(60) NOT NULL,
    joined DATE NOT NULL
);
CREATE TABLE products (
    id INTEGER PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    category VARCHAR(40) NOT NULL,
    price DECIMAL(10,2) NOT NULL CHECK (price > 0),
    weight_g INTEGER,
    in_stock BOOLEAN NOT NULL DEFAULT 1,
    details JSON
);
CREATE TABLE orders (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers (id),
    ordered DATE NOT NULL,
    status VARCHAR(20) NOT NULL
);
CREATE TABLE order_items (
    order_id INTEGER NOT NULL REFERENCES orders (id),
    product_id INTEGER NOT NULL REFERENCES products (id),
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    PRIMARY KEY (order_id, product_id)
);
INSERT INTO customers VALUES
    (1, 'Alder & Finch', 'Bergen', '2024-03-11'), (2, 'Quiet Trails', 'Ljubljana', '2024-05-02'),
    (3, 'North Ridge Club', 'Innsbruck', '2024-06-19'), (4, 'Paper Kite School', 'Porto', '2024-09-30'),
    (5, 'Harbour Walkers', 'Gdansk', '2025-01-14'), (6, 'Slow Mile', 'Tartu', '2025-02-27'),
    (7, 'Copper Bay Scouts', 'Halifax', '2025-04-08'), (8, 'Lantern Society', 'Kyoto', '2025-07-21');
INSERT INTO products VALUES
    (1, 'Two-person tent', 'Shelter', 289.00, 2150, 1, '{"colour": "moss", "season": 3}'),
    (2, 'Down sleeping bag', 'Sleep', 219.50, 940, 1, '{"comfort_c": -4, "length_cm": 195}'),
    (3, 'Foam mat', 'Sleep', 34.90, 410, 1, '{"thickness_mm": 15}'),
    (4, 'Gas stove', 'Kitchen', 46.00, 83, 1, '{"power_w": 3000}'),
    (5, 'Titanium pot', 'Kitchen', 58.75, 132, 0, '{"volume_ml": 900}'),
    (6, 'Head torch', 'Light', 39.95, 76, 1, '{"lumen": 350, "battery": "USB-C"}'),
    (7, 'Rain shell', 'Clothing', 179.00, 310, 1, '{"sizes": ["S", "M", "L"]}'),
    (8, 'Wool socks', 'Clothing', 18.50, 72, 1, NULL),
    (9, 'Trekking poles', 'Walking', 74.00, 486, 1, '{"folded_cm": 38}'),
    (10, 'Water filter', 'Kitchen', 41.20, 65, 0, '{"litres": 1000}'),
    (11, 'Dry bag 20 l', 'Packing', 22.00, 118, 1, NULL),
    (12, 'Backpack 48 l', 'Packing', 198.00, 1290, 1, '{"back": "adjustable", "volume_l": 48}');
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
INSERT INTO orders
SELECT i, 1 + (i * 5) % 8, date('2026-01-05', '+' || (i * 5) || ' days'),
       CASE WHEN i > 54 THEN 'open' WHEN i % 11 = 0 THEN 'returned' ELSE 'delivered' END
FROM n;
INSERT INTO order_items SELECT id, 1 + (id * 7) % 12, 1 + id % 3 FROM orders;
INSERT INTO order_items SELECT id, 1 + (id * 7 + 5) % 12, 1 + id % 2 FROM orders WHERE id % 3 <> 0;
CREATE VIEW sales AS
SELECT p.category, SUM(i.quantity * p.price) AS total
FROM order_items i JOIN products p ON p.id = i.product_id
GROUP BY p.category;
