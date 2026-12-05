---
session: s04-pg-slowquery
title: "Slow orders query in shop API fixed with composite index"
tags:
- postgres
- index
- slow query
- explain
- shop-api
project: shop-api
cwd: /home/user/shop-api
host: ws
started: 2026-11-04T09:00:00Z
written: 2026-11-04T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
The /orders endpoint took 4 s on large customers.
## Outcome
Added index on orders(customer_id, created_at desc); p95 down to 40 ms.
## Learned
- [shop-api, postgres] Order listing sorts by created_at per customer; it needs the composite index.
## Commands that worked
```
CREATE INDEX CONCURRENTLY orders_cust_created ON orders(customer_id, created_at DESC);
```
## Dead ends
Increasing work_mem did nothing.
## Files and hosts
shop-api/src/orders/repo.rs, migrations/0042_orders_index.sql
