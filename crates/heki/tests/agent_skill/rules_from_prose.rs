//! The way from the rules an `AGENTS.md` states to contracts, as the Agent Skill
//! (`references/contracts.md`) and `docs/coding-agents.md` describe it. The contract of every row
//! of their table checks something on a project that keeps the rule and reports a change that
//! breaks it, and the example of the page prints what the page shows.

use crate::common::{Project, repo_file};
use crate::{PAGE, SKILL_DIR};

/// A project that keeps the rule of every row.
const KEPT: [(&str, &str); 19] = [
    ("app/__init__.py", "import app.frames\n"),
    ("app/frames.py", "import csv\n"),
    ("app/api/__init__.py", ""),
    (
        "app/api/orders.py",
        "from app.services.orders import OrderService\n\n\ndef pay(service: OrderService, order_id: int) -> None:\n    service.pay(order_id)\n",
    ),
    ("app/services/__init__.py", ""),
    (
        "app/services/_text.py",
        "def receipt() -> str:\n    return \"paid\"\n",
    ),
    (
        "app/services/orders.py",
        "from app.db import UnitOfWork\nfrom app.gateways.mail import send\nfrom app.services._text import receipt\n\n\nclass OrderService:\n    def __init__(self, work: UnitOfWork) -> None:\n        self.work = work\n\n    def pay(self, order_id: int) -> None:\n        order = self.work.load(order_id)\n        order.status = \"paid\"\n        self.work.commit()\n        send(receipt())\n",
    ),
    (
        "app/services/payments.py",
        "from app.domain.orders import Order\n\n\ndef last_digits(order: Order) -> str:\n    return order.card[-4:]\n",
    ),
    ("app/domain/__init__.py", ""),
    (
        "app/domain/orders.py",
        "import math\n\n\nclass Order:\n    def __init__(self, card: str) -> None:\n        self.card = card\n        self.status = \"new\"\n\n\ndef rounded(cents: float) -> int:\n    return math.ceil(cents)\n\n\ndef total(prices: list[float]) -> int:\n    return rounded(sum(prices))\n",
    ),
    (
        "app/domain/products.py",
        "class Product:\n    def __init__(self, price: int) -> None:\n        self.price = price\n",
    ),
    (
        "app/db.py",
        "import sqlite3\n\nfrom app.domain.orders import Order\n\n\nclass UnitOfWork:\n    def __init__(self, conn: sqlite3.Connection) -> None:\n        self.conn = conn\n\n    def load(self, order_id: int) -> Order:\n        row = self.conn.execute(\"select card from orders where id = ?\", (order_id,)).fetchone()\n        return Order(row[0])\n\n    def commit(self) -> None:\n        self.conn.commit()\n",
    ),
    ("app/gateways/__init__.py", ""),
    (
        "app/gateways/mail.py",
        "import requests\n\n\ndef send(text: str) -> None:\n    requests.post(\"https://mail.example\", data=text, timeout=5)\n",
    ),
    (
        "app/settings.py",
        "_SETTINGS = {\"currency\": \"EUR\"}\n\n\ndef load_settings() -> dict[str, str]:\n    return _SETTINGS\n\n\ndef currency() -> str:\n    return load_settings()[\"currency\"]\n",
    ),
    (
        "app/cache.py",
        "PRICES: dict[int, int] = {}\n\n\ndef clear() -> None:\n    PRICES.clear()\n",
    ),
    (
        "app/prices.py",
        "from app.cache import clear\nfrom app.domain.products import Product\n\n\ndef reprice(product: Product, price: int) -> None:\n    product.price = price\n    clear()\n",
    ),
    ("app/extract/__init__.py", "import csv\n"),
    ("app/load/__init__.py", "import json\n"),
];

/// A change that breaks the rule of each row, in the order of the table: the start of the
/// sentence, the file, and its new text.
const BREAKS: [(&str, &str, &str); 13] = [
    (
        "The layers are",
        "app/domain/late.py",
        "from app.services.orders import OrderService\n",
    ),
    (
        "The stages know nothing",
        "app/load/rows.py",
        "import app.extract\n",
    ),
    (
        "The domain imports only",
        "app/domain/late.py",
        "import requests\n",
    ),
    (
        "`import app` does not load",
        "app/frames.py",
        "import pandas\n",
    ),
    (
        "Modules with an underscore",
        "app/late.py",
        "from app.services._text import receipt\n",
    ),
    (
        "The domain is pure",
        "app/domain/late.py",
        "from datetime import date\n\n\ndef late(day: date) -> bool:\n    return day < date.today()\n",
    ),
    (
        "A handler never runs a query",
        "app/api/late.py",
        "from app.db import UnitOfWork\n\n\ndef show(work: UnitOfWork) -> str:\n    return work.load(1).status\n",
    ),
    (
        "HTTP goes through",
        "app/late.py",
        "import httpx\n\n\ndef ping() -> None:\n    httpx.get(\"https://example.com\")\n",
    ),
    (
        "Only `OrderService` changes",
        "app/late.py",
        "from app.db import UnitOfWork\n\n\ndef cancel(work: UnitOfWork) -> None:\n    order = work.load(1)\n    order.status = \"cancelled\"\n",
    ),
    (
        "Only the payments read",
        "app/late.py",
        "from app.domain.orders import Order\n\n\ndef show(order: Order) -> str:\n    return order.card\n",
    ),
    (
        "Only `UnitOfWork` commits",
        "app/late.py",
        "import sqlite3\n\n\ndef save(conn: sqlite3.Connection) -> None:\n    conn.commit()\n",
    ),
    (
        "Nobody changes what",
        "app/late.py",
        "from app.settings import load_settings\n\n\ndef dollars() -> None:\n    load_settings()[\"currency\"] = \"USD\"\n",
    ),
    (
        "After a price changes",
        "app/late.py",
        "from app.domain.products import Product\n\n\ndef halve(product: Product) -> None:\n    product.price //= 2\n",
    ),
];

/// The rows of the table that maps sentences to contracts, without its two head lines.
fn table(file: &str) -> Vec<String> {
    let text = repo_file(file);
    let (_, rest) = text
        .split_once("\n| The sentence | Kind | Keys |\n")
        .unwrap_or_else(|| panic!("{file}: no table"));
    (rest.lines().skip(1))
        .take_while(|l| l.starts_with('|'))
        .map(str::to_owned)
        .collect()
}

/// The code spans of a table cell.
fn spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

/// The contracts of `heki inspect --contracts`, of a configuration heki takes without a word.
fn checked_sites(p: &Project, sentence: &str) -> u64 {
    let (code, stdout, stderr) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!((code, stderr.as_str()), (0, ""), "{sentence}");
    let view: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    view["contracts"][0]["checked_sites"].as_u64().unwrap()
}

#[test]
fn the_contract_of_each_sentence_checks_something_and_reports_a_break() {
    let rows = table(&format!("{SKILL_DIR}/references/contracts.md"));
    assert_eq!(rows, table(PAGE), "the skill and the page show one table");
    assert_eq!(rows.len(), BREAKS.len());
    for (row, (start, broken, text)) in rows.iter().zip(BREAKS) {
        let cells: Vec<&str> = row.trim_matches('|').split(" | ").map(str::trim).collect();
        let [sentence, kind, keys] = cells[..] else {
            panic!("three cells: {row}");
        };
        assert!(sentence.starts_with(start), "{sentence}: no `{start}`");
        let kind = spans(kind)[0];
        let keys = spans(keys).join("\n");
        let config = format!("[[{kind}]]\nname = \"wall\"\n{keys}\n");

        let p = Project::new("rules_from_prose");
        for (path, text) in KEPT {
            p.write(path, text);
        }
        p.write("heki.toml", &config);
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 0, "{sentence}\n{stdout}{stderr}");
        assert!(checked_sites(&p, sentence) > 0, "{sentence}");

        p.write(broken, text);
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(code, 1, "{sentence}\n{stdout}{stderr}");
        let reports: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        assert!(
            (reports.iter()).any(|r| r["contracts"][0]["name"] == "wall"),
            "{sentence}\n{stdout}"
        );

        // The tokens the sentence names in place of the one in `forbid` are tokens.
        for token in spans(sentence).iter().filter(|s| s.starts_with('"')) {
            let (before, after) = config.split_once("forbid = [").unwrap();
            let (_, after) = after.split_once(']').unwrap();
            p.write("heki.toml", &format!("{before}forbid = [{token}]{after}"));
            let (code, _, stderr) = p.heki(&["check"]);
            assert!(code < 2, "{token}: {stderr}");
        }
    }
}

/// The fenced blocks of `text`: `(language, block)`.
fn fenced(text: &str) -> Vec<(&str, &str)> {
    let blocks = text.split("```").skip(1).step_by(2);
    blocks.map(|b| b.split_once('\n').unwrap()).collect()
}

/// The page's example: the contract that looks right checks nothing, and with the key the text
/// names it reports the rule broken on purpose.
#[test]
fn the_wall_that_held_nothing_reports_the_break_as_the_page_shows() {
    let page = repo_file(PAGE);
    let (_, section) = page
        .split_once("\n### Turn written rules into contracts\n")
        .unwrap();
    let section = section.split("\n### ").next().unwrap();
    let [
        ("python", orders),
        ("toml", contract),
        ("console", summary),
        ("python", cancel),
        ("console", report),
    ] = fenced(section)[..]
    else {
        panic!("five blocks: {section}");
    };
    let p = Project::new("rules_from_prose_page");
    p.write("app/orders.py", orders)
        .write("heki.toml", contract);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let shown = summary
        .strip_prefix("$ heki inspect --contracts\n...\n")
        .and_then(|s| s.strip_suffix("...\n"))
        .unwrap();
    let (_, stdout, _) = p.heki(&["inspect", "--contracts"]);
    assert!(stdout.contains(shown), "{stdout}");

    // The break passes until the key is there.
    p.write("app/cancel.py", cancel);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let key = "fresh-objects = \"report\"";
    assert!(section.contains(&format!("`{key}`")));
    p.write("heki.toml", &format!("{contract}{key}\n"));
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let shown = report.strip_prefix("$ heki check\n").unwrap();
    assert_eq!(format!("{stdout}{stderr}").trim_end(), shown.trim_end());
    std::fs::remove_file(p.dir.join("app/cancel.py")).unwrap();
    assert_eq!(checked_sites(&p, "the example"), 1);
}
