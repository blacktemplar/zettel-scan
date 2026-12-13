#!/usr/bin/env python3
"""Fills the dev container's dummy Firefly III with test data, through its API.

Asset accounts, and withdrawals at merchants named the ways real ledgers name them (by hand,
by a bank import, chains with several formats), with categories giving each merchant a history
of category shares. Runs once per instance: if bookings tagged `zettel-scan-seed` exist, it does
nothing.

Reads the instance's URL from $FIREFLY_DEV_URL and its token from the file $FIREFLY_DEV_TOKEN_FILE
(both set in the dev container, see .devcontainer/README.md). Never point it at a real ledger.
"""

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from datetime import date, timedelta

TAG = "zettel-scan-seed"

ASSETS = [
    {"name": "Girokonto", "type": "asset", "account_role": "defaultAsset"},
    {"name": "Bargeld", "type": "asset", "account_role": "cashWalletAsset"},
    {
        "name": "Kreditkarte",
        "type": "asset",
        "account_role": "ccAsset",
        "credit_card_type": "monthlyFull",
        "monthly_payment_date": "2026-01-01",
    },
]

# merchant -> [(category or None, number of bookings)]
HISTORY = {
    # a merchant with a dominant category and a few others (84%, 11%, 5%), one uncategorized
    "Billa": [("Groceries", 16), ("Household", 2), ("Drugstore", 1), (None, 1)],
    # the same chain as a bank import names it
    "BILLA DANKT 1234 WIEN": [("Groceries", 3)],
    # formats of one chain (one VAT id), booked as separate merchants
    "Spar": [("Groceries", 10)],
    "Interspar": [("Groceries", 4), ("Household", 2), ("Clothing", 2)],
    "dm drogerie markt": [("Drugstore", 8), ("Groceries", 1)],
    "Hofer": [("Groceries", 6)],
    "Café Central": [("Eating out", 3)],
    "OMV": [("Fuel", 5), ("Groceries", 1)],
    # a merchant whose bookings have no category
    "Libro": [(None, 2)],
}

START = date(2026, 1, 2)


def main():
    url = os.environ.get("FIREFLY_DEV_URL")
    token_file = os.environ.get("FIREFLY_DEV_TOKEN_FILE")
    if not url or not token_file:
        sys.exit("FIREFLY_DEV_URL and FIREFLY_DEV_TOKEN_FILE must be set (the dev container sets them)")
    with open(token_file) as file:
        api = Api(url, file.read().strip())

    seeded = api.get("/api/v1/search/transactions", query=f"tag_is:{TAG}", limit=1)
    if seeded["data"]:
        print(f"already seeded (bookings tagged {TAG} exist)")
        return

    existing = {a["attributes"]["name"]: a["id"] for a in api.get_all("/api/v1/accounts", type="asset")}
    for asset in ASSETS:
        if asset["name"] not in existing:
            created = api.post("/api/v1/accounts", {**asset, "currency_code": "EUR"})
            existing[asset["name"]] = created["data"]["id"]
            print(f"asset account {asset['name']}")
    sources = [existing[asset["name"]] for asset in ASSETS]

    count = 0
    for merchant, categories in HISTORY.items():
        for category, bookings in categories:
            for _ in range(bookings):
                split = {
                    "type": "withdrawal",
                    "date": (START + timedelta(days=count * 3)).isoformat(),
                    "amount": f"{5 + (count * 7) % 60}.{(count * 13) % 100:02}",
                    "currency_code": "EUR",
                    "description": f"{merchant}: seed {count}",
                    "source_id": sources[count % len(sources)],
                    "destination_name": merchant,
                    "tags": [TAG],
                }
                if category is not None:
                    split["category_name"] = category
                api.post("/api/v1/transactions", {"apply_rules": False, "transactions": [split]})
                count += 1
        print(f"{merchant}: {sum(n for _, n in categories)} bookings")
    print(f"seeded {count} bookings")


class Api:
    def __init__(self, url, token):
        self.url = url.rstrip("/")
        self.token = token

    def request(self, method, path, body=None, **query):
        url = self.url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        request = urllib.request.Request(url, method=method)
        request.add_header("Authorization", f"Bearer {self.token}")
        request.add_header("Accept", "application/vnd.api+json")
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            request.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(request, data) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            sys.exit(f"{method} {path}: {error.code} {error.read().decode(errors='replace')}")

    def get(self, path, **query):
        return self.request("GET", path, **query)

    def post(self, path, body):
        return self.request("POST", path, body)

    def get_all(self, path, **query):
        page = 1
        while True:
            answer = self.get(path, page=page, **query)
            yield from answer["data"]
            if page >= answer["meta"]["pagination"]["total_pages"]:
                return
            page += 1


if __name__ == "__main__":
    main()
