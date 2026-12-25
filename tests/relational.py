"""Run SQLite everywhere and disposable TLS MySQL/MariaDB fixtures with --docker."""

from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

schema = """
CREATE TABLE customers (id INTEGER PRIMARY KEY, name VARCHAR(80) NOT NULL, email VARCHAR(80));
CREATE TABLE orders (id INTEGER PRIMARY KEY, buyer_id INTEGER, amount INTEGER NOT NULL,
                     FOREIGN KEY (buyer_id) REFERENCES customers(id));
INSERT INTO customers VALUES (7, 'Ana', 'ana@example.test');
INSERT INTO orders VALUES (10, 7, 120), (11, 7, 150);
CREATE TABLE unique_only (id INTEGER NOT NULL UNIQUE);
CREATE TABLE compound (a INTEGER, b INTEGER, PRIMARY KEY(a,b));
CREATE TABLE codes (id VARCHAR(80) PRIMARY KEY, code BIGINT, note BLOB);
INSERT INTO codes VALUES ('001', 9007199254740993, NULL);
"""
env = {"PATH": os.environ["PATH"]}


def run(*args, fail=False, **settings):
    p = subprocess.run([binary, *args], env=env | settings, capture_output=True, text=True, timeout=25)
    assert "secret17" not in p.stdout + p.stderr
    assert (p.returncode != 0) == fail, (args, p.stdout, p.stderr)
    return p.stderr if fail else p.stdout


def exercise(source, *args, **settings):
    from guided import database
    database(binary, [source, *args], 3 if source.startswith("sqlite:") else 4, **settings)
    init = ["init", source, *args]
    config = Path("ontology.yaml")
    for t in ["compound", "absent", "unique_only"]:
        run(*init, "--table", "orders", "--table", t, fail=True, **settings)
        assert not config.exists()
    discovery = run(*init, **settings)
    assert "ana@example" not in discovery and "orders.buyer_id" in discovery
    text = config.read_text()
    assert "identifier" in text and "compound" not in text and "note:" not in text and "secret17" not in text
    run("test")
    run("doctor")
    run("compare", "local", "local")
    run("doctor", "--connect", **settings)
    run("drift", "--baseline", "database-schema.json", **settings)
    assert not json.loads(run("drift", "--from", "database-schema.json", "--check", "--json", **settings))["findings"]
    assert not Path(".onto").exists()
    run("status", "--refresh", "--check", **settings)
    assert not Path(".onto/edits.sqlite").exists()
    config.write_text(
        text.replace("reads: []", 'reads: ["orders.*", "codes.*", customers.id, customers.name]').replace(
            "actions: {}",
            """actions:
  CorrectAmount:
    on: orders
    purposes: [local]
    set: [amount]
    rules: ["amount > 0"]""",
        )
    )
    def query(sql):
        return run("query", "local", sql, **settings)

    assert "| 2 |" in query("SELECT count(*) AS n FROM orders")
    assert "| 1 |" in query("SELECT count(*) AS n FROM orders WHERE 10 < id AND amount >= 150")
    assert "| 0 |" in query("SELECT count(*) AS n FROM customers WHERE name = 'ana' OR name = 'Ana '")
    assert "| 0 |" in query("SELECT count(*) AS n FROM customers WHERE name = 'Ana'' OR true --'")
    assert "| 1 |" in query("SELECT count(*) AS n FROM codes WHERE code = 9007199254740993")
    assert "| 0 |" in query("SELECT count(*) AS n FROM codes WHERE code = 9007199254740992")
    assert "| 2 |" in query("SELECT count(*) AS n FROM orders a JOIN orders b ON a.id = b.id")
    plan = query("EXPLAIN SELECT id FROM orders WHERE id > 10")
    assert "StreamingTableExec" in plan and "filters=" in plan, plan
    order = json.loads(run("get", "local", "orders", "10", **settings))
    assert order["buyer"] == {"id": 7, "name": "Ana"} and order["amount"] == 120
    limited = config.read_text()
    config.write_text(limited.replace("customers.name]", "customers.name, customers.email]"))
    assert "requires justification" in run("explain", "local", "customers.email")
    assert "email" not in run("get", "local", "customers", "7", **settings)
    assert "ana@example.test" in run("get", "local", "customers", "7", "review", **settings)
    assert "review" in run("audit", **settings)
    config.write_text(limited)
    code = json.loads(run("get", "local", "codes", "001", **settings))
    assert code["id"] == "001" and code["code"] == 9007199254740993
    run("act", "local", "CorrectAmount", "10", '{"amount":125}', "verified", **settings)
    assert "275" in run("query", "local", "SELECT SUM(amount) FROM orders", **settings)
    assert len(json.loads(run("history", "orders", "10", **settings))) == 1
    run("query", "local", "DELETE FROM orders", fail=True, **settings)
    run("snapshot", "create", fail=True, **settings)
    assert not Path(".onto/versions").exists()


def sqlite():
    file = Path("business.db")
    src = "sqlite://./business.db"
    run("init", src, fail=True)
    assert not file.exists()
    with closing(sqlite3.connect(file)) as db:
        db.executescript(schema)
    before = hashlib.sha256(file.read_bytes()).digest()
    Path("alias.db").symlink_to(file)
    for path in ["alias.db", "../business.db", "business.db?mode=rwc", ".onto/edits.sqlite"]:
        run("init", "sqlite://./" + path, fail=True)
    exercise(src)
    config = Path("ontology.yaml")
    valid = config.read_text()
    dbpath = Path(".onto/edits.sqlite")
    Path("linked.db").hardlink_to(dbpath)
    config.write_text(valid.replace("business.db", "linked.db"))
    run("doctor", "--connect", fail=True)
    Path("linked.db").unlink()
    config.write_text(valid)
    file.rename("offline.db")
    run("doctor")
    run("test", fail=True)  # reviewed grants now differ from the generated denial cases
    run("doctor", "--connect", fail=True)
    Path("offline.db").rename(file)
    assert hashlib.sha256(file.read_bytes()).digest() == before
    for invalid in [
        "mysql://reader:secret17@host/sales/orders",
        "mariadb://host:3306/sales/orders",
        "sqlite://./business.db#orders?mode=rwc",
        "sqlite://./business.db#orders;drop",
    ]:
        config.write_text(valid.replace(src + "#orders", invalid))
        run("doctor", fail=True)
    config.write_text(valid)
    with closing(sqlite3.connect(file)) as db:
        db.execute("ALTER TABLE orders ADD COLUMN unpublished TEXT")
        run("query", "local", "SELECT unpublished FROM orders", fail=True)
        db.execute("ALTER TABLE orders RENAME COLUMN buyer_id TO buyer_old")
        run("doctor", "--connect", fail=True)
        db.execute("ALTER TABLE orders RENAME COLUMN buyer_old TO buyer_id")
        db.execute("INSERT INTO codes (id) VALUES (NULL)")
        db.commit()
        run("get", "local", "codes", "001", fail=True)
        db.execute("DELETE FROM codes WHERE id IS NULL")
        db.execute("UPDATE orders SET amount='bad' WHERE id=10")
        db.commit()
        run("get", "local", "orders", "10", fail=True)
        assert "10" in run("query", "local", "SELECT id FROM orders WHERE id = 10")
        run("query", "local", "SELECT id FROM orders WHERE amount > 0", fail=True)
        db.execute("PRAGMA journal_mode=wal")
        db.execute("UPDATE orders SET amount=100")
        db.commit()
        run("doctor", "--connect", fail=True)
    assert not Path("business.db-wal").exists()
    run("doctor", "--connect", fail=True)
    assert not Path("business.db-shm").exists()
    print("SQLite sources passed", flush=True)


def docker(*args, sql=None):
    return subprocess.check_output(["docker", *args], input=sql, text=True, timeout=120).strip()


def server(image):
    engine = image.split(":")[0]
    certs = Path.cwd() / "tls"
    certs.mkdir()
    (certs / "ext").write_text("subjectAltName=IP:127.0.0.1\n")
    for args in [
        "req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -subj /CN=TestCA",
        "req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj /CN=localhost",
        "x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.pem -extfile ext",
    ]:
        subprocess.run(["openssl", *args.split()], cwd=certs, check=True, stderr=subprocess.PIPE)
    (certs / "server.key").chmod(0o644)
    (certs / "ca.key").unlink()
    container = docker(
        "run",
        "-d",
        "--rm",
        "-p",
        "127.0.0.1::3306",
        "-e",
        "MYSQL_ROOT_PASSWORD=test",
        "-v",
        f"{certs}:/tls:ro",
        image,
        "--ssl-ca=/tls/ca.pem",
        "--ssl-cert=/tls/server.pem",
        "--ssl-key=/tls/server.key",
    )
    try:

        def query(sql):
            return docker("exec", "-i", "-e", "MYSQL_PWD=test", container, engine, "-uroot", "-NB", sql=sql)

        for _ in range(100):
            if (
                subprocess.run(
                    [
                        "docker",
                        "exec",
                        "-e",
                        "MYSQL_PWD=test",
                        container,
                        engine,
                        "-h127.0.0.1",
                        "-uroot",
                        "-e",
                        "SELECT 1",
                    ],
                    capture_output=True,
                ).returncode
                == 0
            ):
                break
            time.sleep(1)
        else:
            raise RuntimeError("database failed to start")
        query(
            "CREATE DATABASE sales; USE sales;"
            + schema
            + """
        CREATE TABLE numbers (id BIGINT UNSIGNED PRIMARY KEY, price DECIMAL(25,4));
        INSERT INTO numbers VALUES (18446744073709551615, 12345678901234567.8912);
        CREATE USER 'reader'@'%' IDENTIFIED BY 'secret17';
        GRANT SELECT ON sales.* TO 'reader'@'%';"""
        )
        port = docker("port", container, "3306/tcp").split(":")[-1]
        url = f"mysql://reader:secret17@127.0.0.1:{port}/sales"
        src = [engine + "://shop", "--schema", "sales"]
        run("init", *src, SHOP_DATABASE_URL=url, fail=True)
        url += "?ssl-ca=" + str(certs / "ca.pem")
        run("init", *src, SHOP_DATABASE_URL=url.replace("127.0.0.1", "localhost"), fail=True)
        exercise(*src, SHOP_DATABASE_URL=url)
        assert query("SELECT sum(amount) FROM sales.orders") == "270"
        config = Path("ontology.yaml")
        config.write_text(config.read_text().replace('"codes.*"', '"codes.*", "numbers.*"'))
        values = run("query", "local", "SELECT id, price FROM numbers", SHOP_DATABASE_URL=url)
        assert "18446744073709551615" in values and "12345678901234567.8912" in values
        number = json.loads(run("get", "local", "numbers", "18446744073709551615", SHOP_DATABASE_URL=url))
        assert number == {"id": 18446744073709551615, "price": "12345678901234567.8912"}
        query("GRANT UPDATE ON sales.orders TO 'reader'@'%'")
        run("doctor", "--connect", SHOP_DATABASE_URL=url, fail=True)
        run("get", "local", "orders", "10", SHOP_DATABASE_URL=url, fail=True)
        from build_database import exercise as publish, group
        query("CREATE USER 'writer'@'%' IDENTIFIED BY 'secret17'; GRANT SELECT,INSERT,CREATE,DROP,ALTER ON sales.* TO 'writer'@'%'")
        query("SET GLOBAL log_output='TABLE'; SET GLOBAL general_log=ON")
        group(binary, engine + "://shop/sales/group_orders", engine + "://SHOP/sales/group_totals", query,
              SHOP_BUILD_DATABASE_URL=url.replace("reader:", "writer:"))
        query("SET GLOBAL general_log=OFF")
        assert query("SELECT count(*) FROM mysql.general_log WHERE command_type='Execute' AND argument LIKE 'RENAME TABLE %group_orders%group_totals%'") == "2"
        assert query("SELECT count(*) FROM information_schema.tables WHERE table_schema='sales' AND table_name LIKE '__onto_%'") == "0"
        publish(binary, engine + "://shop/sales/report", "sales.report", query,
                SHOP_BUILD_DATABASE_URL=url.replace("reader:", "writer:"))
        print(engine, "sources and builds passed", flush=True)
    finally:
        docker("rm", "-f", container)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    for image in ["mysql:8.4", "mariadb:11.4"] if "--docker" in sys.argv else [None]:
        with tempfile.TemporaryDirectory() as tmp:
            os.chdir(tmp)
            if image:
                server(image)
            else:
                sqlite()
            os.chdir(binary.parent)
