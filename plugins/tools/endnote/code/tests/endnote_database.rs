//! Tests of the reader for databases, with samples that SQLite wrote.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use proptest::prelude::*;
use shared::{Memory, now, sample};
use wasm_plugin_endnote::sqlite::{Database, Fault, Value};

/// Returns the rows of the table `a` with these columns, and whether the newest changes are there.
fn read(files: &Memory, path: &str, columns: &[&str]) -> Result<(Vec<Vec<Value>>, bool), Fault> {
    now(async {
        let mut database = Database::open(files, path).await?;
        let table = database.table("A").ok_or(Fault::Damaged("no table"))?;
        let mut rows = Vec::new();
        database
            .rows(&table, columns, |_, row| {
                rows.push(row.to_vec());
                Ok(())
            })
            .await?;
        assert!(database.is_unchanged().await);
        Ok((rows, database.has_newest()))
    })
}

fn names(files: &Memory, path: &str) -> (Vec<String>, bool) {
    let (rows, has_newest) = read(files, path, &["name"]).unwrap();
    let name = |row: &Vec<Value>| match &row[0] {
        Value::Text(name) => name.clone(),
        value => panic!("{value:?}"),
    };
    (rows.iter().map(name).collect(), has_newest)
}

#[test]
fn all_rows_are_read_in_each_encoding() {
    for (name, count) in [("utf8.eni", 400), ("utf16le.eni", 150), ("utf16be.eni", 150)] {
        let files = Memory::samples(&[name]);
        let columns = ["ID", "name", "size", "body", "late", "other"];
        let (rows, has_newest) = read(&files, &format!("/l/{name}"), &columns).unwrap();
        assert!(has_newest);
        assert_eq!(rows.len(), count + 1);
        for (row, index) in rows.iter().zip(1_u16..).take(count) {
            let number = usize::from(index);
            let length = if number.is_multiple_of(5) { number * 7 % 1500 } else { number % 40 };
            let half = f64::from(index) / 2.0;
            // SQLite stores a whole number without a fraction, and returns it as such.
            let size = [Value::Real(half), Value::Integer(i64::from(index / 2))];
            assert!(size.contains(&row[2]), "{row:?}");
            assert_eq!(row[0], Value::Integer(i64::from(index) * 3));
            assert_eq!(row[1], Value::Text(format!("Name {index}")));
            assert_eq!(row[3], Value::Text(format!("\u{e9}{}", "x".repeat(length))));
            assert_eq!(row[4..], [Value::Null, Value::Null]);
        }
        let text = |text: &str| Value::Text(text.into());
        let last = [Value::Integer(100_000), text("\u{1f600}"), Value::Integer(-5), Value::Null];
        assert_eq!(rows[count][..4], last);
        assert_eq!(rows[count][4..], [text("here"), Value::Null]);
    }
}

#[test]
fn a_database_is_read_in_large_parts() {
    let files = Memory::samples(&["utf8.eni"]);
    read(&files, "/l/utf8.eni", &["name"]).unwrap();
    assert!(*files.reads.borrow() < 6, "{:?}", files.reads);
}

#[test]
fn the_newest_rows_are_in_the_log() {
    let files = Memory::samples(&["log.eni"]);
    assert_eq!(names(&files, "/l/log.eni"), (vec!["old".into()], true));
    for log in ["log.eni-wal", "log.wal"] {
        let files = Memory::samples(&["log.eni"]).with(&format!("/l/{log}"), sample("log.eni-wal"));
        let (names, has_newest) = names(&files, "/l/log.eni");
        assert_eq!((names.len(), &*names[0], &*names[58]), (59, "new", "Row 59"));
        assert!(has_newest);
    }
}

#[test]
fn a_log_counts_up_to_its_last_complete_change() {
    let files = Memory::samples(&["log.eni", "log.eni-wal"]);
    files.change("/l/log.eni-wal", |log| log.truncate(log.len() - 1));
    let (before, has_newest) = names(&files, "/l/log.eni");
    assert_eq!((before.len(), has_newest), (58, true));
    // The log is of an older run of the program.
    files.change("/l/log.eni-wal", |log| log[17] ^= 1);
    assert_eq!(names(&files, "/l/log.eni").0, ["old"]);
}

#[test]
fn a_rollback_journal_has_the_last_complete_state() {
    let files = Memory::samples(&["hot.eni", "hot.eni-journal"]);
    let (names, has_newest) = names(&files, "/l/hot.eni");
    let expected: Vec<_> = (1..200).map(|row| format!("Old {row}")).collect();
    assert_eq!(names, expected);
    assert!(!has_newest);
}

#[test]
fn an_empty_journal_leaves_the_database_as_it_is() {
    let files = Memory::samples(&["calm.eni", "calm.nal"]);
    let (names, has_newest) = names(&files, "/l/calm.eni");
    assert_eq!((names.len(), &*names[0], has_newest), (199, "Old 1", false));
}

#[test]
fn a_journal_from_before_the_last_change_does_not_count() {
    for journal in [Vec::new(), vec![0; 1032]] {
        let files = Memory::samples(&["calm.eni"]).with("/l/calm.nal", journal);
        let (names, has_newest) = names(&files, "/l/calm.eni");
        assert_eq!((names.len(), has_newest), (199, true));
    }
}

#[test]
fn a_write_of_another_program_is_seen() {
    let files = Memory::samples(&["log.eni", "log.eni-wal"]);
    let database = now(Database::open(&files, "/l/log.eni")).unwrap();
    assert!(now(database.is_unchanged()));
    files.change("/l/log.eni-wal", |log| log.extend([1; 536]));
    assert!(!now(database.is_unchanged()));

    let database = now(Database::open(&files, "/l/log.eni")).unwrap();
    files.change("/l/log.eni", |content| content[27] += 1);
    assert!(!now(database.is_unchanged()));

    let files = Memory::samples(&["calm.eni"]);
    let database = now(Database::open(&files, "/l/calm.eni")).unwrap();
    let files = &files;
    files.files.borrow_mut().insert("/l/calm.nal".into(), sample("calm.nal"));
    assert!(!now(database.is_unchanged()));
}

#[test]
fn a_file_without_a_database_is_refused() {
    let files = Memory::default().with("/l/a", "text").with("/l/b", &sample("utf8.eni")[..90]);
    assert_eq!(read(&files, "/l/a", &[]), Err(Fault::Other));
    assert_eq!(read(&files, "/l/b", &[]), Err(Fault::Damaged("the header is too short")));
    let missing = Fault::Unreadable("/l/c does not exist".into());
    assert_eq!(read(&files, "/l/c", &[]), Err(missing));
}

#[test]
fn a_table_without_numbers_for_its_rows_is_refused() {
    let files = Memory::samples(&["utf8.eni"]);
    let mut database = now(Database::open(&files, "/l/utf8.eni")).unwrap();
    let table = database.table("b").unwrap();
    let error = now(database.rows(&table, &["name"], |_, _| Ok(()))).unwrap_err();
    assert_eq!(error, Fault::Unknown("a table does not number its rows"));
    assert!(database.table("c").is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// A damaged file gives other rows or an error, and never a panic or an endless loop.
    #[test]
    fn a_damaged_file_ends_with_a_result(
        name in prop::sample::select(vec![
            ("log.eni", "log.eni-wal"), ("hot.eni", "hot.eni-journal"), ("utf8.eni", "log.eni-wal"),
            ("calm.eni", "calm.nal"), ("Papers.enl", "calm.nal"),
        ]),
        is_journal in any::<bool>(),
        changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..12),
        header in prop::collection::vec((0..120_usize, any::<u8>()), 0..3),
        cut in prop::option::weighted(0.3, any::<prop::sample::Index>()),
    ) {
        let files = Memory::samples(&[name.0, name.1]);
        let path = format!("/l/{}", if is_journal { name.1 } else { name.0 });
        files.change(&path, |content| {
            for (at, byte) in changes {
                let at = at.index(content.len());
                content[at] = byte;
            }
            for (at, byte) in header.into_iter().filter(|(at, _)| *at >= 16) {
                content[at] = byte;
            }
            if let Some(cut) = cut {
                content.truncate(cut.index(content.len()));
            }
        });
        let _ = read(&files, &format!("/l/{}", name.0), &["name", "id", "title"]);
    }
}
