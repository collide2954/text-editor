"""Writes the sample databases in this folder with the SQLite of Python.

The tables follow the columns that several open source readers of EndNote libraries describe. All
references are invented. Run it only to change the samples: python3 make.py
"""

import shutil
import sqlite3
from pathlib import Path

HERE = Path(__file__).parent

COLUMNS = """trash_state text_styles reference_type author year title pages secondary_title volume number
number_of_volumes secondary_author place_published publisher subsidiary_author edition keywords
type_of_work date abstract label url tertiary_title tertiary_author notes isbn custom_1 custom_2 custom_3
custom_4 alternate_title accession_number call_number short_title custom_5 custom_6 section
original_publication reprint_edition reviewed_item author_address caption custom_7
electronic_resource_number translated_author translated_title name_of_database database_provider
research_notes language access_date last_modified_date record_properties added_to_library
record_last_updated reserved3 fulltext_downloads read_status rating reserved7 reserved8 reserved9
reserved10""".split()

NUMBERS = {"trash_state", "reference_type", "added_to_library", "record_last_updated"}

REFERENCES = [
    dict(reference_type=0, author="Garcia, Ana\rMüller, Jörg", year="2019",
         title="The growth of river algae", secondary_title="Journal of Rivers", volume="12", number="3",
         pages="45-67", electronic_resource_number="10.1000/rivers.12", keywords="algae\rrivers",
         abstract="Algae grow in rivers. " * 300, url="https://example.org/a_b?x=1&y=2",
         research_notes="Compare with the reeds."),
    dict(reference_type=0, author="Garcia, A.", year="2019", title="Growth of river algae: a study",
         secondary_title="J. Rivers", electronic_resource_number="https://doi.org/10.1000/RIVERS.12"),
    dict(reference_type=1, author="Lindqvist, Per", year="2004", title="Handbook of ice",
         publisher="Frost & Sons", place_published="Oslo", isbn="978-0-00-000000-2", label="Ice2004"),
    dict(reference_type=7, author="Osei, Kwame", year="2011", title="Dunes at night",
         secondary_title="Deserts of the world", secondary_author="Lindqvist, Per", pages="1-20",
         publisher="Sand Press"),
    dict(reference_type=2, author="Novák, Eva", year="2016", title="Models of snow"),
    dict(reference_type=33, author="Garcia, Ana", year="2019", title="The growth of reeds",
         secondary_title="Proceedings of the Reed Conference", pages="7"),
    dict(reference_type=0, author="Gone, Al", year="1999", title="In the trash", trash_state=1),
    dict(reference_type=16, author="Institute of Water,", title="Levels of the lakes",
         url="https://example.org/lakes"),
    dict(reference_type=1, author="Lindqvist, P.", year="2004", title="Handbook of Ice.",
         publisher="Frost & Sons"),
    dict(reference_type=77, author="", year="", title="\ufeffA map of <the> \x1b[31mcoast"),
]


def connect(path, page, encoding="UTF-8"):
    path.parent.mkdir(parents=True, exist_ok=True)
    for old in path.parent.glob(path.stem + ".*"):
        if old.is_file():
            old.unlink()
    connection = sqlite3.connect(path, isolation_level=None)
    connection.execute(f"PRAGMA page_size = {page}")
    connection.execute(f"PRAGMA encoding = '{encoding}'")
    return connection


def library():
    path = HERE / "Papers.enl"
    connection = connect(path, 1024)
    types = ", ".join(
        f"{name} {'INTEGER' if name in NUMBERS else 'TEXT'} NOT NULL DEFAULT {0 if name in NUMBERS else repr('')}"
        for name in COLUMNS)
    connection.execute(f"CREATE TABLE refs(id INTEGER PRIMARY KEY AUTOINCREMENT, {types})")
    connection.execute("CREATE TABLE file_res(refs_id INTEGER, file_path TEXT, file_type INTEGER, file_pos INTEGER)")
    connection.execute("CREATE INDEX refs_year ON refs(year)")
    for reference in REFERENCES:
        names = ", ".join(reference)
        marks = ", ".join("?" * len(reference))
        connection.execute(f"INSERT INTO refs({names}) VALUES ({marks})", list(reference.values()))
    connection.execute("INSERT INTO file_res VALUES (1, '0123456789/Garcia 2019.pdf', 1, 0)")
    connection.execute("INSERT INTO file_res VALUES (1, '0123456789/data.csv', 1, 1)")
    connection.execute("INSERT INTO file_res VALUES (3, '../../outside.pdf', 1, 0)")
    connection.close()
    data = HERE / "Papers.Data"
    (data / "sdb").mkdir(parents=True, exist_ok=True)
    shutil.copy(path, data / "sdb" / "sdb.eni")


def fill(connection, rows):
    connection.execute("CREATE TABLE a(id INTEGER PRIMARY KEY, name TEXT, size, body TEXT)")
    connection.execute("CREATE TABLE b(name PRIMARY KEY) WITHOUT ROWID")
    connection.execute("BEGIN")
    for row in range(1, rows + 1):
        # The length of the rows goes around the borders between a page and its overflow pages.
        body = "é" + "x" * (row * 7 % 1500 if row % 5 == 0 else row % 40)
        connection.execute("INSERT INTO a VALUES (?, ?, ?, ?)", (row * 3, f"Name {row}", row / 2, body))
    connection.execute("COMMIT")
    connection.execute("ALTER TABLE a ADD COLUMN late TEXT")
    connection.execute("INSERT INTO a VALUES (100000, '\U0001f600', -5, NULL, 'here')")


def databases():
    samples = [("utf8", 512, "UTF-8", 400), ("utf16le", 512, "UTF-16le", 150), ("utf16be", 1024, "UTF-16be", 150)]
    for name, page, encoding, rows in samples:
        connection = connect(HERE / f"{name}.eni", page, encoding)
        fill(connection, rows)
        connection.close()


def log():
    """A database whose newest changes are only in a write-ahead log."""
    work = HERE / "work"
    connection = connect(work / "log.eni", 512)
    connection.execute("PRAGMA journal_mode = WAL")
    connection.execute("PRAGMA wal_autocheckpoint = 0")
    connection.execute("CREATE TABLE a(id INTEGER PRIMARY KEY, name TEXT)")
    connection.execute("INSERT INTO a VALUES (1, 'old')")
    connection.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    connection.execute("UPDATE a SET name = 'new'")
    connection.executemany("INSERT INTO a(name) VALUES (?)", [(f"Row {row}",) for row in range(2, 60)])
    for suffix in ["", "-wal"]:
        shutil.copy(work / f"log.eni{suffix}", HERE / f"log.eni{suffix}")
    connection.close()
    shutil.rmtree(work)


def hot():
    """A database in the middle of a large change, with the old pages in a rollback journal."""
    work = HERE / "work"
    connection = connect(work / "hot.eni", 512)
    connection.execute("CREATE TABLE a(id INTEGER PRIMARY KEY, name TEXT)")
    connection.executemany("INSERT INTO a(name) VALUES (?)", [(f"Old {row}",) for row in range(1, 200)])
    connection.execute("PRAGMA cache_size = 5")
    connection.execute("BEGIN IMMEDIATE")
    connection.execute("UPDATE a SET name = 'New ' || id || ' with more text'")
    for suffix in ["", "-journal"]:
        shutil.copy(work / f"hot.eni{suffix}", HERE / f"hot.eni{suffix}")
    connection.execute("ROLLBACK")
    # A small change is only in the memory, and the start of its journal is empty.
    connection.execute("PRAGMA cache_size = 500")
    connection.execute("BEGIN IMMEDIATE")
    connection.execute("UPDATE a SET name = 'New' WHERE id = 1")
    shutil.copy(work / "hot.eni", HERE / "calm.eni")
    shutil.copy(work / "hot.eni-journal", HERE / "calm.nal")
    connection.execute("ROLLBACK")
    connection.close()
    shutil.rmtree(work)


library()
databases()
log()
hot()
